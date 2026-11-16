//! SRCH-17 — Browse folders inline (Tab / Shift+Tab).
//!
//! Raycast parity (`docs/spec/features/SRCH-17.md`): typing a path
//! offers the folder contents inline; `Shift+Tab` goes to the parent
//! directory. Same, plus a `Ctrl+Shift+P` sort toggle and fuzzy
//! filtering of the current folder's entries.
//!
//! * [`parse_path_query`] / [`is_path_query`] — classifies the raw
//!   query as [`PathQuery`] or `None`: drive paths (`C:\…`), home
//!   paths (`~\…`, `~/…`), env-var paths (`%APPDATA%\…`) and UNC
//!   paths (`\\…`). The last segment is the fuzzy `filter`; the rest
//!   is the `dir` being browsed (e.g. `C:\Users\hdr` browses
//!   `C:\Users` filtered by `hdr`). Plain words are `None`.
//! * [`expand_path`] — resolves `~` and `%VAR%` against injected
//!   `home` / `env` (pure; tests pass fixtures, the shell passes the
//!   real process env).
//! * [`FolderBrowser`] — the browsable state: `dir`, `filter`, sort
//!   mode, and the entry list. Created from an injected file tree
//!   ([`FolderBrowser::from_entries`]) or from disk
//!   ([`list_dir`]); [`FolderBrowser::visible_entries`] applies the
//!   fuzzy filter and sort; [`FolderBrowser::search_items`] renders
//!   rows; [`on_shift_tab`] returns the parent browser (or `None` at
//!   a root); [`on_sort_toggle`] cycles the sort mode.
//! * Sort cycle for `Ctrl+Shift+P`: `Name` -> `Modified` -> `Size`
//!   -> `Name` (see [`SortMode::next`]).
//!
//! Disk access is isolated in [`list_dir`]; matching, parent math,
//! expansion and sorting are pure string/pure logic, so unit tests
//! run on an injected fixture tree with no disk or env access.

use std::collections::HashMap;
use std::io;
use std::path::Path;

use crate::item::{ItemKind, SearchItem};

/// One browsable entry (fixture-injectable file tree node).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// Display name (single path segment).
    pub name: String,
    /// Full path.
    pub path: String,
    /// Whether the entry is a directory.
    pub is_dir: bool,
    /// Size in bytes (files; `0` for directories/fixtures).
    pub size: u64,
    /// Last-modified epoch seconds (`0` for fixtures).
    pub modified_at: i64,
}

impl DirEntry {
    /// A directory fixture entry.
    pub fn dir(name: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            is_dir: true,
            size: 0,
            modified_at: 0,
        }
    }

    /// A file fixture entry with `size` / `modified_at`.
    pub fn file(
        name: impl Into<String>,
        path: impl Into<String>,
        size: u64,
        modified_at: i64,
    ) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            is_dir: false,
            size,
            modified_at,
        }
    }
}

/// Sort order for folder entries (`Ctrl+Shift+P` cycles).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SortMode {
    /// Alphabetical by name (default).
    #[default]
    Name,
    /// Newest first.
    Modified,
    /// Largest first.
    Size,
}

impl SortMode {
    /// Stable label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Modified => "modified",
            Self::Size => "size",
        }
    }

    /// Next mode in the `Ctrl+Shift+P` cycle.
    pub fn next(self) -> Self {
        match self {
            Self::Name => Self::Modified,
            Self::Modified => Self::Size,
            Self::Size => Self::Name,
        }
    }
}

/// A parsed path query: the directory being browsed plus the fuzzy
/// filter for its entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathQuery {
    /// Directory to browse (`C:\Users`, `~\…`, `%APPDATA%\…`).
    pub dir: String,
    /// Fuzzy filter for entry names (last typed segment).
    pub filter: String,
}

/// Splits `raw` at the last path separator into `dir` + `filter`.
///
/// `C:\Users\hdr` -> (`C:\Users`, `hdr`); `C:\` -> (`C:\`, ``);
/// `C:\Users\` -> (`C:\Users`, ``); `~\Doc` -> (`~`, `Doc`).
fn split_dir_filter(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    // Root forms like `C:\` / `C:/` browse themselves with no filter.
    if trimmed.len() == 3 && trimmed.as_bytes()[1] == b':' {
        return (trimmed.to_owned(), String::new());
    }
    match trimmed.rfind(['\\', '/']) {
        Some(idx) if idx > 0 => {
            let dir = trimmed[..idx].to_owned();
            let filter = trimmed[idx + 1..].to_owned();
            // `C:\x` splits with dir `C:`; keep the drive root whole.
            let dir = if dir.len() == 2 && dir.as_bytes()[1] == b':' {
                format!("{dir}\\")
            } else {
                dir
            };
            (dir, filter)
        }
        _ => (trimmed.to_owned(), String::new()),
    }
}

/// Classifies `query` as a path query, or `None` for plain text.
///
/// Path forms: `X:\…` / `X:/…`, `~\…` / `~/…` / `~`, `%VAR%…`,
/// `\\…` (UNC). Anything else (including a bare `%` with no closing
/// `%`, and plain words) is `None`.
pub fn parse_path_query(query: &str) -> Option<PathQuery> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let shaped = (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || trimmed.starts_with(['~', '%', '\\']);
    if !shaped {
        return None;
    }
    if trimmed.starts_with('%') && !has_closing_percent(trimmed) {
        return None;
    }
    let (dir, filter) = split_dir_filter(trimmed);
    if dir.is_empty() {
        return None;
    }
    Some(PathQuery { dir, filter })
}

/// Whether `query` is a path query (see [`parse_path_query`]).
pub fn is_path_query(query: &str) -> bool {
    parse_path_query(query).is_some()
}

fn has_closing_percent(text: &str) -> bool {
    text[1..].contains('%')
}

/// Expands `dir` against injected `home` / `env`.
///
/// * leading `~` -> `home` (`~` alone or `~\…` / `~/…`);
/// * every `%VAR%` -> `env[VAR]` (unknown variables left verbatim);
/// * anything else passes through unchanged.
pub fn expand_path(dir: &str, home: &str, env: &HashMap<String, String>) -> String {
    let mut out = dir.to_owned();
    if out == "~" || out.starts_with("~/") || out.starts_with("~\\") {
        out = format!("{home}{}", &out[1..]);
    }
    let mut rebuilt = String::new();
    let mut rest = out.as_str();
    while let Some(start) = rest.find('%') {
        rebuilt.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            match env.get(name) {
                Some(value) => rebuilt.push_str(value),
                None => {
                    rebuilt.push('%');
                    rebuilt.push_str(name);
                    rebuilt.push('%');
                }
            }
            rest = &after[end + 1..];
        } else {
            rebuilt.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    rebuilt.push_str(rest);
    rebuilt
}

/// Parent directory of `path` (`C:\Users\Al` -> `C:\Users`).
///
/// Returns `None` at a root (`C:\`, `\\server\share`, a single
/// segment) and for empty input. Pure string math (both separators).
pub fn parent_dir(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "~" {
        return None;
    }
    match trimmed.rfind(['\\', '/']) {
        Some(0) => None,
        Some(idx) => {
            let parent = &trimmed[..idx];
            // `C:\Users` -> `C:`; restore the root slash as `C:\`.
            let parent = if parent.len() == 2 && parent.as_bytes()[1] == b':' {
                format!("{parent}\\")
            } else {
                parent.to_owned()
            };
            if parent.is_empty() {
                None
            } else {
                Some(parent)
            }
        }
        None => None,
    }
}

/// Matches a fuzzy `filter` against an entry `name`: case-insensitive
/// prefix first, then substring (deterministic, typo-free, matching
/// the browser quick-filter contract).
fn matches_filter(name: &str, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    let want = filter.to_ascii_lowercase();
    lower.starts_with(&want) || lower.contains(&want)
}

/// The folder-browser state: current directory, fuzzy filter, sort
/// mode, and the entry list for the directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderBrowser {
    /// Directory being browsed (verbatim, unexpanded — see
    /// [`expand_path`] for the disk form).
    pub dir: String,
    /// Fuzzy filter for entry names.
    pub filter: String,
    /// Sort order (`Ctrl+Shift+P` cycles it).
    pub sort: SortMode,
    /// Entries of `dir` (injected in tests, from [`list_dir`] in the shell).
    pub entries: Vec<DirEntry>,
}

impl FolderBrowser {
    /// Builds a browser from an injected entry list (pure, no disk).
    pub fn from_entries(
        dir: impl Into<String>,
        filter: impl Into<String>,
        entries: Vec<DirEntry>,
    ) -> Self {
        Self {
            dir: dir.into(),
            filter: filter.into(),
            sort: SortMode::default(),
            entries,
        }
    }

    /// Entries matching the filter, sorted by `sort` (directories
    /// first at equal rank so parents always lead).
    pub fn visible_entries(&self) -> Vec<DirEntry> {
        let mut visible: Vec<DirEntry> = self
            .entries
            .iter()
            .filter(|entry| matches_filter(&entry.name, &self.filter))
            .cloned()
            .collect();
        match self.sort {
            SortMode::Name => visible.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
            SortMode::Modified => visible.sort_by_key(|a| std::cmp::Reverse(a.modified_at)),
            SortMode::Size => visible.sort_by_key(|a| std::cmp::Reverse(a.size)),
        }
        visible.sort_by_key(|entry| !entry.is_dir);
        visible
    }

    /// Rows for the visible entries (dirs `Folder`, files `File`).
    pub fn search_items(&self) -> Vec<SearchItem> {
        self.visible_entries()
            .iter()
            .map(|entry| {
                let kind = if entry.is_dir {
                    ItemKind::Folder
                } else {
                    ItemKind::File
                };
                SearchItem::new(entry.path.clone(), entry.name.clone(), kind)
                    .subtitle(self.dir.clone())
                    .path(entry.path.clone())
            })
            .collect()
    }

    /// Parent browser for `Shift+Tab` (`None` at a root).
    pub fn parent_browser(&self, entries: Vec<DirEntry>) -> Option<Self> {
        let parent = parent_dir(&self.dir)?;
        Some(Self {
            dir: parent,
            filter: String::new(),
            sort: self.sort,
            entries,
        })
    }
}

/// `Shift+Tab`: the parent browser, given the parent's injected
/// entries; `None` at a root (no movement).
pub fn on_shift_tab(
    browser: &FolderBrowser,
    parent_entries: Vec<DirEntry>,
) -> Option<FolderBrowser> {
    browser.parent_browser(parent_entries)
}

/// `Ctrl+Shift+P`: the same browser with the sort mode cycled.
pub fn on_sort_toggle(browser: &FolderBrowser) -> FolderBrowser {
    let mut next = browser.clone();
    next.sort = browser.sort.next();
    next
}

/// Lists `dir` from disk (sorted by name, deterministic).
///
/// Read-only; errors propagate. Unit tests use injected entries
/// instead (see [`FolderBrowser::from_entries`]).
pub fn list_dir(dir: &str) -> io::Result<Vec<DirEntry>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(Path::new(dir))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let path_string = path.to_string_lossy().into_owned();
        let metadata = entry.metadata().ok();
        let is_dir = metadata.as_ref().is_some_and(|meta| meta.is_dir());
        let size = metadata.as_ref().map(|meta| meta.len()).unwrap_or(0);
        let modified_at = metadata
            .and_then(|meta| meta.modified().ok())
            .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|ago| ago.as_secs() as i64)
            .unwrap_or(0);
        out.push(DirEntry {
            name,
            path: path_string,
            is_dir,
            size,
            modified_at,
        });
    }
    out.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Vec<DirEntry> {
        vec![
            DirEntry::dir("Users", r"C:\Users"),
            DirEntry::dir("Program Files", r"C:\Program Files"),
            DirEntry::file("pagefile.sys", r"C:\pagefile.sys", 500, 10),
            DirEntry::file("hiberfil.sys", r"C:\hiberfil.sys", 900, 30),
            DirEntry::file("DumpStack.log", r"C:\DumpStack.log", 100, 20),
        ]
    }

    #[test]
    fn path_forms_detect_and_split() {
        let q = parse_path_query(r"C:\Users\hdr").expect("drive");
        assert_eq!(q.dir, r"C:\Users");
        assert_eq!(q.filter, "hdr");
        let root = parse_path_query(r"C:\").expect("root");
        assert_eq!(root.dir, r"C:\");
        assert_eq!(root.filter, "");
        let home = parse_path_query(r"~\Docs\inv").expect("home");
        assert_eq!(home.dir, r"~\Docs");
        assert_eq!(home.filter, "inv");
        let env = parse_path_query(r"%APPDATA%\Microsoft\rec").expect("env");
        assert_eq!(env.dir, r"%APPDATA%\Microsoft");
        assert_eq!(env.filter, "rec");
        let unc = parse_path_query(r"\\srv\share\dat").expect("unc");
        assert_eq!(unc.dir, r"\\srv\share");
        assert_eq!(unc.filter, "dat");
        for plain in ["arc", "hdr", "open files", "", "%unclosed"] {
            assert!(parse_path_query(plain).is_none(), "{plain:?}");
            assert!(!is_path_query(plain));
        }
    }

    #[test]
    fn expand_uses_injected_home_and_env() {
        let mut env = HashMap::new();
        env.insert(
            "APPDATA".to_owned(),
            r"C:\Users\Al\AppData\Roaming".to_owned(),
        );
        assert_eq!(
            expand_path(r"%APPDATA%\Microsoft", r"C:\Users\Al", &env),
            r"C:\Users\Al\AppData\Roaming\Microsoft"
        );
        assert_eq!(
            expand_path(r"~\Docs", r"C:\Users\Al", &env),
            r"C:\Users\Al\Docs"
        );
        assert_eq!(expand_path("~", r"C:\Users\Al", &env), r"C:\Users\Al");
        // Unknown variables pass through verbatim.
        assert_eq!(expand_path(r"%NOPE%\x", r"C:\Users\Al", &env), r"%NOPE%\x");
        assert_eq!(expand_path(r"C:\Users", r"D:\x", &env), r"C:\Users");
    }

    #[test]
    fn parent_math_and_shift_tab() {
        assert_eq!(parent_dir(r"C:\Users\Al"), Some(r"C:\Users".to_owned()));
        assert_eq!(parent_dir(r"C:\Users"), Some(r"C:\".to_owned()));
        assert_eq!(parent_dir(r"C:\"), None);
        assert_eq!(parent_dir(""), None);
        let browser = FolderBrowser::from_entries(r"C:\Users\Al", "", tree());
        let parent = on_shift_tab(&browser, tree()).expect("parent");
        assert_eq!(parent.dir, r"C:\Users");
        assert!(parent.filter.is_empty());
        assert_eq!(parent.sort, SortMode::Name);
        let root = FolderBrowser::from_entries(r"C:\", "", tree());
        assert!(on_shift_tab(&root, tree()).is_none());
    }

    #[test]
    fn sort_toggle_cycles_and_orders() {
        let browser = FolderBrowser::from_entries(r"C:\", "", tree());
        assert_eq!(browser.visible_entries()[0].name, "Program Files");
        assert_eq!(browser.sort, SortMode::Name);
        let by_modified = on_sort_toggle(&browser);
        assert_eq!(by_modified.sort, SortMode::Modified);
        // Directories always lead; files order newest-first.
        assert_eq!(by_modified.visible_entries()[0].name, "Users");
        let files: Vec<String> = by_modified
            .visible_entries()
            .into_iter()
            .filter(|entry| !entry.is_dir)
            .map(|entry| entry.name.clone())
            .collect();
        assert_eq!(files[0], "hiberfil.sys");
        let by_size = on_sort_toggle(&by_modified);
        assert_eq!(by_size.sort, SortMode::Size);
        assert_eq!(
            by_size
                .visible_entries()
                .into_iter()
                .find(|entry| !entry.is_dir)
                .expect("size first")
                .name,
            "hiberfil.sys"
        );
        let back = on_sort_toggle(&by_size);
        assert_eq!(back.sort, SortMode::Name);
        assert_eq!(back.visible_entries()[0].name, "Program Files");
    }

    #[test]
    fn fuzzy_filter_and_items() {
        let browser = FolderBrowser::from_entries(r"C:\", "use", tree());
        let visible = browser.visible_entries();
        let names: Vec<&str> = visible.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["Users"]);
        let browser = FolderBrowser::from_entries(r"C:\", "sys", tree());
        let items = browser.search_items();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.kind == ItemKind::File));
        assert!(items.iter().all(|item| item.file_path().is_some()));
        let dir_items = FolderBrowser::from_entries(r"C:\", "", tree()).search_items();
        assert_eq!(dir_items[0].kind, ItemKind::Folder);
    }

    #[test]
    fn list_dir_reads_an_injected_temp_dir() {
        let base = std::env::temp_dir().join(format!("zug-srch17-{}", std::process::id()));
        let sub = base.join("Docs");
        std::fs::create_dir_all(base.clone()).expect("base");
        std::fs::create_dir_all(sub.clone()).expect("sub");
        std::fs::write(base.join("a.txt"), b"hello").expect("a");
        let entries = list_dir(&base.to_string_lossy()).expect("list");
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["a.txt", "Docs"]);
        assert!(
            entries
                .iter()
                .find(|entry| entry.name == "Docs")
                .expect("docs")
                .is_dir
        );
        assert!(list_dir(r"C:\no-such-zug-dir").is_err());
    }
}
