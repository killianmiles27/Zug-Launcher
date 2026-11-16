//! SRCH-06 — Aliases: user-assigned nicknames that answer to an item.
//!
//! Raycast parity (`docs/spec/features/SRCH-06.md`): an exact alias wins
//! (Tier 0 in `crate::rank`), the alias shows as a tag on the row, and
//! typing `alias␣` focuses the first argument. This module is the model
//! behind those three behaviours:
//!
//! * [`AliasManager`] — multiple aliases per item, one owner per alias.
//!   Lookup is on the normalized form (`crate::matching::normalize`), so
//!   `VSC`, `vsc` and `vsč`… all resolve the same way the ranker folds
//!   them. Assigning an alias that another item owns *reassigns* it (last
//!   assignment wins — see Notes in `docs/spec/features/SRCH-06.md`).
//! * Ranker glue: [`apply_alias_manager`] stamps manager aliases onto
//!   [`SearchItem::aliases`] (deduped, normalized) before ranking, so
//!   Tier 0 in `rank.rs` — which only reads `item.aliases` — picks
//!   manager aliases up with no ranker change. Same for
//!   [`matched_alias`] / [`alias_tag`], the row-tag helpers.
//! * Argument focus: [`alias_invocation`] parses `"<alias> <arg…>"` (or a
//!   trailing-space `"<alias> "` still being typed) into an
//!   [`AliasInvocation`] carrying the item id and the argument text, so
//!   the shell can focus argument 1 without re-parsing the query.
//!
//! In-memory only, like [`crate::favorites`]: persistence is the
//! coordinator serializing [`AliasManager::all`] (sorted pairs, last
//! write wins on import) and rebuilding with
//! [`AliasManager::from_pairs`]. No wall-clock reads. Mutations take
//! `&mut self` (the shell owns one manager on the UI thread), so there
//! is no interior locking to get wrong.

use std::collections::HashMap;

use crate::item::SearchItem;
use crate::matching::normalize;

/// Trims `text`, rejecting blank values (`None`).
fn clean(text: &str) -> Option<String> {
    let trimmed = text.trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// User-assigned aliases: many aliases per item, one owner per alias.
///
/// Display forms are stored as entered (trimmed); every lookup folds
/// through [`normalize`], matching the ranker's exact-alias tier, which
/// also normalizes the whole query before comparing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AliasManager {
    by_item: HashMap<String, Vec<String>>,
    /// Normalized alias → owning item id. Enforces the one-owner rule.
    by_alias: HashMap<String, String>,
}

impl AliasManager {
    /// An empty manager (no user aliases; catalog aliases still rank).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds from `(item_id, alias)` pairs in order.
    ///
    /// Later pairs win over earlier ones for the same normalized alias,
    /// exactly like repeated [`add_alias`](Self::add_alias) calls.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut manager = Self::new();
        for (item_id, alias) in pairs {
            manager.add_alias(&item_id, &alias);
        }
        manager
    }

    /// Assigns `alias` to `item_id`.
    ///
    /// Returns `false` (no-op) when either is blank, or when this item
    /// already owns that alias. When another item owns the normalized
    /// alias it is *reassigned* to `item_id` (the most recent assignment
    /// is the intent; the previous owner loses it) and the call returns
    /// `true`.
    pub fn add_alias(&mut self, item_id: &str, alias: &str) -> bool {
        let (Some(item_id), Some(alias)) = (clean(item_id), clean(alias)) else {
            return false;
        };
        let key = normalize(&alias);
        let owned = self.by_item.entry(item_id.clone()).or_default();
        if owned.iter().any(|known| normalize(known) == key) {
            return false;
        }
        owned.push(alias.clone());
        if let Some(previous) = self.by_alias.insert(key, item_id.clone()) {
            if previous != item_id {
                if let Some(previous_aliases) = self.by_item.get_mut(&previous) {
                    previous_aliases.retain(|known| normalize(known) != normalize(&alias));
                }
            }
        }
        true
    }

    /// Removes `alias` from `item_id` (normalized comparison).
    ///
    /// Returns `false` when the item does not own that alias.
    pub fn remove_alias(&mut self, item_id: &str, alias: &str) -> bool {
        let (Some(item_id), Some(alias)) = (clean(item_id), clean(alias)) else {
            return false;
        };
        let key = normalize(&alias);
        let Some(owned) = self.by_item.get_mut(&item_id) else {
            return false;
        };
        let before = owned.len();
        owned.retain(|known| normalize(known) != key);
        if owned.len() == before {
            return false;
        }
        self.by_alias.remove(&key);
        true
    }

    /// Display aliases for `item_id` in assignment order.
    ///
    /// Empty slice when the item has no (remaining) aliases.
    pub fn aliases_for(&self, item_id: &str) -> &[String] {
        self.by_item
            .get(item_id.trim())
            .map_or(&[][..], Vec::as_slice)
    }

    /// The item id owning `alias`, via normalized exact lookup.
    ///
    /// This is the user-alias half of Tier 0: once
    /// [`apply_alias_manager`] stamps these onto items, an exact query
    /// match ranks the owned item first.
    pub fn item_for_alias(&self, alias: &str) -> Option<&str> {
        self.by_alias
            .get(&normalize(alias.trim()))
            .map(String::as_str)
    }

    /// Whether `item_id` owns `alias` (normalized).
    pub fn has_alias(&self, item_id: &str, alias: &str) -> bool {
        self.item_for_alias(alias) == Some(item_id.trim())
    }

    /// Total assigned aliases across all items.
    pub fn alias_count(&self) -> usize {
        self.by_alias.len()
    }

    /// Number of items owning at least one alias.
    pub fn item_count(&self) -> usize {
        self.by_item
            .values()
            .filter(|aliases| !aliases.is_empty())
            .count()
    }

    /// `true` when no item owns any alias.
    pub fn is_empty(&self) -> bool {
        self.by_alias.is_empty()
    }

    /// Every `(item_id, alias)` assignment, sorted by item then alias,
    /// for persistence (config files). Rebuild with
    /// [`from_pairs`](Self::from_pairs); sorted output keeps diffs stable.
    pub fn all(&self) -> Vec<(String, String)> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        for (item_id, aliases) in &self.by_item {
            for alias in aliases {
                pairs.push((item_id.clone(), alias.clone()));
            }
        }
        pairs.sort();
        pairs
    }
}

/// Returns `item` with manager aliases appended to [`SearchItem::aliases`].
///
/// Aliases the item already carries (normalized comparison, so an exe
/// stem that is also a manager alias) are skipped — the ranker would
/// otherwise score the same field twice. The item's own aliases rank
/// first (catalog order is stable), manager aliases follow.
pub fn with_manager_aliases(item: &SearchItem, manager: &AliasManager) -> SearchItem {
    let mut with_aliases = item.clone();
    for alias in manager.aliases_for(&item.id) {
        if with_aliases
            .aliases
            .iter()
            .any(|known| normalize(known) == normalize(alias))
        {
            continue;
        }
        with_aliases.aliases.push(alias.clone());
    }
    with_aliases
}

/// Returns every item with manager aliases stamped on (order preserved).
///
/// Apply once per ranking snapshot, then rank with `crate::rank` as
/// normal. Empty manager ⇒ output equals input.
pub fn apply_alias_manager(items: &[SearchItem], manager: &AliasManager) -> Vec<SearchItem> {
    if manager.is_empty() {
        return items.to_vec();
    }
    items
        .iter()
        .map(|item| with_manager_aliases(item, manager))
        .collect()
}

/// The alias that matched `query` exactly (normalized, whole query),
/// for the row's alias tag.
///
/// Returns the *display* alias as stored on the item, so tags render
/// what the user typed (`VSC`), not the folded form. `None` when the
/// query is not a whole-query alias hit (prefix/typo hits show no tag —
/// the tag promises an exact alias, like Raycast).
pub fn matched_alias<'a>(item: &'a SearchItem, query: &str) -> Option<&'a str> {
    let whole = normalize(query.trim());
    if whole.is_empty() {
        return None;
    }
    item.aliases
        .iter()
        .find(|alias| normalize(alias) == whole)
        .map(String::as_str)
}

/// The canonical alias tag for a row: its first alias, if any.
///
/// Prefer [`matched_alias`] when rendering a specific query (it names
/// the alias that won); this is the query-independent fallback
/// (`"alias shown as tag"` — first alias wins, assignment order).
pub fn alias_tag(item: &SearchItem) -> Option<&str> {
    item.aliases.first().map(String::as_str)
}

/// The result of parsing `"<alias> <arg…>"` in the search query.
///
/// The shell focuses argument 1 when this returns `Some`: `alias` is the
/// display form that matched, `argument` is the text already typed after
/// the alias (empty while only the trailing space is typed), and
/// `focuses_argument` is `true` (the signal is the whole point of the
/// struct — carried as a field instead of a bare `bool` so call sites
/// read as intent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AliasInvocation {
    /// Owning item id (launch/argument target).
    pub item_id: String,
    /// Display alias that matched.
    pub alias: String,
    /// Text after `"<alias> "` (may be empty).
    pub argument: String,
    /// Always `true` for a parsed invocation: focus argument 1.
    pub focuses_argument: bool,
}

/// Parses `alias_invocation` over the raw search query.
///
/// Match rules (all on normalized forms, multi-word aliases allowed):
///
/// * `"<alias> "` (trailing space, nothing after) → argument `""`.
/// * `"<alias> <text>"` → argument `text` (verbatim, untrimmed tail).
/// * `"<alias>"` alone (no space) → `None`: that is a plain Tier 0
///   exact-alias search, not an argument focus.
/// * No exact-alias prefix → `None`.
/// * Longest matching alias wins when one alias prefixes another.
///
/// Empty manager or blank query ⇒ `None`.
pub fn alias_invocation(query: &str, manager: &AliasManager) -> Option<AliasInvocation> {
    if query.trim().is_empty() {
        return None;
    }
    let normalized = normalize(query);
    let mut best: Option<(&String, String)> = None;
    for (alias_key, _item_id) in &manager.by_alias {
        // Trailing-space form (`"vsc "` typed) only counts when the raw
        // query really ends in whitespace; `"vsc"` alone is plain search.
        let is_match = if normalized == *alias_key {
            query.ends_with(char::is_whitespace)
        } else {
            normalized.starts_with(alias_key.as_str())
                && normalized[alias_key.len()..].starts_with(' ')
        };
        if !is_match {
            continue;
        }
        let is_longer = best
            .as_ref()
            .is_none_or(|(known, _)| alias_key.len() > known.len());
        if !is_longer {
            continue;
        }
        let display = manager
            .aliases_for(_item_id)
            .iter()
            .find(|alias| normalize(alias) == *alias_key)
            .cloned()
            .unwrap_or_else(|| alias_key.clone());
        let argument = if normalized == *alias_key {
            String::new()
        } else {
            // Verbatim tail after the alias and one space, from the raw
            // query so the typed case is preserved.
            query.get(display.len() + 1..).unwrap_or("").to_owned()
        };
        best = Some((alias_key, argument));
    }
    let (alias_key, argument) = best?;
    let item_id = manager.item_for_alias(alias_key)?.to_owned();
    let display = manager
        .aliases_for(&item_id)
        .iter()
        .find(|alias| normalize(alias) == *alias_key)
        .cloned()
        .unwrap_or_else(|| alias_key.clone());
    Some(AliasInvocation {
        item_id,
        alias: display,
        argument,
        focuses_argument: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::ItemKind;
    use crate::rank::rank;

    #[test]
    fn multiple_aliases_per_item_and_normalized_lookup() {
        let mut manager = AliasManager::new();
        assert!(manager.add_alias("vscode", "vsc"));
        assert!(manager.add_alias("vscode", "code edit"));
        assert!(manager.add_alias("arc", "arcb"));
        assert_eq!(manager.aliases_for("vscode"), ["vsc", "code edit"]);
        assert_eq!(manager.item_for_alias("VSC"), Some("vscode"));
        assert_eq!(manager.item_for_alias("code edit"), Some("vscode"));
        assert!(manager.has_alias("vscode", "Vsc"));
        assert_eq!(manager.item_for_alias("missing"), None);
        assert_eq!(manager.alias_count(), 3);
        assert_eq!(manager.item_count(), 2);
        assert!(!manager.is_empty());
        assert!(
            !manager.add_alias("vscode", "vsc"),
            "same item re-add is a no-op"
        );
        assert!(manager.aliases_for("missing").is_empty());
        // Blank inputs never stick.
        assert!(!manager.add_alias("vscode", "  "));
        assert!(!manager.add_alias("  ", "vsc"));
        assert_eq!(manager.alias_count(), 3);
    }

    #[test]
    fn alias_reassignment_moves_the_owner_last_wins() {
        let mut manager = AliasManager::new();
        manager.add_alias("arc", "zebr");
        manager.add_alias("other", "zebr");
        assert_eq!(manager.item_for_alias("zebr"), Some("other"));
        assert!(manager.aliases_for("arc").is_empty());
        assert_eq!(manager.aliases_for("other"), ["zebr"]);
        assert_eq!(manager.alias_count(), 1, "reassignment keeps one owner");
        // Removing from the old (non-)owner and the owner both behave.
        assert!(!manager.remove_alias("arc", "zebr"));
        assert!(manager.remove_alias("other", "zebr"));
        assert!(manager.is_empty());
        assert_eq!(manager.item_count(), 0);
    }

    #[test]
    fn all_sorts_for_stable_persistence_round_trip() {
        let manager = AliasManager::from_pairs([
            ("vscode".to_owned(), "vsc".to_owned()),
            ("arc".to_owned(), "b".to_owned()),
            ("arc".to_owned(), "a".to_owned()),
        ]);
        let pairs = manager.all();
        assert_eq!(
            pairs,
            [
                ("arc".to_owned(), "a".to_owned()),
                ("arc".to_owned(), "b".to_owned()),
                ("vscode".to_owned(), "vsc".to_owned()),
            ]
        );
        assert_eq!(AliasManager::from_pairs(pairs.clone()).all(), pairs);
        assert_eq!(AliasManager::new(), AliasManager::default());
    }

    #[test]
    fn matched_alias_names_the_winning_alias_only_on_exact_hits() {
        let item = SearchItem::new("vscode", "Visual Studio Code", ItemKind::App)
            .aliases(["vsc".to_owned(), "code".to_owned()]);
        assert_eq!(matched_alias(&item, "vsc"), Some("vsc"));
        assert_eq!(matched_alias(&item, "VSC"), Some("vsc"));
        assert_eq!(matched_alias(&item, "code"), Some("code"));
        assert_eq!(matched_alias(&item, "v"), None, "prefix hits show no tag");
        assert_eq!(matched_alias(&item, "vsc extra"), None);
        assert_eq!(matched_alias(&item, "  "), None);
        assert_eq!(alias_tag(&item), Some("vsc"));
        let bare = SearchItem::new("arc", "Arc", ItemKind::App);
        assert_eq!(matched_alias(&bare, "arc"), None);
        assert_eq!(alias_tag(&bare), None);
    }

    #[test]
    fn apply_alias_manager_stamps_without_duplicating_catalog_aliases() {
        let item = SearchItem::new("vscode", "Visual Studio Code", ItemKind::App)
            .aliases(["code".to_owned()]);
        let mut manager = AliasManager::new();
        manager.add_alias("vscode", "vsc");
        // Manager alias that restates a catalog alias is skipped.
        manager.add_alias("vscode", "Code");
        let stamped = with_manager_aliases(&item, &manager);
        assert_eq!(stamped.aliases, ["code", "vsc"]);
        // Empty manager is an identity map (ranking input unchanged).
        let items = vec![item.clone()];
        assert_eq!(apply_alias_manager(&items, &AliasManager::new()), items);
    }

    #[test]
    fn tier_zero_exact_manager_alias_beats_exact_title() {
        // `zebr` matches one item's *title* exactly (Tier 1) and another
        // item's manager alias exactly (Tier 0): the alias must win.
        let mut manager = AliasManager::new();
        manager.add_alias("arc", "zebr");
        let items = apply_alias_manager(
            &[
                SearchItem::new("zebr-app", "Zebr", ItemKind::App).frecency(1.0),
                SearchItem::new("arc", "Arc", ItemKind::App).frecency(0.5),
            ],
            &manager,
        );
        let results = rank("zebr", &items);
        assert_eq!(results[0].title(), "Arc");
        assert_eq!(results[0].breakdown.tier, 0);
    }

    #[test]
    fn every_alias_of_an_item_is_tier_zero() {
        let mut manager = AliasManager::new();
        manager.add_alias("arc", "first");
        manager.add_alias("arc", "second");
        let items = apply_alias_manager(
            &[
                SearchItem::new("arc", "Arc", ItemKind::App),
                SearchItem::new("other", "Other App", ItemKind::App).frecency(1.0),
            ],
            &manager,
        );
        for query in ["first", "second", "SECOND"] {
            let results = rank(query, &items);
            assert_eq!(results[0].title(), "Arc", "{query}");
            assert_eq!(results[0].breakdown.tier, 0, "{query}");
        }
    }

    #[test]
    fn alias_space_focuses_argument_one() {
        let mut manager = AliasManager::new();
        manager.add_alias("vscode", "vsc");
        manager.add_alias("vscode", "code edit");

        // Trailing space only (key just pressed): empty argument, focus on.
        let invocation = alias_invocation("vsc ", &manager).expect("trailing space");
        assert_eq!(invocation.item_id, "vscode");
        assert_eq!(invocation.alias, "vsc");
        assert_eq!(invocation.argument, "");
        assert!(invocation.focuses_argument);

        // Alias + typed argument (case preserved in the tail).
        let invocation = alias_invocation("vsc ~/notes", &manager).expect("with argument");
        assert_eq!(invocation.argument, "~/notes");
        assert!(invocation.focuses_argument);

        // Multi-word alias: longest prefix wins, tail is the argument.
        let invocation = alias_invocation("code edit README", &manager).expect("multi-word");
        assert_eq!(invocation.alias, "code edit");
        assert_eq!(invocation.argument, "README");

        // No space → plain exact-alias search, not an argument focus.
        assert_eq!(alias_invocation("vsc", &manager), None);
        // Unknown alias → nothing.
        assert_eq!(alias_invocation("nope text", &manager), None);
        assert_eq!(alias_invocation("  ", &manager), None);
        assert_eq!(alias_invocation("vsc ", &AliasManager::new()), None);
        // Alias as a mid-word prefix of another word must not focus.
        assert_eq!(alias_invocation("vscanner x", &manager), None);
    }
}
