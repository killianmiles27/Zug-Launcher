//! SRCH-09 — Fallback commands.
//!
//! Raycast parity (`docs/spec/features/SRCH-09.md`): shown when nothing
//! matches; customizable list (search engines, Quicklinks/Snippets with
//! arguments, Quick AI). Same; also shown at the bottom of non-empty
//! results. Defaults: Ask AI, Google, Search Files, Everything-style
//! path search.
//!
//! * [`FallbackKind`] — the four defaults ([`FallbackKind::AskAi`],
//!   [`FallbackKind::Google`], [`FallbackKind::SearchFiles`],
//!   [`FallbackKind::PathSearch`]) with stable ids for dispatch.
//! * [`build_fallbacks`] — [`SearchItem`]s for a query (titles embed the
//!   verbatim query so the fallback row always shows what the user typed).
//! * [`append_fallbacks`] / [`rank_with_fallbacks`] — the shell glue:
//!   fallbacks replace an empty result list and tail a non-empty one.
//!   Their [`ScoreBreakdown`] is pinned low (tier 2, small total) so they
//!   can never outrank a real catalog hit.
//!
//! Customization is [`FallbackConfig`]: the shell stores the enabled
//! [`FallbackKind`] list (in display order) and passes it to
//! [`build_fallbacks`]; ordering is the list order, not a score sort.

use crate::item::{ItemKind, SearchItem};
use crate::rank::{rank_with, RankConfig, ScoredItem};
use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};

/// Stable id for the Ask AI fallback.
pub const FALLBACK_ASK_AI_ID: &str = "fallback-ask-ai";
/// Stable id for the Google fallback.
pub const FALLBACK_GOOGLE_ID: &str = "fallback-google";
/// Stable id for the Search Files fallback.
pub const FALLBACK_SEARCH_FILES_ID: &str = "fallback-search-files";
/// Stable id for the Everything-style path-search fallback.
pub const FALLBACK_PATH_SEARCH_ID: &str = "fallback-path-search";

/// One fallback kind (the customizable list entries).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FallbackKind {
    /// Ask AI with the query (BYOK; fake provider in lab).
    AskAi,
    /// Search Google for the query.
    Google,
    /// Search the file index for the query.
    SearchFiles,
    /// Everything-style path search for the query.
    PathSearch,
}

impl FallbackKind {
    /// Stable dispatch id.
    pub fn id(self) -> &'static str {
        match self {
            Self::AskAi => FALLBACK_ASK_AI_ID,
            Self::Google => FALLBACK_GOOGLE_ID,
            Self::SearchFiles => FALLBACK_SEARCH_FILES_ID,
            Self::PathSearch => FALLBACK_PATH_SEARCH_ID,
        }
    }

    /// Display title embedding the verbatim query.
    pub fn title(self, query: &str) -> String {
        match self {
            Self::AskAi => format!("Ask AI: {query}"),
            Self::Google => format!("Search Google for {query}"),
            Self::SearchFiles => format!("Search Files: {query}"),
            Self::PathSearch => format!("Path search: {query}"),
        }
    }

    /// Short subtitle shown under the title.
    pub fn subtitle(self) -> &'static str {
        match self {
            Self::AskAi => "Ask AI with your query",
            Self::Google => "Search Google",
            Self::SearchFiles => "Search the file index",
            Self::PathSearch => "Everything-style path search",
        }
    }
}

/// The enabled fallback list, in display order (Raycast: customizable).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackConfig {
    /// Enabled kinds in display order.
    pub kinds: Vec<FallbackKind>,
}

impl Default for FallbackConfig {
    /// The four spec defaults in order: Ask AI, Google, Search Files,
    /// Everything-style path search.
    fn default() -> Self {
        Self {
            kinds: vec![
                FallbackKind::AskAi,
                FallbackKind::Google,
                FallbackKind::SearchFiles,
                FallbackKind::PathSearch,
            ],
        }
    }
}

impl FallbackConfig {
    /// A config with exactly `kinds` enabled, in order (empty disables
    /// fallbacks entirely).
    pub fn custom(kinds: impl IntoIterator<Item = FallbackKind>) -> Self {
        Self {
            kinds: kinds.into_iter().collect(),
        }
    }

    /// Builds the fallback [`SearchItem`]s for `query` under this config.
    pub fn build(&self, query: &str) -> Vec<SearchItem> {
        build_fallbacks(query, self)
    }
}

/// Fallback [`SearchItem`]s for `query` under `config`, in config order.
///
/// Empty/blank queries yield no fallbacks (the empty query shows recents,
/// never web/AI rows). Titles embed the trimmed, verbatim query.
pub fn build_fallbacks(query: &str, config: &FallbackConfig) -> Vec<SearchItem> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    config
        .kinds
        .iter()
        .map(|kind| {
            SearchItem::new(kind.id(), kind.title(trimmed), ItemKind::Command)
                .subtitle(kind.subtitle())
                .keywords([trimmed.to_ascii_lowercase(), kind.subtitle().to_owned()])
        })
        .collect()
}

/// Scores one fallback item low enough to tail any catalog result.
///
/// Tier 2 (never beats the exact tiers), small total, so
/// [`append_fallbacks`] keeps real hits on top.
fn fallback_scored(item: SearchItem) -> ScoredItem {
    ScoredItem {
        item,
        breakdown: ScoreBreakdown {
            total: 0.10,
            tier: 2,
            match_score: 0.10,
            field: FieldKind::Title,
            field_weight: FieldKind::Title.weight(),
            position_bonus: 0.0,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty: 0.0,
            frecency: 0.0,
            query_learning: 0.0,
            type_prior: ItemKind::Command.type_prior(),
            popularity_prior: 0.0,
            vendor_penalty: 0.0,
            sensitivity_min: Sensitivity::Medium.min_score(),
        },
    }
}

/// Appends fallbacks for `query` to `ranked`:
///
/// * empty `ranked` → the fallbacks alone (the whole list),
/// * non-empty `ranked` → `ranked` plus the fallbacks tailed at the
///   bottom (spec: "also shown at bottom of non-empty results").
///
/// With an empty [`FallbackConfig`] this is the identity. Blank queries
/// never gain fallbacks.
pub fn append_fallbacks(
    ranked: Vec<ScoredItem>,
    query: &str,
    config: &FallbackConfig,
) -> Vec<ScoredItem> {
    let fallbacks = build_fallbacks(query, config);
    if fallbacks.is_empty() {
        return ranked;
    }
    let mut out = ranked;
    out.extend(fallbacks.into_iter().map(fallback_scored));
    out
}

/// Ranks `items` for `query` and appends the fallback tail in one call
/// (the shell's single entry point).
pub fn rank_with_fallbacks(
    query: &str,
    items: &[SearchItem],
    config: &FallbackConfig,
    rank_config: RankConfig<'_>,
) -> Vec<ScoredItem> {
    let ranked = rank_with(query, items, rank_config);
    append_fallbacks(ranked, query, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Vec<SearchItem> {
        vec![
            SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command)
                .keywords(["hdr".to_owned(), "toggle".to_owned()]),
            SearchItem::new("arc", "Arc", ItemKind::App)
                .keywords(["browser".to_owned()])
                .frecency(0.85),
        ]
    }

    #[test]
    fn defaults_are_ask_ai_google_search_files_path_in_order() {
        let config = FallbackConfig::default();
        assert_eq!(
            config.kinds,
            vec![
                FallbackKind::AskAi,
                FallbackKind::Google,
                FallbackKind::SearchFiles,
                FallbackKind::PathSearch,
            ]
        );
        let items = build_fallbacks("rust async", &config);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].id, FALLBACK_ASK_AI_ID);
        assert_eq!(items[0].title, "Ask AI: rust async");
        assert_eq!(items[1].title, "Search Google for rust async");
        assert_eq!(items[2].title, "Search Files: rust async");
        assert_eq!(items[3].title, "Path search: rust async");
        assert!(items.iter().all(|item| item.kind == ItemKind::Command));
    }

    #[test]
    fn empty_and_blank_queries_have_no_fallbacks() {
        let config = FallbackConfig::default();
        assert!(build_fallbacks("", &config).is_empty());
        assert!(build_fallbacks("   ", &config).is_empty());
        let ranked = append_fallbacks(vec![], "", &config);
        assert!(
            ranked.is_empty(),
            "blank query shows recents, not fallbacks"
        );
    }

    #[test]
    fn empty_matches_show_fallbacks_and_non_empty_tails_them() {
        let config = FallbackConfig::default();
        // "hdr" matches Toggle HDR; the fallback tail keeps the hit first.
        let ranked = rank_with_fallbacks("hdr", &catalog(), &config, RankConfig::new());
        assert_eq!(ranked[0].title(), "Toggle HDR");
        assert!(ranked.len() > 1, "fallbacks tail the hit: {ranked:?}");
        assert_eq!(ranked[ranked.len() - 1].item.id, FALLBACK_PATH_SEARCH_ID);
        assert!(ranked.iter().any(|row| row.item.id == FALLBACK_ASK_AI_ID));
        assert!(ranked.iter().any(|row| row.item.id == FALLBACK_GOOGLE_ID));
        // Nonsense query: no catalog hit, fallbacks are the whole list.
        let empty = rank_with_fallbacks("zzzqqq-nonsense", &catalog(), &config, RankConfig::new())
            .into_iter()
            .filter(|row| row.item.id.starts_with("fallback-"))
            .collect::<Vec<_>>();
        assert_eq!(empty.len(), 4, "all four fallbacks on empty matches");
    }

    #[test]
    fn custom_list_reorders_and_can_disable_fallbacks() {
        let only_google = FallbackConfig::custom([FallbackKind::Google]);
        let items = build_fallbacks("zug", &only_google);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, FALLBACK_GOOGLE_ID);
        let none = FallbackConfig::custom([]);
        let ranked = rank_with_fallbacks("zzzqqq-nonsense", &catalog(), &none, RankConfig::new());
        assert!(ranked.is_empty(), "disabled list appends nothing");
        let reversed = FallbackConfig::custom([FallbackKind::PathSearch, FallbackKind::AskAi]);
        let items = build_fallbacks("zug", &reversed);
        assert_eq!(items[0].id, FALLBACK_PATH_SEARCH_ID);
        assert_eq!(items[1].id, FALLBACK_ASK_AI_ID);
    }
}
