//! SRCH-16 — Command management: disable, reset ranking, copy deeplink.
//!
//! Raycast parity (`docs/spec/features/SRCH-16.md`): the `Ctrl+K`
//! actions `Disable Command`, `Reset Ranking` and `Copy Deeplink`
//! (plus hotkey/alias assignment, which live in [`crate::hotkeys`] /
//! [`crate::aliases`]). This module is the storage- and UI-free model
//! the root shell renders from:
//!
//! * [`CommandManager`] — a thin handle over the
//!   [`Store`](crate::store::Store)'s `command_states` table
//!   ([`set_enabled`](CommandManager::set_enabled) /
//!   [`is_enabled`](CommandManager::is_enabled) /
//!   [`disabled_ids`](CommandManager::disabled_ids)) plus the
//!   learned-ranking resets ([`reset_ranking`](CommandManager::reset_ranking)
//!   per item, [`reset_all_ranking`](CommandManager::reset_all_ranking)
//!   globally, delegating to the existing SRCH-02 store methods).
//!   Disabled commands never rank: [`rank`](crate::rank) reads the
//!   disabled set from the store on every keystroke and skips those
//!   ids before scoring.
//! * [`filter_to_enabled`] — the pure helper the shell uses to hide
//!   disabled items from any already-built list (suggestions, panels).
//! * [`deeplink_for_item`] — the `zug://` string the Copy Deeplink
//!   action puts on the clipboard: `zug://{kind}/{id}`, where `kind`
//!   matches the existing in-crate convention in
//!   [`crate::actions`] (settings already copy `zug://setting/{id}`).
//!   File paths and calculator queries are percent-encoded. The
//!   `zug-app::deeplink` dispatcher currently parses the
//!   two-segment `zug://command/<ext>/<cmd>` form; until the
//!   coordinator routes this single-segment copy form, treat it as
//!   the stable kind+id string (see Notes in
//!   `docs/spec/features/SRCH-16.md`).
//!
//! No wall-clock reads; the manager borrows the store by reference and
//! holds no state of its own.

use std::collections::HashSet;

use crate::item::{ItemKind, SearchItem};
use crate::store::{Store, StoreError};

/// Command management over a learned-signal [`Store`].
///
/// The shell constructs one per action dispatch
/// (`CommandManager::new(&store)`); the manager is stateless and all
/// mutations go straight to SQLite.
#[derive(Debug)]
pub struct CommandManager<'a> {
    store: &'a Store,
}

impl<'a> CommandManager<'a> {
    /// Wraps `store` (frecency/query-learning + history + command
    /// states all live in the one DB handle).
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    /// Disables (`enabled = false`) or re-enables (`true`) a command.
    ///
    /// Blank ids are rejected with
    /// [`StoreError::InvalidInput`]. Disabling takes effect on the
    /// next keystroke; it does not erase the command's learned ranking
    /// (use [`reset_ranking`](Self::reset_ranking) for that).
    pub fn set_enabled(&self, command_id: &str, enabled: bool) -> Result<(), StoreError> {
        self.store.set_command_enabled(command_id, enabled)
    }

    /// Whether `command_id` is enabled (unknown ids default enabled).
    pub fn is_enabled(&self, command_id: &str) -> Result<bool, StoreError> {
        self.store.command_enabled(command_id)
    }

    /// Ids of disabled commands, sorted (stable dumps).
    pub fn disabled_ids(&self) -> Result<Vec<String>, StoreError> {
        self.store.disabled_command_ids()
    }

    /// `Reset Ranking` for one item: drops its frecency and query
    /// picks; enablement and history are untouched.
    pub fn reset_ranking(&self, item_id: &str) -> Result<(), StoreError> {
        self.store.reset_item(item_id)
    }

    /// `Reset Ranking` globally: drops every frecency and query pick;
    /// enablement and history are untouched.
    pub fn reset_all_ranking(&self) -> Result<(), StoreError> {
        self.store.reset_all()
    }
}

/// Percent-encodes `text` for a `zug://` path segment (RFC 3986
/// unreserved `A-Z a-z 0-9 - _ . ~` pass through; everything else
/// becomes `%XX` over the UTF-8 bytes).
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The `zug://` deeplink string for `item` (the Copy Deeplink action's
/// clipboard payload).
///
/// * App → `zug://app/{id}`, command → `zug://command/{id}`, setting
///   → `zug://setting/{id}` (mirrors the existing
///   [`crate::actions`] copy-deep-link convention).
/// * File/folder → `zug://file/{encoded id}` (the id is the full path).
/// * Calculator → `zug://calc/{encoded title}` (the title carries the
///   rendered query).
pub fn deeplink_for_item(item: &SearchItem) -> String {
    match item.kind {
        ItemKind::App => format!("zug://app/{}", item.id),
        ItemKind::Command => format!("zug://command/{}", item.id),
        ItemKind::Setting => format!("zug://setting/{}", item.id),
        ItemKind::File | ItemKind::Folder => {
            format!("zug://file/{}", percent_encode(&item.id))
        }
        ItemKind::Calculator => {
            format!("zug://calc/{}", percent_encode(item.title.trim()))
        }
    }
}

/// The enabled subset of `items` (in order), given the disabled-id set
/// ([`CommandManager::disabled_ids`] output as a set).
///
/// The shell applies this to suggestion/panel lists; root ranking
/// instead skips disabled ids inside [`rank`](crate::rank) before
/// scoring, so both surfaces hide disabled commands identically.
pub fn filter_to_enabled<'a>(
    items: &'a [SearchItem],
    disabled_ids: &HashSet<String>,
) -> Vec<&'a SearchItem> {
    items
        .iter()
        .filter(|item| !disabled_ids.contains(&item.id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rank::{rank, rank_with, RankConfig, ScoredItem};

    fn id_set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn deeplink_strings_follow_kind_id_convention() {
        let setting = SearchItem::new("hdr-settings", "HDR Settings", ItemKind::Setting);
        assert_eq!(deeplink_for_item(&setting), "zug://setting/hdr-settings");
        let command = SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command);
        assert_eq!(deeplink_for_item(&command), "zug://command/toggle-hdr");
        let app = SearchItem::new("arc", "Arc", ItemKind::App);
        assert_eq!(deeplink_for_item(&app), "zug://app/arc");
        let file = SearchItem::new("C:\\docs\\my notes.txt", "my notes.txt", ItemKind::File)
            .path("C:\\docs\\my notes.txt");
        assert_eq!(
            deeplink_for_item(&file),
            "zug://file/C%3A%5Cdocs%5Cmy%20notes.txt"
        );
        let calc = SearchItem::new("__zug_calculator", "100 usd in eur", ItemKind::Calculator);
        assert_eq!(deeplink_for_item(&calc), "zug://calc/100%20usd%20in%20eur");
    }

    #[test]
    fn disable_hides_command_from_rank_and_reenable_restores_it() {
        let store = Store::open_in_memory().unwrap();
        let manager = CommandManager::new(&store);
        let catalog = vec![
            SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command)
                .keywords(["hdr".to_owned(), "toggle".to_owned()]),
            SearchItem::new("hdr-settings", "HDR Settings", ItemKind::Setting)
                .keywords(["hdr".to_owned()]),
        ];
        assert!(manager.is_enabled("toggle-hdr").unwrap());
        let ranked = rank_with("hdr", &catalog, RankConfig::with_store(&store, 0));
        assert!(ranked.iter().any(|row| row.item.id == "toggle-hdr"));

        manager.set_enabled("toggle-hdr", false).unwrap();
        assert!(!manager.is_enabled("toggle-hdr").unwrap());
        assert_eq!(
            manager.disabled_ids().unwrap(),
            vec!["toggle-hdr".to_owned()]
        );
        let ranked = rank_with("hdr", &catalog, RankConfig::with_store(&store, 0));
        assert!(ranked.iter().all(|row| row.item.id != "toggle-hdr"));
        assert_eq!(ranked[0].title(), "HDR Settings");

        manager.set_enabled("toggle-hdr", true).unwrap();
        assert!(manager.is_enabled("toggle-hdr").unwrap());
        assert!(manager.disabled_ids().unwrap().is_empty());
        let ranked = rank_with("hdr", &catalog, RankConfig::with_store(&store, 0));
        assert!(ranked.iter().any(|row| row.item.id == "toggle-hdr"));
        // Blank ids are rejected; unknown ids default enabled.
        assert!(manager.set_enabled("   ", false).is_err());
        assert!(manager.is_enabled("unknown").unwrap());
    }

    #[test]
    fn reset_ranking_for_item_clears_only_that_item_and_global_clears_all() {
        let store = Store::open_in_memory().unwrap();
        let manager = CommandManager::new(&store);
        store.record_pick("hdr", "toggle-hdr", 0).unwrap();
        store.record_pick("code", "arc", 0).unwrap();
        // Disabling is independent of ranking reset.
        manager.set_enabled("toggle-hdr", false).unwrap();

        manager.reset_ranking("toggle-hdr").unwrap();
        assert_eq!(store.frecency_contribution("toggle-hdr", 0).unwrap(), 0.0);
        assert!(store.frecency_contribution("arc", 0).unwrap() > 0.0);
        assert!(!manager.is_enabled("toggle-hdr").unwrap());

        manager.reset_all_ranking().unwrap();
        assert_eq!(store.frecency_contribution("arc", 0).unwrap(), 0.0);
        assert!(!manager.is_enabled("toggle-hdr").unwrap());
    }

    #[test]
    fn filter_to_enabled_drops_only_disabled() {
        let items = vec![
            SearchItem::new("arc", "Arc", ItemKind::App),
            SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command),
            SearchItem::new("hdr-settings", "HDR Settings", ItemKind::Setting),
        ];
        let kept: Vec<&str> = filter_to_enabled(&items, &id_set(&["toggle-hdr"]))
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(kept, ["arc", "hdr-settings"]);
        // Plain rank (no store) never consults command states: both
        // catalog rows still rank for "hdr".
        let ranked = rank("hdr", &items);
        let titles: Vec<&str> = ranked.iter().map(ScoredItem::title).collect();
        assert!(titles.contains(&"Toggle HDR"));
        assert!(titles.contains(&"HDR Settings"));
    }
}
