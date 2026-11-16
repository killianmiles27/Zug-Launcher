//! SRCH-05 — Suggestions section on the empty query.
//!
//! Raycast parity (`docs/spec/features/SRCH-05.md`): with no query
//! typed (under Favorites), the launcher shows suggested apps —
//! PowerPoint-, Teams- or Excel-style rows — by recency for the current
//! hour-of-day / weekday, with running-app awareness. This module is
//! the storage- and UI-free model the root shell renders from:
//!
//! * [`suggest_items`] — the top [`MAX_SUGGESTED_ITEMS`] (5) catalog
//!   suggestions for [`SuggestionContext`] on an empty query (non-file
//!   kinds only, disabled commands excluded). Score mirrors
//!   [`crate::rank::rank_empty`]: frecency `0.35` + type prior +
//!   popularity prior, plus the two context boosts from
//!   `docs/spec/fuzzy-search.md` (running app `+0.03`, same-hour habit
//!   `+0.05`). [`suggest_for_query`] adds the empty-query gate: any
//!   non-blank query yields no suggestions.
//! * [`quick_ai_row`] — the Quick AI shortcut row appended after the
//!   suggestions (same id/title/subtitle/keywords as the catalog
//!   built-in `zug-app::search` adds, so the two cannot drift), and
//!   [`suggestions_section`] — the `Suggestions` section (id
//!   `suggestions`) with those rows plus the shortcut tailed last.
//!
//! Hour/weekday/habit inputs are explicit (no wall-clock reads): the
//! shell supplies its [`FakeClock`](https://docs.rs/) hour/weekday,
//! running app ids, and habit usage counts keyed by
//! `(item_id, hour_of_day, weekday)`.
//!
//! Single-threaded inputs by value: the shell builds one
//! [`SuggestionContext`] per empty-query render; the sets are small
//! (running apps, habit rows).

use std::collections::{HashMap, HashSet};

use crate::item::{ItemKind, SearchItem};
use crate::rank::ScoredItem;
use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};
use crate::sections::SearchSection;

/// Maximum suggested rows (Raycast shows 5); the Quick AI shortcut is
/// extra, not part of this budget.
pub const MAX_SUGGESTED_ITEMS: usize = 5;

/// Section id for the suggestions group.
pub const SUGGESTIONS_SECTION_ID: &str = "suggestions";
/// Section header for the suggestions group.
pub const SUGGESTIONS_SECTION_TITLE: &str = "Suggestions";

/// Stable id of the Quick AI shortcut row. Matches the `quick-ai`
/// built-in `zug-app::search` adds to the catalog.
pub const QUICK_AI_ITEM_ID: &str = "quick-ai";
/// Title of the Quick AI shortcut row.
pub const QUICK_AI_TITLE: &str = "Quick AI";
/// Subtitle of the Quick AI shortcut row.
pub const QUICK_AI_SUBTITLE: &str = "Ask AI about selection";

/// Context boost for a running app (`docs/spec/fuzzy-search.md`).
pub const RUNNING_APP_BOOST: f64 = 0.03;
/// Context boost for a same-hour-of-day habit (`docs/spec/fuzzy-search.md`).
pub const HOUR_HABIT_BOOST: f64 = 0.05;

/// Empty-query suggestion inputs (all explicit; no wall-clock reads).
///
/// `hour_of_day` is `0..=23`, `weekday` is `0..=6` (`0` = Sunday, the
/// shell's clock convention). `habit_uses` keys are
/// `(item_id, hour_of_day, weekday)` with use counts; only a `> 0`
/// count for the exact current `(hour, weekday)` earns the boost.
/// Out-of-range hour/weekday values simply never match a habit row
/// (they do not panic).
#[derive(Clone, Debug, Default)]
pub struct SuggestionContext {
    /// Hour of day `0..=23` for the habit lookup.
    pub hour_of_day: u8,
    /// Weekday `0..=6` (`0` = Sunday) for the habit lookup.
    pub weekday: u8,
    /// Catalog ids of currently running apps (running-app boost).
    pub running_ids: HashSet<String>,
    /// Habit usage counts keyed by `(item_id, hour, weekday)`.
    pub habit_uses: HashMap<(String, u8, u8), u32>,
    /// Disabled command ids (`Store::disabled_command_ids`, SRCH-16).
    pub disabled_ids: HashSet<String>,
}

impl SuggestionContext {
    /// Context for `hour_of_day` / `weekday` with no running apps,
    /// habits or disabled commands.
    pub fn new(hour_of_day: u8, weekday: u8) -> Self {
        Self {
            hour_of_day,
            weekday,
            running_ids: HashSet::new(),
            habit_uses: HashMap::new(),
            disabled_ids: HashSet::new(),
        }
    }

    /// Builder: running app ids.
    pub fn with_running(mut self, running_ids: HashSet<String>) -> Self {
        self.running_ids = running_ids;
        self
    }

    /// Builder: habit usage counts keyed by `(item_id, hour, weekday)`.
    pub fn with_habits(mut self, habit_uses: HashMap<(String, u8, u8), u32>) -> Self {
        self.habit_uses = habit_uses;
        self
    }

    /// Builder: disabled command ids.
    pub fn with_disabled(mut self, disabled_ids: HashSet<String>) -> Self {
        self.disabled_ids = disabled_ids;
        self
    }
}

/// The Quick AI shortcut row (id/title/subtitle/keywords mirror the
/// `zug-app::search` catalog built-in exactly).
pub fn quick_ai_row() -> SearchItem {
    SearchItem::new(QUICK_AI_ITEM_ID, QUICK_AI_TITLE, ItemKind::Command)
        .subtitle(QUICK_AI_SUBTITLE)
        .keywords([
            "quick ai".to_owned(),
            "ai".to_owned(),
            "ask".to_owned(),
            "ask ai".to_owned(),
        ])
        .frecency(0.60)
        .popularity_prior(0.05)
}

/// Scores a suggestion (or the Quick AI row) like [`crate::rank::rank_empty`]
/// recents: no text match, frecency + priors, Tier 2.
fn suggestion_scored(item: SearchItem, total: f64) -> ScoredItem {
    let frecency = (item.frecency as f64 * 0.35).min(0.35);
    ScoredItem {
        item: item.clone(),
        breakdown: ScoreBreakdown {
            total,
            tier: 2,
            match_score: 0.0,
            field: FieldKind::Title,
            field_weight: 0.0,
            position_bonus: 0.0,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty: 0.0,
            frecency,
            query_learning: 0.0,
            type_prior: item.kind.type_prior(),
            popularity_prior: item.popularity_prior as f64,
            vendor_penalty: 0.0,
            sensitivity_min: Sensitivity::Medium.min_score(),
        },
    }
}

/// Suggestion score for one item under `ctx` (see module docs):
/// frecency `0.35` + type prior + popularity prior, then the
/// running-app (`+0.03`) and same-hour/weekday habit (`+0.05`) boosts.
fn suggestion_score(item: &SearchItem, ctx: &SuggestionContext) -> f64 {
    let frecency = (item.frecency as f64 * 0.35).min(0.35);
    let mut total = frecency + item.kind.type_prior() + item.popularity_prior as f64;
    if ctx.running_ids.contains(&item.id) {
        total += RUNNING_APP_BOOST;
    }
    let habit = ctx
        .habit_uses
        .get(&(item.id.clone(), ctx.hour_of_day, ctx.weekday))
        .copied()
        .unwrap_or(0);
    if habit > 0 {
        total += HOUR_HABIT_BOOST;
    }
    total
}

/// The top [`MAX_SUGGESTED_ITEMS`] suggestions for an empty query,
/// best first.
///
/// File-tree rows (files/folders and the synthetic calculator row) and
/// disabled commands never suggest; ties break by title then id, same
/// as the recents sort. The Quick AI shortcut is not part of this list
/// — use [`quick_ai_row`] / [`suggestions_section`] for it.
pub fn suggest_items(items: &[SearchItem], ctx: &SuggestionContext) -> Vec<ScoredItem> {
    let mut scored: Vec<ScoredItem> = Vec::new();
    for item in items {
        if !matches!(
            item.kind,
            ItemKind::App | ItemKind::Command | ItemKind::Setting
        ) {
            continue;
        }
        if ctx.disabled_ids.contains(&item.id) {
            continue;
        }
        let total = suggestion_score(item, ctx);
        scored.push(suggestion_scored(item.clone(), total));
    }
    scored.sort_by(|a, b| {
        b.breakdown
            .total
            .total_cmp(&a.breakdown.total)
            .then_with(|| a.item.title.cmp(&b.item.title))
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    scored.truncate(MAX_SUGGESTED_ITEMS);
    scored
}

/// Suggestions for `query`: the empty-query list when the query is
/// blank, nothing otherwise (suggestions never appear under a typed
/// query).
pub fn suggest_for_query(
    query: &str,
    items: &[SearchItem],
    ctx: &SuggestionContext,
) -> Vec<ScoredItem> {
    if !query.trim().is_empty() {
        return Vec::new();
    }
    suggest_items(items, ctx)
}

/// The `Suggestions` section for empty-query rendering: the given
/// suggestions (at most [`MAX_SUGGESTED_ITEMS`]) with the Quick AI
/// shortcut row tailed last. Returns `None` when there is nothing to
/// suggest (the shell shows recents instead).
pub fn suggestions_section(suggested: Vec<ScoredItem>) -> Option<SearchSection> {
    if suggested.is_empty() {
        return None;
    }
    let mut rows = suggested;
    rows.push(suggestion_scored(quick_ai_row(), 0.0));
    Some(SearchSection {
        id: SUGGESTIONS_SECTION_ID.to_owned(),
        title: SUGGESTIONS_SECTION_TITLE.to_owned(),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Vec<SearchItem> {
        vec![
            SearchItem::new("arc", "Arc", ItemKind::App).frecency(0.9),
            SearchItem::new("teams", "Microsoft Teams", ItemKind::App).frecency(0.8),
            SearchItem::new("excel", "Excel", ItemKind::App).frecency(0.7),
            SearchItem::new("ppt", "PowerPoint", ItemKind::App).frecency(0.6),
            SearchItem::new("vscode", "Visual Studio Code", ItemKind::App).frecency(0.5),
            SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command).frecency(0.4),
            SearchItem::new("settings", "HDR Settings", ItemKind::Setting).frecency(0.3),
            SearchItem::new("notes", "Notes", ItemKind::App).frecency(0.2),
        ]
    }

    #[test]
    fn caps_at_five_and_orders_by_frecency() {
        let ctx = SuggestionContext::new(9, 1);
        let suggested = suggest_items(&catalog(), &ctx);
        assert_eq!(suggested.len(), MAX_SUGGESTED_ITEMS);
        let titles: Vec<&str> = suggested.iter().map(ScoredItem::title).collect();
        assert_eq!(
            titles,
            [
                "Arc",
                "Microsoft Teams",
                "Excel",
                "PowerPoint",
                "Visual Studio Code"
            ]
        );
        // Score shape matches rank_empty recents (frecency .35 + prior).
        let top = &suggested[0];
        assert!(approx(
            top.breakdown.total,
            0.9 * 0.35 + ItemKind::App.type_prior()
        ));
        assert_eq!(top.breakdown.tier, 2);
        assert_eq!(top.breakdown.match_score, 0.0);
    }

    #[test]
    fn running_app_boost_breaks_frecency_ties() {
        // PowerPoint (0.60) trails Excel (0.70) by 0.10 frecency, i.e.
        // 0.035 score points; the +0.03 running boost alone does not
        // flip it, so pair Notes (0.20) against PowerPoint instead:
        // Excel-vs-PowerPoint needs the habit boost too (next test).
        let mut ctx = SuggestionContext::new(10, 3);
        ctx.running_ids.insert("ppt".to_owned());
        let suggested = suggest_items(&catalog(), &ctx);
        // Excel still leads; PowerPoint (0.60*.35+.10+.03 = .34) now
        // beats Visual Studio Code (0.50*.35+.10 = .275) and takes slot 4.
        let titles: Vec<&str> = suggested.iter().map(ScoredItem::title).collect();
        assert_eq!(titles[0], "Arc");
        assert_eq!(titles[3], "PowerPoint");
        assert_eq!(titles[4], "Visual Studio Code");
        let ppt = suggested.iter().find(|row| row.item.id == "ppt").unwrap();
        assert!(approx(ppt.breakdown.total, 0.60 * 0.35 + 0.10 + 0.03));
    }

    #[test]
    fn hour_habit_boost_applies_only_for_same_hour_and_weekday() {
        // PowerPoint gains +0.05 from a (9, Monday) habit; Excel is
        // ahead by 0.035, so the habit flips PowerPoint above Excel.
        let mut habits = HashMap::new();
        habits.insert(("ppt".to_owned(), 9u8, 1u8), 3u32);
        let ctx = SuggestionContext::new(9, 1).with_habits(habits);
        let rows = suggest_items(&catalog(), &ctx);
        let titles: Vec<&str> = rows.iter().map(ScoredItem::title).collect();
        assert!(titles.contains(&"PowerPoint"));
        assert!(titles.contains(&"Excel"));
        let ppt_at = titles.iter().position(|t| *t == "PowerPoint").unwrap();
        let excel_at = titles.iter().position(|t| *t == "Excel").unwrap();
        assert!(ppt_at < excel_at, "habit flips the order: {titles:?}");

        // Same habits, different hour or weekday: no boost, no flip.
        let mut habits = HashMap::new();
        habits.insert(("ppt".to_owned(), 9u8, 1u8), 3u32);
        let other_hour = SuggestionContext::new(10, 1).with_habits(habits);
        let rows = suggest_items(&catalog(), &other_hour);
        let titles: Vec<&str> = rows.iter().map(ScoredItem::title).collect();
        let excel_at = titles.iter().position(|t| *t == "Excel").unwrap();
        let ppt_at = titles
            .iter()
            .position(|t| *t == "PowerPoint")
            .unwrap_or(usize::MAX);
        assert!(excel_at < ppt_at, "no boost at 10:00: {titles:?}");

        let mut habits = HashMap::new();
        habits.insert(("ppt".to_owned(), 9u8, 1u8), 3u32);
        let other_day = SuggestionContext::new(9, 2).with_habits(habits);
        let rows = suggest_items(&catalog(), &other_day);
        let titles: Vec<&str> = rows.iter().map(ScoredItem::title).collect();
        let excel_at = titles.iter().position(|t| *t == "Excel").unwrap();
        let ppt_at = titles
            .iter()
            .position(|t| *t == "PowerPoint")
            .unwrap_or(usize::MAX);
        assert!(excel_at < ppt_at, "no boost on Tuesday: {titles:?}");
    }

    #[test]
    fn non_blank_query_yields_no_suggestions_and_files_are_excluded() {
        let ctx = SuggestionContext::new(9, 1);
        assert!(suggest_for_query("hdr", &catalog(), &ctx).is_empty());
        assert!(!suggest_for_query("   ", &catalog(), &ctx).is_empty());
        assert!(!suggest_for_query("", &catalog(), &ctx).is_empty());

        // Files/folders/calculator never suggest; disabled ones drop.
        let mut items = catalog();
        items.push(
            SearchItem::new("notes.txt", "notes.txt", ItemKind::File)
                .path("C:\\notes.txt")
                .frecency(1.0),
        );
        items.push(
            SearchItem::new("docs", "Documents", ItemKind::Folder)
                .path("C:\\Documents")
                .frecency(1.0),
        );
        let mut disabled = HashSet::new();
        disabled.insert("arc".to_owned());
        let ctx = SuggestionContext::new(9, 1).with_disabled(disabled);
        let rows = suggest_items(&items, &ctx);
        let titles: Vec<&str> = rows.iter().map(ScoredItem::title).collect();
        assert!(!titles.contains(&"Arc"));
        assert!(!titles.contains(&"notes.txt"));
        assert!(!titles.contains(&"Documents"));
        assert_eq!(titles.len(), MAX_SUGGESTED_ITEMS);
    }

    #[test]
    fn quick_ai_row_mirrors_catalog_builtin_and_tails_section() {
        let row = quick_ai_row();
        assert_eq!(row.id, QUICK_AI_ITEM_ID);
        assert_eq!(row.title, QUICK_AI_TITLE);
        assert_eq!(row.subtitle, QUICK_AI_SUBTITLE);
        assert_eq!(row.kind, ItemKind::Command);
        assert_eq!(row.keywords, ["quick ai", "ai", "ask", "ask ai"]);
        assert_eq!(row.frecency, 0.60);

        assert!(suggestions_section(vec![]).is_none());
        let ctx = SuggestionContext::new(9, 1);
        let section = suggestions_section(suggest_items(&catalog(), &ctx)).unwrap();
        assert_eq!(section.id, SUGGESTIONS_SECTION_ID);
        assert_eq!(section.title, SUGGESTIONS_SECTION_TITLE);
        assert_eq!(section.rows.len(), MAX_SUGGESTED_ITEMS + 1);
        assert_eq!(section.rows[0].title(), "Arc");
        assert_eq!(section.rows[MAX_SUGGESTED_ITEMS].item.id, QUICK_AI_ITEM_ID);
        assert_eq!(section.rows[MAX_SUGGESTED_ITEMS].title(), QUICK_AI_TITLE);
    }

    // f32 frecency loses precision converting to f64; 1e-6 is ample.
    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }
}
