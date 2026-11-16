//! `zug-search` — blended fuzzy ranking (LAB-07, SRCH-02/03).
//!
//! Implements the scoring model from `docs/spec/fuzzy-search.md`:
//!
//! * Pipeline 3 candidate generation via [`frizbee`] (SIMD Smith-Waterman
//!   with typo tolerance: `High` forces `0`, `Medium` uses `0` typos for
//!   tokens of length <= 3, `1` for 4-7, `2` for 8+, `Low` adds one). Frizbee
//!   only gates which fields are candidates \u2014 the blended score below is
//!   computed deterministically from string checks (exact / word-prefix /
//!   substring / acronym / edit-distance), so results and [`ScoreBreakdown`]
//!   dumps are stable across CPUs.
//! * Rerank tiers: Tier 0 exact alias, Tier 1 exact title, Tier 2 everything
//!   else by blended score. (A hard "alias prefix" tier is deliberately not
//!   a tier: a long alias such as `nextcloud` must never shadow the intended
//!   `Next Track` command; alias prefixes still score via the prefix bonus,
//!   and exact alias/title matches stay hard tiers so muscle memory holds.)
//! * Field weights: alias `1.00` - title `0.90` - acronym `0.85` - keyword
//!   `0.70` - exe `0.60` - subtitle `0.40` - path `0.30`.
//! * Position bonuses: prefix-of-title `+0.25`, word-start `+0.15`
//!   (non-initial words), contiguous run `+0.05`, exact case `+0.02`. The
//!   prefix and word-start bonuses describe the same event and never stack.
//! * Penalties: typo `-0.20` each, gap `-0.01` per skipped character inside
//!   the matched span (capped `-0.10`), length `-0.002` per extra character.
//! * Frecency (capped contribution `0.35`, 7-day half-life), query learning
//!   (capped `0.50`, 30-day half-life, per query prefix) via the SQLite
//!   [`store`] when a [`RankConfig`] carries one, type prior (app `0.10`,
//!   command `0.08`, setting `0.04`, file/folder `0.0`), per-item
//!   popularity prior (obscure Windows tools carry `-0.15`), and a `-0.20`
//!   vendor-dir penalty for anything under `build`/`target`/`node_modules`-
//!   style paths. Sensitivity presets (`High` `0.55` / `Medium` `0.40` /
//!   `Low` `0.25` min score) gate Tier 2 rows.
//! * Short queries (single token, length <= 2): only prefix / word-start /
//!   acronym matches count, and files are excluded (ranked mostly by
//!   frecency, per the spec).
//! * File `ext:` filters, `%ENV%` path mode (folders first), synonym
//!   expansion, and a synthetic `Calculator` row for arithmetic/currency
//!   queries.
//!
//! The crate is storage- and UI-free: callers pass [`SearchItem`] slices and
//! get [`ScoredItem`]s back ordered best-first. The ranking test suite lives
//! in `tests/ranking.rs` and runs every `tests/ranking.toml` case over the
//! `zug-lab` fixture catalog.
//!
//! [`frizbee`]: https://docs.rs/frizbee

mod matching;
mod rank;
mod score;
pub mod store;

pub mod actions;
pub mod aliases;
pub mod favorites;
pub mod item;
pub mod sections;

pub use actions::{
    all_action_ids, find_action, primary_action, rank_actions, ActionItem, ActionSlot, RankedAction,
};
pub use aliases::{
    alias_invocation, alias_tag, apply_alias_manager, matched_alias, with_manager_aliases,
    AliasInvocation, AliasManager,
};
pub use favorites::{
    favorites_sections, split_favorites, FavoriteManager, FavoriteSlot, FAVORITES_SECTION_ID,
    FAVORITES_SECTION_TITLE, MAX_FAVORITES,
};

pub use item::{ItemKind, SearchItem};
pub use rank::{is_calculator_query, rank, rank_with, RankConfig, ScoredItem};
pub use score::{FieldKind, ScoreBreakdown, Sensitivity};
pub use sections::{flatten_sections, group_into_sections, SearchSection, MAX_DISPLAY_ROWS};
pub use store::{
    Store, StoreError, FRECENCY_CAP, FRECENCY_HALF_LIFE_DAYS, QUERY_LEARNING_CAP,
    QUERY_LEARNING_HALF_LIFE_DAYS,
};
