//! SRCH-11 — Search history: the root-query ring behind Up/Down.
//!
//! Raycast parity (`docs/spec/features/SRCH-11.md`): typing `Up` at the
//! top of the result list (selection index `0`) or `Down` at the bottom
//! steps through previous root queries instead of moving the selection.
//! This module is the storage- and UI-free model the root shell renders
//! from:
//!
//! * [`SearchHistory`] — the ring itself: the last
//!   [`MAX_HISTORY_ENTRIES`] ([`Store`](crate::store::Store)'s
//!   `search_history` table) queries, most-recent first, deduped on the
//!   normalized form. The shell feeds it from
//!   [`Store::recent_queries`](crate::store::Store::recent_queries) and
//!   feeds fresh queries back through
//!   [`Store::record_query`](crate::store::Store::record_query); this
//!   navigator only walks the ring.
//! * Edge contract — the shell owns the selection index and only calls
//!   [`on_up`](Self::on_up) when the key is `Up` **and** the selection
//!   is already at row `0`, and [`on_down`](Self::on_down) when the key
//!   is `Down` **and** the selection is already on the last row. Mid-list
//!   `Up`/`Down` never reach this type, so normal list navigation is
//!   untouched by construction: the methods here take no index argument.
//! * Traversal — `Up` moves toward older queries (newest first),
//!   `Down` moves back toward newer ones. Stepping `Down` past the
//!   newest entry exits navigation and hands the caller's saved query
//!   back, so the typed text reappears exactly as left. Typing a fresh
//!   query (or any explicit [`reset`](Self::reset)) also exits
//!   navigation without returning text.
//!
//! No wall-clock reads: timestamps live in the [`Store`](crate::store::Store).

use crate::matching::normalize;
use crate::store::MAX_HISTORY_ENTRIES;

/// The search-history ring plus the Up/Down navigation state.
///
/// `entries` is most-recent first; `position` is `None` until the shell
/// steps at a list edge, then the index into `entries` whose query is
/// currently shown in the query box.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchHistory {
    entries: Vec<String>,
    position: Option<usize>,
}

/// Trims `text`, rejecting blank values (`None`).
fn clean(text: &str) -> Option<String> {
    let trimmed = text.trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

impl SearchHistory {
    /// An empty ring (no history; edge keys are no-ops).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds from `entries` (most-recent first), trimming blanks,
    /// deduping on the [`normalize`]d form (first/newest occurrence
    /// wins and keeps its original text), and capping at
    /// [`MAX_HISTORY_ENTRIES`]. Typical use: load from
    /// [`Store::recent_queries`](crate::store::Store::recent_queries).
    pub fn from_entries(entries: Vec<String>) -> Self {
        let mut seen: Vec<String> = Vec::new();
        let mut ring: Vec<String> = Vec::new();
        for entry in entries {
            let Some(entry) = clean(&entry) else {
                continue;
            };
            let key = normalize(&entry);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            ring.push(entry);
            if ring.len() >= MAX_HISTORY_ENTRIES {
                break;
            }
        }
        Self {
            entries: ring,
            position: None,
        }
    }

    /// The ring, most-recent first.
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Number of queries in the ring (`0..=MAX_HISTORY_ENTRIES`).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` when there are no queries to step through.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Records a freshly submitted query in memory: trimmed, deduped on
    /// the normalized form (a repeat moves to the front with its new
    /// text), capped at [`MAX_HISTORY_ENTRIES`]. Resets navigation,
    /// since the user has moved on. Returns `false` (no-op) for blank
    /// queries. The shell persists the same text via
    /// [`Store::record_query`](crate::store::Store::record_query).
    pub fn push(&mut self, query: &str) -> bool {
        let Some(query) = clean(query) else {
            return false;
        };
        let key = normalize(&query);
        self.entries.retain(|known| normalize(known) != key);
        self.entries.insert(0, query);
        self.entries.truncate(MAX_HISTORY_ENTRIES);
        self.position = None;
        true
    }

    /// `true` while edge-key stepping is showing a ring entry.
    pub fn is_navigating(&self) -> bool {
        self.position.is_some()
    }

    /// Index into [`entries`](Self::entries) currently shown, or `None`
    /// when not navigating (`0` is the newest query).
    pub fn position(&self) -> Option<usize> {
        self.position
    }

    /// Steps toward older queries (`Up` at selection index `0`).
    ///
    /// First call shows the newest query; further calls walk older
    /// until the oldest, where they clamp (no wrap, no error). Returns
    /// `None` when the ring is empty. `saved_query` is not needed here
    /// (the shell keeps the typed text to offer back on the way down).
    pub fn on_up(&mut self) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let next = self
            .position
            .map_or(0, |at| (at + 1).min(self.entries.len() - 1));
        self.position = Some(next);
        Some(self.entries[next].clone())
    }

    /// Steps toward newer queries (`Down` at the last row).
    ///
    /// While navigating, returns the next-newer entry; stepping `Down`
    /// past the newest entry exits navigation and returns
    /// `saved_query` (the caller's pre-navigation text) so the shell
    /// restores exactly what was typed. `Down` while not navigating
    /// enters at the newest entry, symmetric with
    /// [`on_up`](Self::on_up), so either list edge steps into history.
    /// Returns `None` when the ring is empty.
    pub fn on_down(&mut self, saved_query: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        match self.position {
            None => {
                self.position = Some(0);
                Some(self.entries[0].clone())
            }
            Some(0) => {
                self.position = None;
                Some(saved_query.to_owned())
            }
            Some(at) => {
                let next = at - 1;
                self.position = Some(next);
                Some(self.entries[next].clone())
            }
        }
    }

    /// Exits navigation without returning text (the user typed, picked
    /// a result, or otherwise moved on). The ring itself is untouched.
    pub fn reset(&mut self) {
        self.position = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(queries: &[&str]) -> SearchHistory {
        SearchHistory::from_entries(queries.iter().map(|q| (*q).to_owned()).collect())
    }

    #[test]
    fn empty_ring_responds_to_neither_edge() {
        let mut history = SearchHistory::new();
        assert!(history.is_empty());
        assert_eq!(history.on_up(), None);
        assert_eq!(history.on_down("hdr"), None);
        assert!(!history.is_navigating());
    }

    #[test]
    fn up_at_top_walks_newest_to_oldest_and_clamps() {
        let mut history = history(&["newest", "middle", "oldest"]);
        assert_eq!(history.on_up().as_deref(), Some("newest"));
        assert!(history.is_navigating());
        assert_eq!(history.position(), Some(0));
        assert_eq!(history.on_up().as_deref(), Some("middle"));
        assert_eq!(history.on_up().as_deref(), Some("oldest"));
        // No wrap past the oldest; it clamps and keeps showing it.
        assert_eq!(history.on_up().as_deref(), Some("oldest"));
        assert_eq!(history.position(), Some(2));
    }

    #[test]
    fn down_at_bottom_walks_back_and_restores_saved_query() {
        let mut history = history(&["newest", "middle", "oldest"]);
        assert_eq!(history.on_up().as_deref(), Some("newest"));
        assert_eq!(history.on_up().as_deref(), Some("middle"));
        assert_eq!(history.on_up().as_deref(), Some("oldest"));
        assert_eq!(history.on_down("typed hdr").as_deref(), Some("middle"));
        assert_eq!(history.on_down("typed hdr").as_deref(), Some("newest"));
        // Past the newest: navigation exits and the typed text returns.
        assert_eq!(history.on_down("typed hdr").as_deref(), Some("typed hdr"));
        assert!(!history.is_navigating());
        assert_eq!(history.position(), None);
        // Down again re-enters at the newest entry (either edge steps in).
        assert_eq!(history.on_down("typed hdr").as_deref(), Some("newest"));
        assert!(history.is_navigating());
    }

    #[test]
    fn push_dedups_on_normalized_form_and_caps_at_fifty() {
        let mut history = SearchHistory::new();
        assert!(history.push("  hdr "));
        assert!(history.push("HDR"), "same normalized query");
        assert_eq!(history.entries(), ["HDR"]);
        assert!(history.push("code"));
        assert_eq!(history.entries(), ["code", "HDR"]);
        assert!(!history.push("   "), "blank queries never record");
        // Push exits navigation (the user typed something new).
        let _ = history.on_up();
        assert!(history.is_navigating());
        assert!(history.push("fresh"));
        assert!(!history.is_navigating());

        let mut ring = SearchHistory::new();
        for n in 0..(MAX_HISTORY_ENTRIES + 10) {
            assert!(ring.push(&format!("q{n}")));
        }
        assert_eq!(ring.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(ring.entries()[0], "q59", "newest survives");
        assert_eq!(ring.entries()[MAX_HISTORY_ENTRIES - 1], "q10");
    }

    #[test]
    fn from_entries_trims_dedups_and_keeps_newest_text() {
        let decoded = SearchHistory::from_entries(vec![
            "HDR".to_owned(),
            "hdr".to_owned(),
            "  ".to_owned(),
            "code".to_owned(),
        ]);
        assert_eq!(decoded.entries(), ["HDR", "code"]);
        assert!(!decoded.is_navigating());
        // Reset drops navigation without touching the ring.
        let mut ring = history(&["a", "b"]);
        let _ = ring.on_up();
        ring.reset();
        assert!(!ring.is_navigating());
        assert_eq!(ring.entries(), ["a", "b"]);
    }
}
