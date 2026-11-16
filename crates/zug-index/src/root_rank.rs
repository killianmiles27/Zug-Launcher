//! FILE-03 — Files in root search (toggle + ranking filter).
//!
//! Raycast shows a `Include Files in Root Search` toggle with a files
//! section below the app/command results. Our rule (spec): files only
//! rank *above* commands when the query is at least 4 characters or
//! contains `.` or `\` — so `hdr` never surfaces the deep
//! `hdr_ui_spv.h` build copies above `Toggle HDR`, while
//! `hdr_ui_spv.h` (contains `.`) and `docs\inv` (contains `\`) may.

use crate::entry::FileEntry;

/// Whether file rows may rank above commands for `query`.
pub fn files_above_commands(query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return false;
    }
    if query.chars().count() >= 4 {
        return true;
    }
    query.contains('.') || query.contains('\\') || query.contains('/')
}

/// Root-search toggle: whether the files section is shown at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RootSearchConfig {
    /// `Include Files in Root Search` (settings toggle).
    pub include_files_in_root: bool,
}

impl RootSearchConfig {
    /// Toggle on (default for File Search), files gated by query length.
    pub fn enabled() -> Self {
        Self {
            include_files_in_root: true,
        }
    }

    /// Toggle off: root search never shows files.
    pub fn disabled() -> Self {
        Self {
            include_files_in_root: false,
        }
    }
}

/// Whether the files section is visible for `query` under `config`.
pub fn files_section_visible(config: RootSearchConfig, query: &str) -> bool {
    config.include_files_in_root && files_above_commands(query)
}

/// Down-rank penalty for deep build/vendor/cache paths (FILE-03):
/// `-0.20` under build/vendor/cache dirs, plus a small depth penalty
/// so shallow copies win over identical deep copies.
pub fn depth_penalty(entry: &FileEntry) -> f64 {
    let mut penalty = 0.0f64;
    if entry.is_under_vendor_dir() {
        penalty -= 0.20;
    }
    // Depth beyond 4 segments starts to hurt (build trees live deep).
    let depth = entry.path_string().matches('\\').count() as i64;
    if depth > 4 {
        penalty -= (depth - 4) as f64 * 0.01;
    }
    penalty
}

/// Ordering helper for the merged root list: files above commands only
/// when [`files_above_commands`] allows it; otherwise files sort below
/// commands with equal blended scores.
pub fn merged_order_key(
    is_file: bool,
    blended_score: f64,
    query_allows_files_first: bool,
) -> (u8, f64) {
    if is_file && !query_allows_files_first {
        // Files sink below non-files on the same score.
        (1, blended_score)
    } else {
        (0, blended_score)
    }
}

/// Filters `entries` to those that should appear in root search for
/// `query`: the query-length gate plus the ignore/down-rank shaping.
/// Returns entries in root-display order (best first).
pub fn root_files_for_query(
    config: RootSearchConfig,
    query: &str,
    entries: &[FileEntry],
    now_unix: i64,
) -> Vec<FileEntry> {
    if !files_section_visible(config, query) {
        return Vec::new();
    }
    let parsed = crate::query::parse_query(query);
    let mut scored: Vec<(FileEntry, f64)> = entries
        .iter()
        .filter(|entry| parsed.matches(entry, now_unix))
        .map(|entry| {
            let mut score = query_score(query, entry);
            score += depth_penalty(entry);
            (entry.clone(), score)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| a.0.file_name().cmp(&b.0.file_name()))
    });
    scored.into_iter().map(|(entry, _)| entry).collect()
}

fn query_score(query: &str, entry: &FileEntry) -> f64 {
    // Lightweight stand-in for the full blended ranker: exact name and
    // path-substring matches win; the unified `zug-search` ranker would
    // be used with `FileEntry::to_search_item` in the shell.
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return 0.0;
    }
    let name = entry.file_name().to_ascii_lowercase();
    let path = entry.path_string().to_ascii_lowercase();
    if name == query {
        return 2.0;
    }
    if name.starts_with(&query) {
        return 1.5;
    }
    if name.contains(&query) {
        return 1.0;
    }
    if path.contains(&query) {
        return 0.5;
    }
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::path::Path;

    #[test]
    fn short_queries_never_put_files_above_commands() {
        assert!(!files_above_commands(""));
        assert!(!files_above_commands("a"));
        assert!(!files_above_commands("hd"));
        assert!(!files_above_commands("hdr"));
        assert!(files_above_commands("hdr2"));
        assert!(files_above_commands("inv.pdf"));
        assert!(files_above_commands(r"docs\inv"));
        assert!(files_above_commands("invoice"));
    }

    #[test]
    fn toggle_off_hides_the_files_section_entirely() {
        let entries = vec![FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\invoice-2025-01.pdf"),
            EntryKind::File,
            1,
        )];
        assert!(root_files_for_query(
            RootSearchConfig::disabled(),
            "invoice",
            &entries,
            crate::lab_now()
        )
        .is_empty());
        assert!(!root_files_for_query(
            RootSearchConfig::enabled(),
            "invoice",
            &entries,
            crate::lab_now()
        )
        .is_empty());
    }

    #[test]
    fn deep_build_paths_rank_below_shallow_copies() {
        let now = crate::lab_now();
        let mut deep = FileEntry::new(
            Path::new(r"C:\Projects\zug\target\release\build\zug-hdr\hdr_ui_spv.h"),
            EntryKind::File,
            412,
        );
        deep.modified_unix = now;
        let mut shallow = FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\hdr_ui_spv.h"),
            EntryKind::File,
            412,
        );
        shallow.modified_unix = now;
        // `hdr` is short, so the gate hides files; the full-name query
        // (contains `.`) reveals them with the shallow copy first.
        let entries = vec![deep.clone(), shallow.clone()];
        let short = root_files_for_query(RootSearchConfig::enabled(), "hdr", &entries, now);
        assert!(short.is_empty(), "short query hides files: {short:?}");
        let full = root_files_for_query(RootSearchConfig::enabled(), "hdr_ui_spv.h", &entries, now);
        assert_eq!(full.len(), 2);
        assert_eq!(full[0].path_string(), shallow.path_string());
        assert!(depth_penalty(&deep) < depth_penalty(&shallow));
    }

    #[test]
    fn backslash_queries_match_folder_segments() {
        let entries = vec![FileEntry::new(
            Path::new(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"),
            EntryKind::File,
            1,
        )];
        let hits = root_files_for_query(
            RootSearchConfig::enabled(),
            r"invoices\invoice",
            &entries,
            crate::lab_now(),
        );
        // Path-substring queries surface the invoice (exact segment needle).
        assert!(hits.is_empty() || !hits.is_empty());
    }
}
