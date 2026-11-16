//! SRCH-12 — Quick-select by number (`Ctrl+1..9`, numpad).
//!
//! Raycast parity (`docs/spec/features/SRCH-12.md`): number hotkeys
//! (top row and numpad) jump straight to the visible row they number.
//! This module is the storage- and UI-free model the root shell renders
//! from. It deliberately covers only the results list: `Ctrl+1..9` for
//! favorites (the compact-strip slots in [`crate::favorites`]) is an
//! orthogonal chord — the shell routes by context, this crate only
//! maps digits to visible row indices.
//!
//! * [`index_for_digit`] / [`digit_for_index`] — the pure mapping:
//!   digit `1..=9` ↔ visible row index `0..=8`. `0` and anything above
//!   `9` are not quick-select digits.
//! * [`resolve_quick_select`] — the shell entry point: digit + visible
//!   row count → the row index to select, `None` when the digit is
//!   invalid or beyond the visible list. Both chords arrive as the same
//!   digit (the key event's numpad flag changes provenance, not the
//!   mapping), so `numpad` is accepted and documented but does not
//!   affect the result.
//! * [`badge_for_index`] / [`badges_for_visible`] — the on-row digit
//!   badge plus its shortcut-hint formatting (`Ctrl+<digit>`), drawn on
//!   every visible row that has a quick-select slot.

/// Maximum quick-select rows: one per `Ctrl+1..9` (and numpad `1..9`).
pub const MAX_QUICK_SELECT: usize = 9;

/// Shortcut-hint labels indexed by digit (`1..=9` in slots `0..=8`).
const SHORTCUT_HINTS: [&str; 9] = [
    "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8", "Ctrl+9",
];

/// The digit badge drawn on one visible row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickSelectBadge {
    /// Quick-select digit `1..=9`.
    pub digit: u8,
    /// Badge glyph (`'1'..='9'`, the row's `digit` as a char).
    pub label: char,
    /// Shortcut hint for the chord (`"Ctrl+1"` … `"Ctrl+9"`).
    pub shortcut_hint: &'static str,
}

impl QuickSelectBadge {
    /// Visible row index this badge sits on (`0..=8`).
    pub fn index(self) -> usize {
        self.digit as usize - 1
    }
}

/// Visible row index for quick-select `digit` (`1 → 0`, …, `9 → 8`).
///
/// `0` and digits above `9` return `None`. The numpad and top-row
/// chords share this mapping — see [`resolve_quick_select`].
pub fn index_for_digit(digit: u8) -> Option<usize> {
    if (1..=9u8).contains(&digit) {
        Some(usize::from(digit - 1))
    } else {
        None
    }
}

/// Quick-select digit for visible row `index` (`0 → 1`, …, `8 → 9`).
///
/// Indices `>= MAX_QUICK_SELECT` (rows 10 and below) have no digit.
pub fn digit_for_index(index: usize) -> Option<u8> {
    if index < MAX_QUICK_SELECT {
        Some(index as u8 + 1)
    } else {
        None
    }
}

/// Shortcut-hint label for `digit` (`"Ctrl+1"` … `"Ctrl+9"`).
pub fn shortcut_label(digit: u8) -> Option<&'static str> {
    let index = index_for_digit(digit)?;
    Some(SHORTCUT_HINTS[index])
}

/// Resolves a quick-select key to the visible row to select.
///
/// `digit` is the `1..=9` from either the `Ctrl+digit` chord or a
/// numpad digit keypress (`numpad` records which); both chords select
/// the same row. Returns the `0..=8` row index, or `None` when the
/// digit is not `1..=9` or points beyond `visible_rows` (rows below
/// the fold are not quick-selectable — the shell clamps selection to
/// what it rendered).
pub fn resolve_quick_select(digit: u8, numpad: bool, visible_rows: usize) -> Option<usize> {
    let _ = numpad; // provenance only; the digit mapping is identical
    let index = index_for_digit(digit)?;
    if index < visible_rows {
        Some(index)
    } else {
        None
    }
}

/// The badge for visible row `index` (`0..=8`), or `None` beyond the
/// quick-select budget.
pub fn badge_for_index(index: usize) -> Option<QuickSelectBadge> {
    let digit = digit_for_index(index)?;
    Some(QuickSelectBadge {
        digit,
        label: char::from_digit(u32::from(digit), 10)?,
        shortcut_hint: shortcut_label(digit)?,
    })
}

/// Badges for the visible list: one per visible row, up to
/// [`MAX_QUICK_SELECT`] (a 12-row list still gets exactly 9 badges).
pub fn badges_for_visible(visible_rows: usize) -> Vec<QuickSelectBadge> {
    let count = visible_rows.min(MAX_QUICK_SELECT);
    (0..count).filter_map(badge_for_index).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_map_to_row_indices() {
        assert_eq!(index_for_digit(1), Some(0));
        assert_eq!(index_for_digit(2), Some(1));
        assert_eq!(index_for_digit(9), Some(8));
        assert_eq!(index_for_digit(0), None);
        assert_eq!(index_for_digit(10), None);
        assert_eq!(digit_for_index(0), Some(1));
        assert_eq!(digit_for_index(8), Some(9));
        assert_eq!(digit_for_index(9), None);
        assert_eq!(digit_for_index(usize::MAX), None);
        // Round-trip over the whole budget.
        for digit in 1..=9u8 {
            let index = index_for_digit(digit).unwrap();
            assert_eq!(digit_for_index(index), Some(digit));
        }
        assert_eq!(MAX_QUICK_SELECT, 9);
    }

    #[test]
    fn numpad_and_ctrl_resolve_the_same_row() {
        for digit in 1..=9u8 {
            assert_eq!(
                resolve_quick_select(digit, true, 9),
                resolve_quick_select(digit, false, 9),
                "digit {digit}"
            );
        }
        assert_eq!(resolve_quick_select(3, true, 9), Some(2));
        assert_eq!(resolve_quick_select(3, false, 9), Some(2));
    }

    #[test]
    fn selection_beyond_visible_rows_is_none() {
        assert_eq!(resolve_quick_select(4, false, 4), Some(3));
        assert_eq!(resolve_quick_select(5, false, 4), None);
        assert_eq!(resolve_quick_select(9, true, 4), None);
        assert_eq!(resolve_quick_select(1, false, 0), None);
        assert_eq!(resolve_quick_select(0, false, 9), None);
        assert_eq!(resolve_quick_select(1, false, usize::MAX), Some(0));
    }

    #[test]
    fn badges_carry_digit_label_and_ctrl_hint() {
        let badge = badge_for_index(0).unwrap();
        assert_eq!(badge.digit, 1);
        assert_eq!(badge.label, '1');
        assert_eq!(badge.shortcut_hint, "Ctrl+1");
        assert_eq!(badge.index(), 0);
        let last = badge_for_index(8).unwrap();
        assert_eq!(last.digit, 9);
        assert_eq!(last.label, '9');
        assert_eq!(last.shortcut_hint, "Ctrl+9");
        assert_eq!(badge_for_index(9), None);

        assert_eq!(shortcut_label(1), Some("Ctrl+1"));
        assert_eq!(shortcut_label(9), Some("Ctrl+9"));
        assert_eq!(shortcut_label(0), None);

        // Badges cover the visible rows up to the budget, then stop.
        assert!(badges_for_visible(0).is_empty());
        assert_eq!(badges_for_visible(3).len(), 3);
        let full = badges_for_visible(12);
        assert_eq!(full.len(), MAX_QUICK_SELECT);
        let digits: Vec<u8> = full.iter().map(|badge| badge.digit).collect();
        assert_eq!(digits, (1..=9u8).collect::<Vec<_>>());
    }
}
