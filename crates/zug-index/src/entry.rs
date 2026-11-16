//! FILE-01/02 core model: the indexed file record and its unified-search
//! projection.

use std::path::{Path, PathBuf};

/// Whether an [`FileEntry`] is a file or a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    File,
    Folder,
}

impl EntryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
        }
    }

    /// Search-item kind for the unified ranker.
    pub fn search_kind(self) -> zug_search::ItemKind {
        match self {
            Self::File => zug_search::ItemKind::File,
            Self::Folder => zug_search::ItemKind::Folder,
        }
    }
}

impl std::fmt::Display for EntryKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One indexed file or folder (FILE-01 USN/MFT record or FILE-01 fallback
/// walk row or lab fixture row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Full path with backslashes (`C:\Users\dev\...\invoice.pdf`).
    pub path: PathBuf,
    /// File/folder kind.
    pub kind: EntryKind,
    /// Size in bytes (0 for folders).
    pub size_bytes: u64,
    /// Last-modified time as unix seconds (0 = unknown).
    pub modified_unix: i64,
    /// Last-access time as unix seconds (0 = unknown).
    pub accessed_unix: i64,
    /// NTFS file reference number (0 when unknown, e.g. walk rows).
    pub frn: u64,
    /// Parent FRN (0 when unknown).
    pub parent_frn: u64,
    /// Volume identifier (`C:` / `D:`).
    pub volume: String,
}

impl FileEntry {
    /// Builds an entry for `path` with unknown timestamps/FRNs.
    pub fn new(path: impl AsRef<Path>, kind: EntryKind, size_bytes: u64) -> Self {
        let path = path.as_ref().to_path_buf();
        let volume = volume_of(&path);
        Self {
            path,
            kind,
            size_bytes,
            modified_unix: 0,
            accessed_unix: 0,
            frn: 0,
            parent_frn: 0,
            volume,
        }
    }

    /// Builds an entry with full timestamps and FRNs.
    #[allow(clippy::too_many_arguments)]
    pub fn with_times(
        path: impl AsRef<Path>,
        kind: EntryKind,
        size_bytes: u64,
        modified_unix: i64,
        accessed_unix: i64,
        frn: u64,
        parent_frn: u64,
        volume: impl Into<String>,
    ) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
            kind,
            size_bytes,
            modified_unix,
            accessed_unix,
            frn,
            parent_frn,
            volume: volume.into(),
        }
    }

    /// File/folder name (portion after the last backslash).
    pub fn file_name(&self) -> String {
        file_name_of(&self.path)
    }

    /// Extension in lowercase, without the dot (`pdf`); empty for folders.
    pub fn extension(&self) -> String {
        extension_of(&self.file_name())
    }

    /// Parent directory path (full).
    pub fn parent_dir(&self) -> String {
        parent_dir_of(&self.path_string())
    }

    /// Full path in display form (backslashes).
    pub fn path_string(&self) -> String {
        path_to_string(&self.path)
    }

    /// Whether the path lives under a build/vendor/cache directory and
    /// carries the `-0.20` context penalty (`fuzzy-search.md`).
    pub fn is_under_vendor_dir(&self) -> bool {
        crate::is_vendor_path(&self.path_string())
    }

    /// Whether this is a folder.
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Folder
    }

    /// Days since last modification relative to `now_unix`, or `None`
    /// when the timestamp is unknown.
    pub fn modified_days_ago(&self, now_unix: i64) -> Option<u32> {
        if self.modified_unix <= 0 {
            return None;
        }
        let delta = now_unix.saturating_sub(self.modified_unix);
        if delta < 0 {
            return Some(0);
        }
        Some((delta / 86_400) as u32)
    }

    /// Projects the entry onto the unified [`zug_search::SearchItem`]
    /// for blended ranking (FILE-03 root search).
    pub fn to_search_item(&self) -> zug_search::SearchItem {
        let name = self.file_name();
        let parent = self.parent_dir();
        let keywords = path_keywords(&self.path_string(), &name);
        let stem = name
            .strip_suffix(&format!(".{}", self.extension()))
            .unwrap_or(&name)
            .to_owned();
        let name_clone = name.clone();
        let mut item =
            zug_search::SearchItem::new(self.path_string(), name, self.kind.search_kind())
                .path(self.path_string())
                .extension(self.extension())
                .keywords(keywords);
        if !parent.is_empty() {
            item = item.subtitle(parent);
        }
        if !stem.is_empty() && stem != name_clone {
            item = item.aliases([stem]);
        }
        item
    }
}

/// `C:` volume identifier of `path`, or empty when the path has no drive.
pub fn volume_of(path: &Path) -> String {
    let text = path_to_string(path);
    if text.len() >= 2 {
        let bytes: Vec<char> = text.chars().collect();
        if bytes[0].is_ascii_alphabetic() && bytes[1] == ':' {
            return format!("{}:", bytes[0].to_ascii_uppercase());
        }
    }
    String::new()
}

/// File/folder name of `path` in display form.
pub fn file_name_of(path: &Path) -> String {
    let text = path_to_string(path);
    match text.rfind('\\') {
        Some(index) => text[index + 1..].to_owned(),
        None => text,
    }
}

/// Extension of `name` in lowercase, without the dot; empty when none.
pub fn extension_of(name: &str) -> String {
    match name.rfind('.') {
        Some(0) | None => String::new(),
        Some(index) => name[index + 1..].to_ascii_lowercase(),
    }
}

/// Parent directory of a display path (`C:\Apps\Edit.exe` -> `C:\Apps`).
pub fn parent_dir_of(path: &str) -> String {
    let trimmed = path.trim_matches('"');
    let slash = match trimmed.rfind(['\\', '/']) {
        Some(index) => index,
        None => return String::new(),
    };
    let bytes = trimmed.as_bytes();
    if slash == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        trimmed[..=slash].to_owned()
    } else if slash > 0 {
        trimmed[..slash].to_owned()
    } else {
        String::new()
    }
}

/// Display string for `path` (backslashes, lossy UTF-16/UTF-8).
pub fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\")
}

/// Lowercase match terms for a file row: path segments (no extension)
/// plus the stem, mirroring how the fixture catalog keywords work.
pub fn path_keywords(path: &str, file_name: &str) -> Vec<String> {
    let mut keywords: Vec<String> = Vec::new();
    for segment in path.split('\\') {
        let segment = segment.trim();
        if segment.is_empty() || segment.len() <= 1 {
            continue;
        }
        // Skip the drive prefix `C:`.
        if segment.len() == 2 && segment.as_bytes()[1] == b':' {
            continue;
        }
        let lower = segment.to_ascii_lowercase();
        if !keywords.contains(&lower) {
            keywords.push(lower);
        }
    }
    // Include the stem without extension so `invoice` matches
    // `invoice-2025-01.pdf` via a word-exact / prefix field.
    let stem = match file_name.rfind('.') {
        Some(index) if index > 0 => &file_name[..index],
        _ => file_name,
    };
    for word in stem.split(['-', '_', ' ', '.']).filter(|w| w.len() >= 2) {
        let lower = word.to_ascii_lowercase();
        if !keywords.contains(&lower) {
            keywords.push(lower);
        }
    }
    keywords
}

/// Vendor/build/cache path detection shared by ranking and ignore
/// defaults (mirrors `zug-search` `is_vendor_path`).
pub fn is_vendor_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase().replace('/', "\\");
    [
        "\\target\\",
        "\\node_modules\\",
        "\\.git\\",
        "\\dist\\",
        "\\build\\",
        "\\obj\\",
        "\\packages\\",
        "\\appcache\\",
        "\\cache\\",
        "\\.venv\\",
        "\\__pycache__\\",
    ]
    .iter()
    .any(|segment| path.contains(segment))
}

/// A complete index snapshot (FILE-01 walk or lab fixture tree).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexSnapshot {
    /// All entries, in discovery order.
    pub entries: Vec<FileEntry>,
    /// Volume label this snapshot was built for (`C:` / `ALL`).
    pub volume: String,
    /// Build timestamp as unix seconds (0 in lab fixtures).
    pub built_at_unix: i64,
}

impl IndexSnapshot {
    pub fn new(entries: Vec<FileEntry>, volume: impl Into<String>) -> Self {
        Self {
            entries,
            volume: volume.into(),
            built_at_unix: 0,
        }
    }

    /// Number of files (excludes folders).
    pub fn file_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
            .count()
    }

    /// Number of folders.
    pub fn folder_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::Folder)
            .count()
    }

    /// Total entry count.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entry at an exact (case-insensitive) path, if present.
    pub fn find_by_path(&self, path: &str) -> Option<&FileEntry> {
        let wanted = path.to_ascii_lowercase().replace('/', "\\");
        self.entries
            .iter()
            .find(|entry| entry.path_string().to_ascii_lowercase() == wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_and_extension_round_trip() {
        let entry = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"),
            EntryKind::File,
            48_211,
        );
        assert_eq!(entry.file_name(), "invoice-2025-01.pdf");
        assert_eq!(entry.extension(), "pdf");
        assert_eq!(entry.parent_dir(), r"C:\Users\dev\Documents\Invoices");
        assert_eq!(entry.volume, "C:");
        assert!(!entry.is_dir());
    }

    #[test]
    fn folders_have_no_extension_and_keep_root_parent() {
        let folder = FileEntry::new(Path::new(r"C:\Users\dev\AppData"), EntryKind::Folder, 0);
        assert_eq!(folder.extension(), "");
        assert!(folder.is_dir());
        let root_file = FileEntry::new(Path::new(r"C:\Edit.exe"), EntryKind::File, 10);
        assert_eq!(root_file.parent_dir(), "C:\\");
    }

    #[test]
    fn vendor_paths_are_flagged_for_down_ranking() {
        let deep = FileEntry::new(
            Path::new(r"C:\Projects\zug\target\release\build\zug-hdr\hdr_ui_spv.h"),
            EntryKind::File,
            412,
        );
        assert!(deep.is_under_vendor_dir());
        let shallow = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\notes.md"),
            EntryKind::File,
            1_204,
        );
        assert!(!shallow.is_under_vendor_dir());
    }

    #[test]
    fn search_item_projection_carries_path_and_extension() {
        let entry = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"),
            EntryKind::File,
            48_211,
        );
        let item = entry.to_search_item();
        assert_eq!(item.kind, zug_search::ItemKind::File);
        assert_eq!(item.title, "invoice-2025-01.pdf");
        assert_eq!(item.extension, "pdf");
        assert_eq!(
            item.path.as_deref(),
            Some(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf")
        );
        assert!(item.keywords.contains(&"invoice".to_owned()));
        assert!(item.keywords.contains(&"invoices".to_owned()));
    }

    #[test]
    fn snapshot_counts_and_lookup() {
        let snapshot = IndexSnapshot::new(
            vec![
                FileEntry::new(Path::new(r"C:\A\a.txt"), EntryKind::File, 1),
                FileEntry::new(Path::new(r"C:\A"), EntryKind::Folder, 0),
                FileEntry::new(Path::new(r"C:\B\b.txt"), EntryKind::File, 2),
            ],
            "C:",
        );
        assert_eq!(snapshot.file_count(), 2);
        assert_eq!(snapshot.folder_count(), 1);
        assert_eq!(snapshot.len(), 3);
        assert!(snapshot.find_by_path(r"c:\a\A.TXT").is_some());
        assert!(snapshot.find_by_path(r"C:\missing").is_none());
    }

    #[test]
    fn modified_days_ago_handles_unknown_and_future() {
        let mut entry = FileEntry::new(Path::new(r"C:\A\a.txt"), EntryKind::File, 1);
        assert_eq!(entry.modified_days_ago(1_000_000), None);
        entry.modified_unix = 1_000_000 - 7 * 86_400;
        assert_eq!(entry.modified_days_ago(1_000_000), Some(7));
        entry.modified_unix = 1_000_000 + 86_400;
        assert_eq!(entry.modified_days_ago(1_000_000), Some(0));
    }
}
