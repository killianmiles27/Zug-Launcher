//! SRCH-15 — Recent files when the query is empty.
//!
//! Raycast parity (`docs/spec/features/SRCH-15.md`): recently used
//! files appear on the empty query. Same, from two sources:
//!
//! * our own open history — [`Store::record_file_open`] /
//!   [`Store::recent_files`] (`file_opens` table, newest first);
//! * the Windows Recent folder (`%APPDATA%\Microsoft\Windows\Recent`,
//!   `FOLDERID_Recent`) — [`read_recent_folder`] lists the `.lnk`
//!   files and extracts a target path with [`parse_lnk_target`]
//!   (no `lnk` crate: a pure, read-only, best-effort MS-SHLLINK scan).
//!
//! Everything filesystem-touching takes the directory as an argument
//! ([`read_recent_folder`], [`list_lnk_files`]) and every environment
//! lookup takes an explicit map ([`windows_recent_dir_for`]), so unit
//! tests run on pure injected fixtures with no disk or env access.
//! Reading the Recent folder is read-only and runs without dry-run
//! gating; opening a recent file is the shell's dry-run action.
//!
//! * [`merge_recent`] — store history wins, deduped by normalized
//!   path, capped at `limit`.
//! * [`recent_items_for_query`] — the empty-query gate: files only
//!   when the query is blank; any typed query yields no rows.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::item::{ItemKind, SearchItem};
use crate::matching::normalize;

/// One recent file: full `path`, display `name`, and (when known) the
/// `opened_at` / `modified_at` epoch seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentEntry {
    /// Full path (`C:\…\invoice.pdf`).
    pub path: String,
    /// Display name (file name part of `path`).
    pub name: String,
    /// When it was opened, epoch seconds (`None` for Recent-folder rows).
    pub opened_at: Option<i64>,
    /// Last-modified epoch seconds, when the reader could tell.
    pub modified_at: Option<i64>,
}

impl RecentEntry {
    /// Builds an entry, deriving the name from the path's last segment.
    pub fn new(path: impl Into<String>, opened_at: Option<i64>) -> Self {
        let path = path.into();
        let name = file_name_of(&path);
        Self {
            path,
            name,
            opened_at,
            modified_at: None,
        }
    }

    /// Builder: last-modified epoch seconds.
    pub fn modified_at(mut self, modified_at: Option<i64>) -> Self {
        self.modified_at = modified_at;
        self
    }
}

/// Last `\`- or `/`-separated segment (falls back to the whole path).
pub fn file_name_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(idx) => trimmed[idx + 1..].to_owned(),
        None => trimmed.to_owned(),
    }
}

/// Dedup key: normalized full path.
fn dedup_key(path: &str) -> String {
    normalize(path)
}

/// Merges store history + Recent-folder entries: own history first,
/// deduped by normalized path, capped at `limit` (`0` yields empty).
pub fn merge_recent(
    store_recent: Vec<RecentEntry>,
    folder_recent: Vec<RecentEntry>,
    limit: usize,
) -> Vec<RecentEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<RecentEntry> = Vec::new();
    for entry in store_recent.into_iter().chain(folder_recent) {
        if out.len() >= limit {
            break;
        }
        if seen.insert(dedup_key(&entry.path)) {
            out.push(entry);
        }
    }
    out
}

/// Converts one recent entry into a file [`SearchItem`].
pub fn recent_to_search_item(entry: &RecentEntry) -> SearchItem {
    let extension = entry
        .name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|ext| !ext.is_empty() && *ext != entry.name)
        .unwrap_or("")
        .to_ascii_lowercase();
    SearchItem::new(entry.path.clone(), entry.name.clone(), ItemKind::File)
        .subtitle(entry.path.clone())
        .path(entry.path.clone())
        .extension(extension)
        .frecency(0.5)
}

/// [`SearchItem`]s for `entries`.
pub fn recent_search_items(entries: &[RecentEntry]) -> Vec<SearchItem> {
    entries.iter().map(recent_to_search_item).collect()
}

/// Recent-file rows for `query`: the entries as items when the query
/// is blank, otherwise empty (typed queries search the catalog).
pub fn recent_items_for_query(query: &str, entries: &[RecentEntry]) -> Vec<SearchItem> {
    if !query.trim().is_empty() {
        return Vec::new();
    }
    recent_search_items(entries)
}

/// The Windows Recent folder under an injected environment map:
/// `<APPDATA>\Microsoft\Windows\Recent` for `APPDATA`, `None` when
/// absent (or blank). The caller passes real env vars; tests pass a
/// fixture map.
pub fn windows_recent_dir_for(env: &std::collections::HashMap<String, String>) -> Option<PathBuf> {
    let appdata = env.get("APPDATA").map(String::as_str).unwrap_or("").trim();
    if appdata.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Recent"),
    )
}

/// The Windows Recent folder from the process environment (lab and
/// production shell).
pub fn windows_recent_dir() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok().unwrap_or_default();
    if appdata.trim().is_empty() {
        return None;
    }
    let mut env = std::collections::HashMap::new();
    env.insert("APPDATA".to_owned(), appdata);
    windows_recent_dir_for(&env)
}

/// Lists every `*.lnk` file in `dir`, sorted by name for stable
/// output. Pure read-only: errors propagate.
pub fn list_lnk_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let is_lnk = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
        if is_lnk {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// `*.lnk` file name → [`RecentEntry`] fallback (no target in the link).
pub fn recent_entry_from_lnk_name(file_name: &str) -> RecentEntry {
    let stem = file_name.strip_suffix(".lnk").unwrap_or(file_name);
    RecentEntry {
        path: stem.to_owned(),
        name: stem.to_owned(),
        opened_at: None,
        modified_at: None,
    }
}

/// Extracts a target path from raw `.lnk` bytes, best-effort.
///
/// A full MS-SHLLINK parse is out of scope without the `lnk` crate; this
/// pure scan decodes NUL-separated UTF-16LE runs and returns the first
/// that looks like an absolute Windows path (`X:\…` / `X:/…` / `\\…`).
/// Returns `None` when no such run exists (the caller falls back to
/// the link name). Never panics on malformed input.
pub fn parse_lnk_target(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 0x4C {
        return None;
    }
    // Header sanity: size field + signature (MS-SHLLINK).
    if u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) != 0x4C {
        return None;
    }
    if u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) != 0x0000004C {
        return None;
    }
    let mut runs: Vec<String> = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let unit = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        if unit == 0 {
            if current.len() >= 4 {
                if let Ok(text) = String::from_utf16(&current) {
                    runs.push(text);
                }
            }
            current.clear();
            i += 2;
            continue;
        }
        if (0x20..0x7F).contains(&u32::from(unit)) {
            current.push(unit);
        } else {
            current.clear();
        }
        i += 2;
    }
    runs.into_iter().find(|text| {
        let chars: Vec<char> = text.chars().collect();
        looks_like_absolute_path(&chars)
    })
}

fn looks_like_absolute_path(chars: &[char]) -> bool {
    if chars.is_empty() {
        return false;
    }
    // Drive: `X:\` or `X:/`.
    if chars.len() >= 3
        && chars[0].is_ascii_alphabetic()
        && chars[1] == ':'
        && (chars[2] == '\\' || chars[2] == '/')
    {
        return true;
    }
    // UNC: starts with two backslashes.
    chars.len() >= 2 && chars[0] == '\\' && chars[1] == '\\'
}

/// [`RecentEntry`] for one `.lnk` file: parsed target when available,
/// otherwise the link stem; `modified_at` from the file on disk.
pub fn recent_entry_from_lnk(path: &Path) -> io::Result<RecentEntry> {
    let bytes = std::fs::read(path)?;
    let modified_at = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|when| {
            when.duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|ago| ago.as_secs() as i64)
        });
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("recent.lnk")
        .to_owned();
    let target = parse_lnk_target(&bytes);
    let mut entry = match target {
        Some(target) => RecentEntry::new(target, None),
        None => recent_entry_from_lnk_name(&file_name),
    };
    entry.modified_at = modified_at;
    Ok(entry)
}

/// Reads every `*.lnk` under `dir` into [`RecentEntry`]s (sorted by
/// link name). Read-only and fixture-friendly: callers pass the
/// injected directory.
pub fn read_recent_folder(dir: &Path) -> io::Result<Vec<RecentEntry>> {
    let mut out = Vec::new();
    for path in list_lnk_files(dir)? {
        out.push(recent_entry_from_lnk(&path)?);
    }
    Ok(out)
}

/// Reads the live Windows Recent folder, if present (empty otherwise).
pub fn read_windows_recent() -> Vec<RecentEntry> {
    let Some(dir) = windows_recent_dir() else {
        return Vec::new();
    };
    read_recent_folder(&dir).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn entry(path: &str) -> RecentEntry {
        RecentEntry::new(path, None)
    }

    #[test]
    fn merge_prefers_store_dedupes_and_caps() {
        let store = vec![entry(r"C:\a\b.txt"), entry(r"C:\c\d.txt")];
        let folder = vec![
            entry(r"c:\a\b.txt"),
            entry(r"C:\e\f.txt"),
            entry(r"C:\g\h.txt"),
        ];
        let merged = merge_recent(store, folder, 3);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].path, r"C:\a\b.txt");
        assert_eq!(merged[1].path, r"C:\c\d.txt");
        assert_eq!(merged[2].path, r"C:\e\f.txt");
        assert!(merge_recent(vec![entry(r"C:\a\b")], vec![], 0).is_empty());
    }

    #[test]
    fn empty_query_gate_and_items() {
        let entries = vec![entry(r"C:\Docs\invoice.pdf")];
        assert_eq!(recent_items_for_query("", &entries).len(), 1);
        assert_eq!(recent_items_for_query("   ", &entries).len(), 1);
        assert!(recent_items_for_query("invoice", &entries).is_empty());
        let item = recent_to_search_item(&entries[0]);
        assert_eq!(item.kind, ItemKind::File);
        assert_eq!(item.title, "invoice.pdf");
        assert_eq!(item.file_path(), Some(r"C:\Docs\invoice.pdf"));
        assert_eq!(item.extension, "pdf");
    }

    #[test]
    fn recent_dir_uses_injected_env() {
        let mut env = HashMap::new();
        env.insert(
            "APPDATA".to_owned(),
            r"C:\Users\Al\AppData\Roaming".to_owned(),
        );
        let dir = windows_recent_dir_for(&env).expect("recent dir");
        assert_eq!(
            dir,
            PathBuf::from(r"C:\Users\Al\AppData\Roaming\Microsoft\Windows\Recent")
        );
        assert!(windows_recent_dir_for(&HashMap::new()).is_none());
        let mut blank = HashMap::new();
        blank.insert("APPDATA".to_owned(), "   ".to_owned());
        assert!(windows_recent_dir_for(&blank).is_none());
    }

    #[test]
    fn lnk_parser_extracts_target_or_falls_back() {
        // Minimal MS-SHLLINK fixture: header + UTF-16LE target.
        let mut bytes = vec![0u8; 0x7C];
        bytes[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
        bytes[4..8].copy_from_slice(&0x0000004Cu32.to_le_bytes());
        let target = "C:\\Docs\\invoice.pdf";
        for unit in target.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(parse_lnk_target(&bytes).as_deref(), Some(target));
        assert!(parse_lnk_target(b"not a link").is_none());
        assert!(parse_lnk_target(&[0u8; 4]).is_none());
        let fallback = recent_entry_from_lnk_name("invoice.pdf.lnk");
        assert_eq!(fallback.name, "invoice.pdf");
        assert_eq!(fallback.path, "invoice.pdf");
    }

    #[test]
    fn read_recent_folder_from_injected_dir() {
        let dir = std::env::temp_dir().join(format!("zug-srch15-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("note.txt"), b"ignore me").expect("txt");
        let mut bytes = vec![0u8; 0x7C];
        bytes[0..4].copy_from_slice(&0x4Cu32.to_le_bytes());
        bytes[4..8].copy_from_slice(&0x0000004Cu32.to_le_bytes());
        for unit in "C:\\Docs\\report.docx".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(dir.join("report.docx.lnk"), &bytes).expect("lnk");
        std::fs::write(dir.join("mystery.lnk"), b"not a link").expect("lnk");
        let entries = read_recent_folder(&dir).expect("read");
        assert_eq!(entries.len(), 2);
        assert!(
            entries.iter().any(|e| e.path == "C:\\Docs\\report.docx"),
            "{entries:?}"
        );
        assert!(entries.iter().any(|e| e.name == "mystery"), "{entries:?}");
        let items = recent_search_items(&entries);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.kind == ItemKind::File));
    }
}
