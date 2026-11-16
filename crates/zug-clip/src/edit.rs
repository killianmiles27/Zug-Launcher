//! Pin / rename / edit / delete helpers (CLIP-08).
//!
//! The SQLite writes themselves live in
//! [`store::ClipboardStore`](crate::store::ClipboardStore) (`set_pinned`,
//! `rename`, `edit_text`, `delete_item`, `delete_within`); this module
//! owns the pure pieces: the bulk-delete window ([`BulkWindow`]) and
//! rename validation ([`normalize_name`]), so the UI, the store and
//! tests reason about the same values.

/// Bulk-delete window: how far back "delete last …" reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum BulkWindow {
    /// Last 5 minutes.
    Min5,
    /// Last 15 minutes (default).
    #[default]
    Min15,
    /// Last 30 minutes.
    Min30,
    /// Last hour.
    Hour1,
    /// Last 24 hours.
    Hours24,
}

impl BulkWindow {
    /// Parses `"5m"`, `"15m"`, `"30m"`, `"1h"` and `"24h"`
    /// (case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "5m" => Some(Self::Min5),
            "15m" => Some(Self::Min15),
            "30m" => Some(Self::Min30),
            "1h" => Some(Self::Hour1),
            "24h" => Some(Self::Hours24),
            _ => None,
        }
    }

    /// Stable string form (`"5m"`, `"1h"`, …).
    pub fn label(self) -> &'static str {
        match self {
            Self::Min5 => "5m",
            Self::Min15 => "15m",
            Self::Min30 => "30m",
            Self::Hour1 => "1h",
            Self::Hours24 => "24h",
        }
    }

    /// Window length in milliseconds.
    pub fn window_ms(self) -> i64 {
        match self {
            Self::Min5 => 5 * 60_000,
            Self::Min15 => 15 * 60_000,
            Self::Min30 => 30 * 60_000,
            Self::Hour1 => 60 * 60_000,
            Self::Hours24 => 24 * 60 * 60_000,
        }
    }

    /// `delete_within` cutoff for "now": `now_ms - window` (items at or
    /// after this instant are deleted).
    pub fn cutoff(self, now_ms: i64) -> i64 {
        now_ms - self.window_ms()
    }
}

/// Maximum characters for a rename (CLIP-08 titles are one line).
pub const MAX_NAME_LEN: usize = 80;

/// Normalize a user-entered rename: trims, collapses control
/// characters to spaces and caps at [`MAX_NAME_LEN`] chars. `None`
/// when the name is blank (the item then shows its content title).
pub fn normalize_name(input: &str) -> Option<String> {
    let cleaned: String = input
        .trim()
        .chars()
        .map(|channel| if channel.is_control() { ' ' } else { channel })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return None;
    }
    let truncated: String = cleaned.chars().take(MAX_NAME_LEN).collect();
    Some(truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_window_parses_and_labels() {
        assert_eq!(BulkWindow::parse("5m"), Some(BulkWindow::Min5));
        assert_eq!(BulkWindow::parse("15m"), Some(BulkWindow::Min15));
        assert_eq!(BulkWindow::parse("30m"), Some(BulkWindow::Min30));
        assert_eq!(BulkWindow::parse("1h"), Some(BulkWindow::Hour1));
        assert_eq!(BulkWindow::parse("24h"), Some(BulkWindow::Hours24));
        assert_eq!(BulkWindow::parse("2h"), None);
        assert_eq!(BulkWindow::parse(""), None);
        assert_eq!(BulkWindow::Min5.label(), "5m");
        assert_eq!(BulkWindow::Hour1.label(), "1h");
        assert_eq!(BulkWindow::Hours24.label(), "24h");
        assert_eq!(BulkWindow::Min5.window_ms(), 300_000);
        assert_eq!(BulkWindow::Min15.window_ms(), 900_000);
        assert_eq!(BulkWindow::Min30.window_ms(), 1_800_000);
        assert_eq!(BulkWindow::Hour1.window_ms(), 3_600_000);
        assert_eq!(BulkWindow::Hours24.window_ms(), 86_400_000);
        assert_eq!(BulkWindow::default(), BulkWindow::Min15);
        assert_eq!(BulkWindow::Min5.cutoff(1_000_000), 700_000);
    }

    #[test]
    fn normalize_name_cleans_and_caps() {
        assert_eq!(
            normalize_name("  HDR   checklist  "),
            Some("HDR checklist".to_owned())
        );
        assert_eq!(normalize_name(""), None);
        assert_eq!(normalize_name("   "), None);
        assert_eq!(
            normalize_name("tab\tname\nline"),
            Some("tab name line".to_owned())
        );
        let long = "x".repeat(MAX_NAME_LEN + 20);
        assert_eq!(
            normalize_name(&long).map(|name| name.chars().count()),
            Some(MAX_NAME_LEN)
        );
    }
}
