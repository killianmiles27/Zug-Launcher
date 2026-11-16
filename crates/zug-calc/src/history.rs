//! Rolling calculator history (CALC-01): three months, newest first.
//!
//! Raycast keeps calculator results for three months and surfaces them via
//! `Show History` (Ctrl+K). Time is injected as epoch milliseconds so the
//! crate stays deterministic under the lab's [`FakeClock`] (which only
//! advances when the lab steps it) and testable without wall time. In the
//! lab, `FakeClock::elapsed_ms()` doubles as the epoch base; retention is
//! relative, so that is exact.

use serde::{Deserialize, Serialize};

/// Three months in milliseconds (90 days), the Raycast retention window.
pub const THREE_MONTHS_MS: u64 = 90 * 24 * 60 * 60 * 1000;

/// Hard cap so the list cannot grow without bound in one session.
pub const MAX_HISTORY_ENTRIES: usize = 500;

/// One recorded calculation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// The query as typed (`52% of 900`).
    pub query: String,
    /// The displayed result (`468`).
    pub display: String,
    /// What `Enter` copied (numeric form).
    pub copy_text: String,
    /// Epoch milliseconds when recorded.
    pub timestamp_ms: u64,
}

/// Current epoch milliseconds from the wall clock (production path).
pub fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Lab clock reading usable as the injected `now_ms` (see module docs).
pub fn fake_clock_now_ms(clock: &zug_lab::FakeClock) -> u64 {
    clock.elapsed_ms()
}

/// Three-month rolling history, newest entry first.
#[derive(Clone, Debug, Default)]
pub struct CalcHistory {
    entries: Vec<HistoryEntry>,
    retention_ms: u64,
}

impl CalcHistory {
    /// Empty history with the Raycast three-month retention.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            retention_ms: THREE_MONTHS_MS,
        }
    }

    /// Empty history with an explicit retention window (tests use a shorter
    /// window to exercise pruning without waiting three months).
    pub fn with_retention(retention_ms: u64) -> Self {
        Self {
            entries: Vec::new(),
            retention_ms,
        }
    }

    /// Records a calculation. Re-recording the same query moves it to the
    /// top with the new timestamp instead of duplicating it. Entries older
    /// than the retention window (relative to `now_ms`) are pruned.
    pub fn push(&mut self, entry: HistoryEntry, now_ms: u64) {
        self.prune(now_ms);
        if let Some(position) = self
            .entries
            .iter()
            .position(|existing| existing.query == entry.query)
        {
            self.entries.remove(position);
        }
        self.entries.insert(0, entry);
        self.entries.truncate(MAX_HISTORY_ENTRIES);
    }

    /// Drops entries older than the retention window relative to `now_ms`.
    /// Entries stamped in the "future" (clock skew) are kept.
    pub fn prune(&mut self, now_ms: u64) {
        self.entries.retain(|entry| {
            entry.timestamp_ms > now_ms || now_ms - entry.timestamp_ms <= self.retention_ms
        });
    }

    /// Entries, newest first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// First `limit` entries, newest first (what `Show History` renders).
    pub fn recent(&self, limit: usize) -> Vec<HistoryEntry> {
        self.entries.iter().take(limit).cloned().collect()
    }

    /// Number of retained entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries are retained.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Removes every entry (Raycast's clear-history action).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// The retention window this history enforces.
    pub fn retention_ms(&self) -> u64 {
        self.retention_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(query: &str, display: &str, timestamp_ms: u64) -> HistoryEntry {
        HistoryEntry {
            query: query.to_owned(),
            display: display.to_owned(),
            copy_text: display.to_owned(),
            timestamp_ms,
        }
    }

    #[test]
    fn history_is_newest_first_and_capped() {
        let mut history = CalcHistory::new();
        history.push(entry("2+2", "4", 100), 100);
        history.push(entry("3+3", "6", 200), 200);
        assert_eq!(history.len(), 2);
        assert_eq!(history.entries()[0].query, "3+3");
        assert_eq!(history.recent(1)[0].display, "6");
        assert!(!history.is_empty());
        history.clear();
        assert!(history.is_empty());
    }

    #[test]
    fn rerecording_a_query_bumps_it_to_the_top() {
        let mut history = CalcHistory::new();
        history.push(entry("2+2", "4", 100), 100);
        history.push(entry("3+3", "6", 200), 200);
        history.push(entry("2+2", "4", 300), 300);
        assert_eq!(history.len(), 2);
        assert_eq!(history.entries()[0].query, "2+2");
        assert_eq!(history.entries()[0].timestamp_ms, 300);
    }

    #[test]
    fn entries_older_than_three_months_are_pruned() {
        let mut history = CalcHistory::new();
        let start = 1_700_000_000_000_u64;
        history.push(entry("old", "1", start), start);
        // Exactly at the boundary: still retained.
        history.prune(start + THREE_MONTHS_MS);
        assert_eq!(history.len(), 1);
        // One millisecond past the boundary: gone.
        history.prune(start + THREE_MONTHS_MS + 1);
        assert!(history.is_empty());
    }

    #[test]
    fn fake_clock_drives_retention_relatively() {
        let clock = zug_lab::FakeClock::new();
        let mut history = CalcHistory::with_retention(1000);
        history.push(
            entry("2+2", "4", fake_clock_now_ms(&clock)),
            fake_clock_now_ms(&clock),
        );
        clock.advance(std::time::Duration::from_millis(2000));
        history.prune(fake_clock_now_ms(&clock));
        assert!(history.is_empty());
        assert_eq!(history.retention_ms(), 1000);
    }

    #[test]
    fn entries_from_the_future_survive_pruning() {
        let mut history = CalcHistory::with_retention(1000);
        history.push(entry("2+2", "4", 5000), 5000);
        history.prune(100);
        assert_eq!(history.len(), 1);
    }
}
