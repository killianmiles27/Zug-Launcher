//! FILE-02/03/04/05/10 orchestration: Search Files queries over an
//! index snapshot (ignore filtering + syntax filters + root ranking).
//!
//! This is the non-UI core the Search Files view calls: parse (FILE-04),
//! exclude ignored paths (FILE-05), score with vendor down-ranking
//! (FILE-03), and shape the wide-view rows (FILE-02).

use crate::entry::{FileEntry, IndexSnapshot};
use crate::metadata::{extract_details, FileDetails, FileRowViewModel};
use crate::query::parse_query;

/// One ranked Search Files hit: the entry, its details, and its score.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchFilesHit {
    /// Ranked entry.
    pub entry: FileEntry,
    /// Details panel data (header bytes supplied by the caller when known).
    pub details: FileDetails,
    /// View-model row for the wide list.
    pub row: FileRowViewModel,
    /// Blended score (higher ranks first).
    pub score: f64,
}

impl SearchFilesHit {
    /// Display title.
    pub fn title(&self) -> &str {
        &self.row.title
    }
}

/// Search Files options (FILE-02/03/05/10).
#[derive(Clone, Debug)]
pub struct SearchFilesOptions {
    /// Ignore rules (FILE-05).
    pub ignore: crate::ignore::IgnoreRules,
    /// Root-search gate (FILE-03).
    pub root: crate::root_rank::RootSearchConfig,
    /// Maximum hits (0 = only owned by the caller).
    pub limit: usize,
    /// Volume filter (empty = all).
    pub volume: String,
}

impl Default for SearchFilesOptions {
    fn default() -> Self {
        Self {
            ignore: crate::ignore::IgnoreRules::with_defaults(),
            root: crate::root_rank::RootSearchConfig::enabled(),
            limit: 200,
            volume: String::new(),
        }
    }
}

/// Runs a Search Files query over `snapshot` (stat-only details: header
/// bytes are `None`; callers that already hold headers use
/// [`search_files_with_headers`]).
pub fn search_files(
    snapshot: &IndexSnapshot,
    query: &str,
    options: &SearchFilesOptions,
    now_unix: i64,
) -> Vec<SearchFilesHit> {
    search_files_inner(snapshot, query, options, now_unix, |_| None)
}

/// Runs a Search Files query with per-file header bytes (images, PDFs,
/// markdown) for full detail extraction.
pub fn search_files_with_headers(
    snapshot: &IndexSnapshot,
    query: &str,
    options: &SearchFilesOptions,
    now_unix: i64,
    headers: &std::collections::HashMap<String, Vec<u8>>,
) -> Vec<SearchFilesHit> {
    search_files_inner(snapshot, query, options, now_unix, |entry| {
        headers.get(&entry.path_string()).cloned()
    })
}

fn search_files_inner(
    snapshot: &IndexSnapshot,
    query: &str,
    options: &SearchFilesOptions,
    now_unix: i64,
    mut headers: impl FnMut(&FileEntry) -> Option<Vec<u8>>,
) -> Vec<SearchFilesHit> {
    let parsed = parse_query(query);
    let query_trimmed = query.trim();
    // Empty query: recently used (FILE-02).
    if query_trimmed.is_empty() && !parsed.has_filters() {
        let recent = crate::metadata::recently_used(&snapshot.entries, options.limit);
        return recent
            .into_iter()
            .map(|entry| {
                let header = headers(&entry);
                let details = extract_details(&entry, header.as_deref());
                let row = FileRowViewModel::from_details(&details);
                SearchFilesHit {
                    entry,
                    details,
                    row,
                    score: 0.0,
                }
            })
            .collect();
    }
    let mut scored: Vec<SearchFilesHit> = Vec::new();
    for entry in &snapshot.entries {
        if !options.volume.is_empty()
            && entry.volume != options.volume
            && !entry.path_string().starts_with(&options.volume)
        {
            continue;
        }
        if !options
            .ignore
            .should_index(&entry.path_string(), entry.is_dir())
        {
            continue;
        }
        if !parsed.matches(entry, now_unix) {
            continue;
        }
        let mut score = parsed.score(entry);
        if !score.is_finite() {
            continue;
        }
        score += crate::root_rank::depth_penalty(entry);
        let header = headers(entry);
        let details = extract_details(entry, header.as_deref());
        let row = FileRowViewModel::from_details(&details);
        scored.push(SearchFilesHit {
            entry: entry.clone(),
            details,
            row,
            score,
        });
    }
    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.row.title.cmp(&b.row.title))
    });
    scored.truncate(options.limit.max(1));
    scored
}

/// Scopes applied to a snapshot (FILE-10): volume gate + auto-excluded
/// churn dirs. Returns a filtered snapshot (order preserved).
pub fn apply_scopes(
    snapshot: &IndexSnapshot,
    scopes: &crate::scopes::IndexScope,
    volumes: &[crate::scopes::VolumeInfo],
) -> IndexSnapshot {
    let kept = snapshot
        .entries
        .iter()
        .filter(|entry| {
            let kind = volumes
                .iter()
                .find(|v| v.volume() == entry.volume)
                .map(|v| v.kind)
                .unwrap_or(crate::scopes::DriveKind::Fixed);
            crate::scopes::volume_in_scope(scopes, &entry.volume, kind)
                && !crate::scopes::is_auto_excluded(scopes, &entry.path_string())
        })
        .cloned()
        .collect::<Vec<_>>();
    IndexSnapshot::new(kept, snapshot.volume.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::path::Path;

    fn snapshot() -> IndexSnapshot {
        let now = crate::lab_now();
        let mut entries = vec![
            FileEntry::new(
                Path::new(r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"),
                EntryKind::File,
                48_211,
            ),
            FileEntry::new(
                Path::new(r"C:\Users\dev\Documents\notes.md"),
                EntryKind::File,
                1_204,
            ),
            FileEntry::new(
                Path::new(r"C:\Users\dev\Desktop\screenshot-2026.png"),
                EntryKind::File,
                1_842_311,
            ),
            FileEntry::new(Path::new(r"C:\Users\dev\Documents"), EntryKind::Folder, 0),
            // Ignored (default-excluded) + deep vendor copies.
            FileEntry::new(
                Path::new(r"C:\Projects\zug\target\release\hdr_ui_spv.h"),
                EntryKind::File,
                412,
            ),
        ];
        for (index, entry) in entries.iter_mut().enumerate() {
            entry.modified_unix = now - (index as i64) * 86_400;
        }
        IndexSnapshot::new(entries, "C:")
    }

    #[test]
    fn empty_query_returns_recent_files_first() {
        let snap = snapshot();
        let hits = search_files(&snap, "", &SearchFilesOptions::default(), crate::lab_now());
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|hit| !hit.entry.is_dir()));
        // No folders in the empty-query recent list.
    }

    #[test]
    fn invoice_query_ranks_the_invoice_pdf_first() {
        let snap = snapshot();
        let hits = search_files(
            &snap,
            "invoice",
            &SearchFilesOptions::default(),
            crate::lab_now(),
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title(), "invoice-2025-01.pdf");
        assert!(hits[0].row.subtitle.contains("Invoices"));
    }

    #[test]
    fn ext_filter_and_ignore_rules_compose() {
        let snap = snapshot();
        let options = SearchFilesOptions::default();
        let pdfs = search_files(&snap, "ext:pdf", &options, crate::lab_now());
        assert_eq!(pdfs.len(), 1);
        assert_eq!(pdfs[0].entry.extension(), "pdf");
        // The target/ build copy is default-excluded even when asked.
        let hdr = search_files(&snap, "hdr_ui_spv", &options, crate::lab_now());
        assert!(
            hdr.is_empty(),
            "ignored vendor copy must not surface: {hdr:?}"
        );
    }

    #[test]
    fn scopes_drop_removable_and_auto_excluded_paths() {
        let snap = snapshot();
        let scopes = crate::scopes::IndexScope::fixed_only();
        let volumes = vec![
            crate::scopes::VolumeInfo {
                letter: 'C',
                kind: crate::scopes::DriveKind::Fixed,
                available: true,
                label: String::new(),
            },
            crate::scopes::VolumeInfo {
                letter: 'E',
                kind: crate::scopes::DriveKind::Removable,
                available: true,
                label: String::new(),
            },
        ];
        let scoped = apply_scopes(&snap, &scopes, &volumes);
        // C: entries survive; the auto-excluded `target` copy is
        // dropped by the churn-dir gate even in fixed-only scope.
        assert_eq!(scoped.len(), snap.len() - 1);
        assert!(!scoped
            .entries
            .iter()
            .any(|e| e.file_name() == "hdr_ui_spv.h"));
        let all = crate::scopes::IndexScope::all_drives();
        let scoped_all = apply_scopes(&snap, &all, &volumes);
        assert_eq!(scoped_all.len(), snap.len() - 1);
    }
}
