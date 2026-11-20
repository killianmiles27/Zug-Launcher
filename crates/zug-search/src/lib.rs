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
//! `zug-lab` fixture catalog. Beyond ranking, SRCH-07/08/09/13 add the
//! per-command hotkey registry + hold/double-tap machines ([`hotkeys`]),
//! The crate is storage- and UI-free for ranking; SRCH-05/11/12/16 add
//! the empty-query [`suggestions`], the Up/Down [`history`] ring, digit
//! [`quickselect`] jumps and command enable/disable + deeplink
//! [`management`], persisted by [`store`].
//! inline command args ([`args`]), fallback commands ([`fallbacks`]) and
//! URL detection ([`urls`]).
//!
//! [`frizbee`]: https://docs.rs/frizbee

mod matching;
mod rank;
mod score;
pub mod store;

pub mod actions;
pub mod aliases;
pub mod args;
pub mod colors;
pub mod fallbacks;
pub mod favorites;
pub mod folder_browser;
pub mod history;
pub mod hotkeys;
pub mod item;
pub mod management;
pub mod quickselect;
pub mod recent;
pub mod sections;
pub mod suggestions;
pub mod urls;

pub use actions::{
    all_action_ids, find_action, primary_action, rank_actions, ActionItem, ActionSlot, RankedAction,
};
pub use aliases::{
    alias_invocation, alias_tag, apply_alias_manager, matched_alias, with_manager_aliases,
    AliasInvocation, AliasManager,
};
pub use args::{
    ArgKind, ArgsError, ArgsSession, CommandArg, Direction, Focus, TabOutcome, MAX_ARGS,
};
pub use colors::{
    color_actions, detect_color, is_color_query, pick_screen_color, pick_screen_color_row,
    pick_screen_color_with_sampler, prepend_color_actions, ColorConversions, DetectedColor,
    COLOR_COPY_CSS_VAR_ID, COLOR_COPY_HEX_ID, COLOR_COPY_HSL_ID, COLOR_COPY_OKLCH_ID,
    COLOR_COPY_RGB_ID, COLOR_COPY_RUST_ID, COLOR_COPY_WINUI_ID, PICKER_FIXTURE,
    PICK_SCREEN_COLOR_ID,
};
pub use fallbacks::{
    append_fallbacks, build_fallbacks, rank_with_fallbacks, FallbackConfig, FallbackKind,
    FALLBACK_ASK_AI_ID, FALLBACK_GOOGLE_ID, FALLBACK_PATH_SEARCH_ID, FALLBACK_SEARCH_FILES_ID,
};
pub use favorites::{
    favorites_sections, split_favorites, FavoriteManager, FavoriteSlot, FAVORITES_SECTION_ID,
    FAVORITES_SECTION_TITLE, MAX_FAVORITES,
};
pub use folder_browser::{
    expand_path, is_path_query, list_dir, on_shift_tab, on_sort_toggle, parent_dir,
    parse_path_query, DirEntry, FolderBrowser, PathQuery, SortMode,
};
pub use history::SearchHistory;
pub use management::{deeplink_for_item, filter_to_enabled, CommandManager};
pub use quickselect::{
    badge_for_index, badges_for_visible, digit_for_index, index_for_digit, resolve_quick_select,
    shortcut_label, QuickSelectBadge, MAX_QUICK_SELECT,
};
pub use recent::{
    file_name_of, list_lnk_files, merge_recent, parse_lnk_target, read_recent_folder,
    read_windows_recent, recent_entry_from_lnk, recent_entry_from_lnk_name, recent_items_for_query,
    recent_search_items, recent_to_search_item, windows_recent_dir, windows_recent_dir_for,
    RecentEntry,
};
pub use suggestions::{
    quick_ai_row, suggest_for_query, suggest_items, suggestions_section, SuggestionContext,
    HOUR_HABIT_BOOST, MAX_SUGGESTED_ITEMS, QUICK_AI_ITEM_ID, QUICK_AI_SUBTITLE, QUICK_AI_TITLE,
    RUNNING_APP_BOOST, SUGGESTIONS_SECTION_ID, SUGGESTIONS_SECTION_TITLE,
};

pub use hotkeys::{
    CommandHotkey, DoubleTapModifierStateMachine, DoubleTapOutcome, HoldOutcome,
    HoldToShowStateMachine, HotkeyConflict, HotkeyMode, HotkeyRegistry,
    DEFAULT_DOUBLE_TAP_WINDOW_MS, DEFAULT_HOLD_THRESHOLD_MS,
};
pub use item::{ItemKind, SearchItem};
pub use rank::{is_calculator_query, rank, rank_with, PreparedCatalog, RankConfig, ScoredItem};
pub use score::{FieldKind, ScoreBreakdown, Sensitivity};
pub use sections::{flatten_sections, group_into_sections, SearchSection, MAX_DISPLAY_ROWS};
pub use store::{
    Store, StoreError, FRECENCY_CAP, FRECENCY_HALF_LIFE_DAYS, MAX_HISTORY_ENTRIES,
    QUERY_LEARNING_CAP, QUERY_LEARNING_HALF_LIFE_DAYS,
};
pub use urls::{
    detect_url, is_url_query, open_url, open_url_in_profile, prepend_url_actions, url_actions,
    BrowserProfile, DetectedUrl, URL_OPEN_ID, URL_OPEN_IN_PREFIX,
};

/// Test-only lock serializing updates of process-wide lab mode.
///
/// `lab_mode()` is process-wide, so tests that toggle it must take this
/// lock (see `hotkeys::tests` and `urls::tests`).
#[cfg(test)]
pub(crate) static SEARCH_LAB_SWITCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
