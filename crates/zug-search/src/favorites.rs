//! SRCH-04 — Favorites section: an ordered, pinned list of item ids.
//!
//! Raycast parity (`docs/spec/features/SRCH-04.md`): favorites sit at the
//! top of the list when search is empty, `Ctrl+F` toggles the selected
//! item, and `Ctrl+Shift+↑/↓` reorders it. This module is the storage- and
//! UI-free model the root shell renders from:
//!
//! * [`FavoriteManager`] — the ordered id list (dedup, trimmed, capped at
//!   [`MAX_FAVORITES`] so `Ctrl+1..9` always maps onto slots, matching
//!   `zug-app::window_mode::MAX_FAVORITES`).
//! * Ordering helpers ([`FavoriteManager::move_up`] / [`move_down`] /
//!   [`move_to`]) back the `Ctrl+Shift+↑/↓` chords; callers keep the
//!   selection index and the manager together (the view owns both).
//! * [`split_favorites`] + [`favorites_sections`] project a ranked list
//!   into a leading `Favorites` section (manager order) plus the usual
//!   kind sections for the rest, so empty-query rendering is one call.
//! * [`FavoriteManager::compact_strip`] exports the same order as
//!   [`FavoriteSlot`]s carrying their `Ctrl+digit` shortcut, for the
//!   compact-mode icon strip (`window_mode`); IDs export cleanly via
//!   [`FavoriteManager::export_ids`] so settings persistence never has
//!   to know the manager's internals.
//!
//! The manager holds plain ids (no titles, no ranking data): the catalog
//! is the source of titles, so renaming an item can never desync a
//! favorite. Persistence (config file, last write wins) is the
//! coordinator's settings layer serializing [`export_ids`]; this module
//! only guarantees the in-memory invariants. No wall-clock reads.
//!
//! Single-threaded by design (`&mut self` mutations): the shell owns one
//! manager on the UI thread and hands snapshots to the ranker; nothing
//! here needs interior locking.

use crate::item::SearchItem;
use crate::rank::ScoredItem;
use crate::sections::{group_into_sections, SearchSection};

/// Maximum favorites: one per `Ctrl+1..9` shortcut.
///
/// Matches `zug-app::window_mode::MAX_FAVORITES`; kept as a local const so
/// `zug-search` never depends on `zug-app` (the dependency arrow points
/// the other way).
pub const MAX_FAVORITES: usize = 9;

/// Section id for the leading favorites group.
pub const FAVORITES_SECTION_ID: &str = "favorites";
/// Section header for the leading favorites group.
pub const FAVORITES_SECTION_TITLE: &str = "Favorites";

/// Trims an id, treating blank ids as absent (`None`).
fn clean_id(id: &str) -> Option<String> {
    let trimmed = id.trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// One slot of the compact-mode favorites strip: a favorite id plus the
/// `Ctrl+digit` that launches it without opening the list.
///
/// Feeds `window_mode::favorites_strip` / `favorite_for_shortcut` at the
/// coordinator's layer; the digit here is the same `u8` those helpers
/// use, so strip rendering and shortcut routing cannot drift.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteSlot {
    /// Stable catalog id.
    pub id: String,
    /// `Ctrl+digit` slot, `1..=9` in strip order.
    pub shortcut_digit: u8,
}

/// The ordered favorites model: a deduped, capped list of catalog ids.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FavoriteManager {
    ids: Vec<String>,
}

impl FavoriteManager {
    /// An empty manager (no favorites; the shell shows recents alone).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds from `ids`, first occurrence wins, blanks skipped,
    /// truncated to [`MAX_FAVORITES`] (import order = favorite order).
    pub fn from_ids(ids: impl IntoIterator<Item = String>) -> Self {
        let mut manager = Self::new();
        for id in ids {
            // `add` enforces trim/dedup/cap; its return is the dedup proof.
            let _ = manager.add(&id);
        }
        manager
    }

    /// The favorite ids in display (`Ctrl+1..9`) order.
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// Number of favorites (`0..=MAX_FAVORITES`).
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// `true` when there are no favorites.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Whether `id` (trimmed) is a favorite.
    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|known| known == id.trim())
    }

    /// Adds `id` as the last favorite.
    ///
    /// Returns `false` (no-op) when `id` is blank, already a favorite, or
    /// the manager is at [`MAX_FAVORITES`]: the list never grows past the
    /// `Ctrl+1..9` slots, so a full strip rejects new pins instead of
    /// evicting one silently.
    pub fn add(&mut self, id: &str) -> bool {
        let Some(id) = clean_id(id) else {
            return false;
        };
        if self.ids.contains(&id) || self.ids.len() >= MAX_FAVORITES {
            return false;
        }
        self.ids.push(id);
        true
    }

    /// Removes `id` (trimmed). Returns `false` when it was not a favorite.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(id) = clean_id(id) else {
            return false;
        };
        let Some(at) = self.ids.iter().position(|known| *known == id) else {
            return false;
        };
        self.ids.remove(at);
        true
    }

    /// Toggles `id`: removes it when present, adds it when absent.
    ///
    /// Returns `true` when `id` is a favorite after the call, `false`
    /// when it was removed — or when the id is blank / the list is full
    /// and the pin was refused (check [`contains`](Self::contains) to
    /// distinguish). The `Ctrl+F` chord maps here.
    pub fn toggle(&mut self, id: &str) -> bool {
        if self.contains(id) {
            self.remove(id);
            return false;
        }
        self.add(id)
    }

    /// Removes every favorite.
    pub fn clear(&mut self) {
        self.ids.clear();
    }

    /// Moves `id` by `delta` slots (`-1` up, `+1` down, the
    /// `Ctrl+Shift+↑/↓` chords), clamped to both ends.
    ///
    /// Returns `true` when the position actually changed. Unknown ids
    /// and `delta == 0` are no-ops returning `false`.
    pub fn move_by(&mut self, id: &str, delta: i32) -> bool {
        let trimmed = id.trim();
        let Some(from) = self.ids.iter().position(|known| known == trimmed) else {
            return false;
        };
        if delta == 0 {
            return false;
        }
        let target = (from as i64 + i64::from(delta)).clamp(0, self.ids.len() as i64 - 1);
        self.move_to_at(from, target as usize)
    }

    /// Moves `id` one slot toward the top (`Ctrl+Shift+↑`).
    pub fn move_up(&mut self, id: &str) -> bool {
        self.move_by(id, -1)
    }

    /// Moves `id` one slot toward the bottom (`Ctrl+Shift+↓`).
    pub fn move_down(&mut self, id: &str) -> bool {
        self.move_by(id, 1)
    }

    /// Moves `id` to slot `index` (clamped to the last slot).
    ///
    /// Returns `true` when the position actually changed.
    pub fn move_to(&mut self, id: &str, index: usize) -> bool {
        let trimmed = id.trim();
        let Some(from) = self.ids.iter().position(|known| known == trimmed) else {
            return false;
        };
        if self.ids.is_empty() {
            return false;
        }
        self.move_to_at(from, index.min(self.ids.len() - 1))
    }

    /// Moves the entry at `from` to `to` (both valid indices).
    fn move_to_at(&mut self, from: usize, to: usize) -> bool {
        if from == to {
            return false;
        }
        let id = self.ids.remove(from);
        self.ids.insert(to, id);
        true
    }

    /// The favorite launched by `Ctrl+digit`, or `None` for `0`, digits
    /// above 9, and digits beyond the strip's length. Same routing as
    /// `window_mode::favorite_for_shortcut`, returning the id (not a
    /// title struct) because this crate has no icon/strip types.
    pub fn favorite_for_shortcut(&self, digit: u8) -> Option<&str> {
        if !(1..=9u8).contains(&digit) {
            return None;
        }
        self.ids.get(usize::from(digit - 1)).map(String::as_str)
    }

    /// The `Ctrl+digit` for favorite `id`, or `None` when absent.
    pub fn shortcut_for(&self, id: &str) -> Option<u8> {
        let position = self.ids.iter().position(|known| known == id.trim())?;
        u8::try_from(position).ok().map(|digit| digit + 1)
    }

    /// The strip model for compact mode: favorites in order, each with
    /// its `Ctrl+digit`. At most [`MAX_FAVORITES`] entries by
    /// construction; the digits are `1..=len` in order.
    pub fn compact_strip(&self) -> Vec<FavoriteSlot> {
        self.ids
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                u8::try_from(index).ok().map(|digit| FavoriteSlot {
                    id: id.clone(),
                    shortcut_digit: digit + 1,
                })
            })
            .collect()
    }

    /// A clean copy of the ordered ids for persistence (config files).
    /// The coordinator serializes this; this crate never touches disk.
    pub fn export_ids(&self) -> Vec<String> {
        self.ids.clone()
    }

    /// Catalog items in favorite order, skipping ids the catalog no
    /// longer knows (stale pins age out of the view without crashing)
    /// and surfacing a duplicated id only once (first hit wins).
    pub fn ordered_items<'a>(&self, items: &'a [SearchItem]) -> Vec<&'a SearchItem> {
        let mut out = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for id in &self.ids {
            let Some(item) = items.iter().find(|item| &item.id == id) else {
                continue;
            };
            if seen.contains(&item.id.as_str()) {
                continue;
            }
            seen.push(item.id.as_str());
            out.push(item);
        }
        out
    }
}

/// Splits `scored` (best-first) into favorites and the rest.
///
/// Favorites come back in manager order (not rank order — the user pinned
/// them in that order); the rest keep their rank order. Scored rows whose
/// id is not a favorite ride in the second half untouched. Stale favorite
/// ids with no scored row simply vanish from the first half.
pub fn split_favorites(
    scored: Vec<ScoredItem>,
    favorite_ids: &[String],
) -> (Vec<ScoredItem>, Vec<ScoredItem>) {
    let mut favorites: Vec<ScoredItem> = Vec::new();
    let mut rest = scored;
    for id in favorite_ids {
        if let Some(at) = rest.iter().position(|row| &row.item.id == id) {
            favorites.push(rest.remove(at));
        }
    }
    // `rest` kept rank order throughout: removals never reorder survivors.
    (favorites, rest)
}

/// Groups `scored` with a leading `Favorites` section (manager order via
/// [`split_favorites`]) followed by the usual kind sections for the rest.
///
/// Empty manager (or no favorites present) yields exactly
/// [`group_into_sections`]' output, so callers can always call this and
/// only see a `Favorites` header when there is something to pin.
pub fn favorites_sections(scored: Vec<ScoredItem>, favorite_ids: &[String]) -> Vec<SearchSection> {
    let (favorites, rest) = split_favorites(scored, favorite_ids);
    let mut sections = if favorites.is_empty() {
        Vec::new()
    } else {
        vec![SearchSection {
            id: FAVORITES_SECTION_ID.to_owned(),
            title: FAVORITES_SECTION_TITLE.to_owned(),
            rows: favorites,
        }]
    };
    sections.extend(group_into_sections(rest));
    sections
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::ItemKind;

    fn manager(ids: &[&str]) -> FavoriteManager {
        FavoriteManager::from_ids(ids.iter().map(|id| (*id).to_owned()))
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut manager = FavoriteManager::new();
        assert!(manager.toggle("arc"));
        assert!(manager.contains("arc"));
        assert_eq!(manager.ids(), ["arc"]);
        assert!(!manager.toggle("arc"));
        assert!(!manager.contains("arc"));
        assert!(manager.is_empty());
        // Blank ids never pin.
        assert!(!manager.toggle("   "));
        assert!(manager.is_empty());
    }

    #[test]
    fn add_dedups_first_wins_and_trims() {
        let mut manager = FavoriteManager::new();
        assert!(manager.add("arc"));
        assert!(manager.add(" code "));
        assert!(!manager.add("arc"), "duplicate refused");
        assert!(!manager.add(" code "), "duplicate refused");
        assert_eq!(manager.ids(), ["arc", "code"]);
        assert!(manager.contains(" arc "));
    }

    #[test]
    fn full_list_refuses_new_pins_and_clear_frees_slots() {
        let mut manager = FavoriteManager::from_ids((0..MAX_FAVORITES).map(|i| format!("fav-{i}")));
        assert_eq!(manager.len(), MAX_FAVORITES);
        assert!(!manager.add("fav-10"), "11th pin refused, no eviction");
        assert!(!manager.toggle("fav-10"));
        assert_eq!(manager.len(), MAX_FAVORITES);
        assert!(manager.remove("fav-0"));
        assert!(manager.add("fav-10"), "a freed slot accepts a pin");
        manager.clear();
        assert!(manager.is_empty());
        assert!(manager.add("arc"));
    }

    #[test]
    fn from_ids_import_order_is_display_order_and_deduped() {
        let manager = manager(&["b", "a", "b", " ", "c"]);
        assert_eq!(manager.ids(), ["b", "a", "c"]);
        let over: Vec<String> = (0..12).map(|i| format!("f{i}")).collect();
        assert_eq!(FavoriteManager::from_ids(over).len(), MAX_FAVORITES);
    }

    #[test]
    fn move_up_and_down_clamp_at_both_ends() {
        let mut manager = manager(&["a", "b", "c"]);
        assert!(manager.move_up("b"));
        assert_eq!(manager.ids(), ["b", "a", "c"]);
        assert!(!manager.move_up("b"), "already at the top");
        assert_eq!(manager.ids(), ["b", "a", "c"]);
        assert!(manager.move_down("b"));
        assert!(manager.move_down("b"));
        assert_eq!(manager.ids(), ["a", "c", "b"]);
        assert!(!manager.move_down("b"), "already at the bottom");
        assert!(!manager.move_up("missing"), "unknown id is a no-op");
        assert!(!manager.move_by("a", 0), "zero delta is a no-op");
        assert!(manager.move_by("a", 5), "large delta clamps to the end");
        assert_eq!(manager.ids(), ["c", "b", "a"]);
    }

    #[test]
    fn move_to_reorders_within_bounds() {
        let mut manager = manager(&["a", "b", "c", "d"]);
        assert!(manager.move_to("a", 2));
        assert_eq!(manager.ids(), ["b", "c", "a", "d"]);
        assert!(!manager.move_to("a", 2), "already there");
        assert!(manager.move_to("b", 99), "clamps to the last slot");
        assert_eq!(manager.ids(), ["c", "a", "d", "b"]);
        assert!(manager.move_to("b", 0));
        assert_eq!(manager.ids(), ["b", "c", "a", "d"]);
        assert!(!manager.move_to("missing", 0));
    }

    #[test]
    fn ctrl_digits_resolve_and_round_trip() {
        let manager = manager(&["arc", "vscode", "toggle-hdr"]);
        assert_eq!(manager.favorite_for_shortcut(1), Some("arc"));
        assert_eq!(manager.favorite_for_shortcut(2), Some("vscode"));
        assert_eq!(manager.favorite_for_shortcut(3), Some("toggle-hdr"));
        assert_eq!(manager.favorite_for_shortcut(0), None);
        assert_eq!(manager.favorite_for_shortcut(4), None, "beyond the strip");
        assert_eq!(manager.favorite_for_shortcut(10), None);
        assert_eq!(manager.shortcut_for("arc"), Some(1));
        assert_eq!(manager.shortcut_for("toggle-hdr"), Some(3));
        assert_eq!(manager.shortcut_for("missing"), None);
    }

    #[test]
    fn compact_strip_carries_digits_in_order() {
        let manager = manager(&["arc", "code"]);
        let strip = manager.compact_strip();
        assert_eq!(strip.len(), 2);
        assert_eq!(strip[0].id, "arc");
        assert_eq!(strip[0].shortcut_digit, 1);
        assert_eq!(strip[1].id, "code");
        assert_eq!(strip[1].shortcut_digit, 2);
        assert!(FavoriteManager::new().compact_strip().is_empty());
        assert_eq!(
            manager.export_ids(),
            vec!["arc".to_owned(), "code".to_owned()]
        );
    }

    #[test]
    fn ordered_items_follows_manager_order_and_skips_stale_ids() {
        let items = vec![
            SearchItem::new("arc", "Arc", ItemKind::App),
            SearchItem::new("code", "Visual Studio Code", ItemKind::App),
            SearchItem::new("hdr", "Toggle HDR", ItemKind::Command),
        ];
        let manager = manager(&["hdr", "gone", "arc", "hdr"]);
        let ordered = manager.ordered_items(&items);
        let titles: Vec<&str> = ordered.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Toggle HDR", "Arc"]);
    }

    fn scored(id: &str, title: &str, kind: ItemKind) -> ScoredItem {
        use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};
        ScoredItem {
            item: SearchItem::new(id, title, kind),
            breakdown: ScoreBreakdown {
                total: 1.0,
                tier: 2,
                match_score: 0.9,
                field: FieldKind::Title,
                field_weight: 0.9,
                position_bonus: 0.25,
                typo_penalty: 0.0,
                gap_penalty: 0.0,
                length_penalty: 0.0,
                frecency: 0.0,
                query_learning: 0.0,
                type_prior: kind.type_prior(),
                popularity_prior: 0.0,
                vendor_penalty: 0.0,
                sensitivity_min: Sensitivity::Medium.min_score(),
            },
        }
    }

    #[test]
    fn split_favorites_puts_pins_first_in_manager_order() {
        let flat = vec![
            scored("vscode", "Visual Studio Code", ItemKind::App),
            scored("hdr", "Toggle HDR", ItemKind::Command),
            scored("arc", "Arc", ItemKind::App),
        ];
        let (favorites, rest) = split_favorites(flat, &["arc".to_owned(), "vscode".to_owned()]);
        let fav_titles: Vec<&str> = favorites.iter().map(ScoredItem::title).collect();
        let rest_titles: Vec<&str> = rest.iter().map(ScoredItem::title).collect();
        // Manager order (arc before vscode), not rank order.
        assert_eq!(fav_titles, ["Arc", "Visual Studio Code"]);
        assert_eq!(rest_titles, ["Toggle HDR"]);
    }

    #[test]
    fn favorites_sections_prepend_one_favorites_header() {
        let flat = vec![
            scored("vscode", "Visual Studio Code", ItemKind::App),
            scored("hdr", "Toggle HDR", ItemKind::Command),
            scored("arc", "Arc", ItemKind::App),
        ];
        let sections = favorites_sections(flat, &["hdr".to_owned()]);
        assert_eq!(sections[0].id, FAVORITES_SECTION_ID);
        assert_eq!(sections[0].title, FAVORITES_SECTION_TITLE);
        assert_eq!(sections[0].rows.len(), 1);
        assert_eq!(sections[0].rows[0].title(), "Toggle HDR");
        // Rest keeps the usual kind grouping (one section header per kind here).
        assert!(sections.len() > 1);
        assert_eq!(sections[1].id, "applications");

        // Empty favorites: byte-identical to plain grouping.
        let flat = vec![scored("arc", "Arc", ItemKind::App)];
        let sections = favorites_sections(flat, &[]);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].id, "applications");
    }
}
