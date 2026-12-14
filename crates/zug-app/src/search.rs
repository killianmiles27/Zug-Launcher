//! Unified fuzzy root search: the SRCH-01 catalog + lab evaluator.
//!
//! The catalog is the `apps:realistic-pc` fixture set converted to
//! [`SearchItem`]s (apps, commands, Windows Settings) plus the Zug
//! built-ins the root shell must always offer (`Quick AI`, `Clipboard
//! History`). [`evaluate`] ranks a query with `zug-search`, truncates to
//! the display budget and groups the survivors by kind, so the lab
//! snapshot rows/sections and the rendered GPUI list carry the same
//! titles, tags and scores in the same order.
//!
//! Lab wiring installs [`evaluator`] on the shared [`LabAppState`]
//! (see [`crate::lab`]): until then the state keeps its 6-fixture shape.

use std::sync::{Arc, Mutex, OnceLock};

use zug_lab::fixtures::{realistic_pc_apps, FixtureItem, ItemKind as FixtureKind};
use zug_lab::state::{Row, ScoreBreakdown, SearchEvaluator, SearchResults, Section, StateSnapshot};
use zug_search::ItemKind;
use zug_search::{
    group_into_sections, matched_alias, rank, split_favorites, FavoriteManager, ScoredItem,
    SearchItem, MAX_DISPLAY_ROWS,
};

/// The unified catalog: the fixture PC plus the built-ins it lacks.
///
/// Deterministic and in-memory; built once and shared via
/// [`catalog_arc`].
pub fn search_catalog() -> Vec<SearchItem> {
    let fixtures = realistic_pc_apps();
    let lab_apps: Vec<_> = fixtures
        .iter()
        .filter(|item| item.kind == FixtureKind::App)
        .map(|item| zug_apps::index::App {
            title: item.title.clone(),
            target: Some(format!("fixture:{}", item.id)),
            aumid: None,
            launch_args: Vec::new(),
        })
        .collect();
    let discovered = if cfg!(test) {
        zug_apps::index::deduplicate(lab_apps)
    } else {
        zug_apps::index::discover(&lab_apps, false)
    };
    let mut items: Vec<SearchItem> = fixtures
        .iter()
        .filter(|item| item.kind != FixtureKind::App)
        .map(catalog_item)
        .collect();
    if cfg!(test) || zug_platform::dry_run_enabled() {
        items.extend(discovered.iter().filter_map(|app| {
            fixtures
                .iter()
                .find(|item| item.title == app.title)
                .map(catalog_item)
        }));
    } else {
        items.extend(discovered.iter().map(zug_apps::index::App::search_item));
    }
    // Built-ins the root shell promises (task: Toggle HDR, Search Files,
    // Quick AI, Clipboard History, Settings). Toggle HDR, Search Files
    // and Open Settings already ship in the catalog; Quick AI and
    // Clipboard History do not, so they are added here when missing.
    if !items.iter().any(|item| item.id == "quick-ai") {
        items.push(builtin_command(
            "quick-ai",
            "Quick AI",
            "Ask AI about selection",
            &["quick ai", "ai", "ask", "ask ai"],
            0.60,
        ));
    }
    if !items.iter().any(|item| item.id == "clipboard-history") {
        items.push(builtin_command(
            "clipboard-history",
            "Clipboard History",
            "Search copied items",
            &["clipboard", "history", "copy", "copied"],
            0.70,
        ));
    }
    // CORE-15: Toggle Game Mode (pause hotkeys in games) — the fixture
    // catalog already carries it, but the real window must offer it even
    // when the fixture app list changes.
    if !items.iter().any(|item| item.id == "toggle-game-mode") {
        items.push(builtin_command(
            "toggle-game-mode",
            "Toggle Game Mode",
            "Pause hotkeys in games",
            &["toggle", "game mode", "gaming", "pause hotkeys"],
            0.65,
        ));
    }
    // CORE-19: Check for Updates (velopack) — same reasoning as above.
    if !items.iter().any(|item| item.id == "check-updates") {
        items.push(builtin_command(
            "check-updates",
            "Check for Updates",
            "Update Zug via Velopack",
            &["check", "updates", "update", "velopack", "upgrade"],
            0.65,
        ));
    }
    items
}

/// Shared catalog handle for the evaluator (built once per process).
pub fn catalog_arc() -> Arc<Vec<SearchItem>> {
    static CATALOG: OnceLock<Arc<Vec<SearchItem>>> = OnceLock::new();
    CATALOG.get_or_init(|| Arc::new(search_catalog())).clone()
}

/// The evaluator the lab installs so pipe snapshots rank live.
pub fn evaluator() -> SearchEvaluator {
    let catalog = catalog_arc();
    Arc::new(move |query: &str| evaluate_for(&catalog, query))
}

/// Ranks `query` over the shared catalog (display rows + sections).
///
/// Truncation happens before grouping, so the flat order the snapshot
/// exposes is exactly the order the shell renders.
pub fn evaluate(query: &str) -> SearchResults {
    evaluate_for(&catalog_arc(), query)
}

/// Ranks `query` over `catalog`. Split out so tests can pass a small
/// catalog without touching the process-wide one.
///
/// Calculator queries (`is_calculator_query`) never search the catalog:
/// they short-circuit to the single `Calculator` row, exactly like
/// `zug-search`'s own calculator row (title = the query, subtitle =
/// `Calculator`), so the snapshot keeps the query as the top row the
/// CALC scenarios assert while [`crate::LauncherView`] renders the live
/// [`zug_calc::CalcCard`] from the same query. Anything else ranks the
/// catalog and then splits favorites out front when the process-wide
/// [`FavoriteManager`] is non-empty (SRCH-04).
pub fn evaluate_for(catalog: &[SearchItem], query: &str) -> SearchResults {
    if let Some(calculator) = calculator_search_results(query) {
        return calculator;
    }
    let ranked = rank(query, catalog);
    let sections = {
        let favorites = favorites();
        let guard = favorites.lock().expect("favorites lock poisoned");
        if guard.is_empty() {
            group_into_sections(ranked.into_iter().take(MAX_DISPLAY_ROWS).collect())
        } else {
            let ranked = with_favorites_injected(ranked, catalog, query, guard.ids());
            // Split before truncating so favorites always survive the
            // display budget (SRCH-04: pins top the list on an empty
            // query); only the rest fills the remaining room.
            let (favorite_rows, rest) = split_favorites(ranked, guard.ids());
            let room = MAX_DISPLAY_ROWS.saturating_sub(favorite_rows.len());
            let mut sections = Vec::new();
            if !favorite_rows.is_empty() {
                sections.push(zug_search::SearchSection {
                    id: "favorites".to_owned(),
                    title: "Favorites".to_owned(),
                    rows: favorite_rows,
                });
            }
            sections.extend(group_into_sections(rest.into_iter().take(room).collect()));
            sections
        }
    };
    let rows = sections
        .iter()
        .flat_map(|section| section.rows.iter())
        .map(stored_row)
        .collect::<Vec<_>>();
    SearchResults {
        sections: sections
            .iter()
            .map(|section| Section {
                id: section.id.clone(),
                title: section.title.clone(),
            })
            .collect(),
        rows,
    }
}

/// Process-wide ordered favorites (SRCH-04).
///
/// One manager per process: the real window is a single process, so the
/// manager is loaded once from `%LOCALAPPDATA%\Zug\favorites.json`
/// (live desktop mode) and written back on every change. Lab and
/// dry-run runs never touch the file: they start empty and keep the
/// process-local list, so scenarios stay deterministic on any host.
/// `Ctrl+F` toggles the selected row through [`toggle_favorite`]
/// (driven by [`crate::LauncherView`] from the lab event log) and the next
/// evaluation splits them out front via `favorites_sections`.
static FAVORITES: OnceLock<Mutex<FavoriteManager>> = OnceLock::new();

/// The shared favorites manager.
pub fn favorites() -> &'static Mutex<FavoriteManager> {
    FAVORITES.get_or_init(|| Mutex::new(load_favorites()))
}

/// Toggles `id` in the shared favorites (add when absent, remove when
/// pinned) and persists the new order. Returns the manager's verdict
/// (`false` for a removed pin or a refused new one).
pub fn toggle_favorite(id: &str) -> bool {
    let mut guard = favorites().lock().expect("favorites lock poisoned");
    let before = guard.clone();
    let added = guard.toggle(id);
    if *guard != before {
        persist_favorites(&guard);
    }
    added
}

/// `%LOCALAPPDATA%\Zug\favorites.json`.
fn favorites_path() -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())?;
    Some(
        std::path::PathBuf::from(local)
            .join("Zug")
            .join("favorites.json"),
    )
}

/// Where favorites are saved, or `None` when this run must not persist
/// (dry-run/lab, unit tests, or no `LOCALAPPDATA`).
fn favorites_write_path() -> Option<std::path::PathBuf> {
    // Unit tests stay hermetic: they must never read or write the real
    // user's favorites file (AGENTS §2.4), and loading it would make
    // process-wide favorites assertions depend on the host.
    if cfg!(test) || zug_platform::dry_run_enabled() {
        return None;
    }
    favorites_path()
}

fn load_favorites() -> FavoriteManager {
    let Some(path) = favorites_write_path() else {
        return FavoriteManager::new();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => FavoriteManager::from_ids(parse_favorites(&text)),
        Err(_) => FavoriteManager::new(),
    }
}

fn persist_favorites(manager: &FavoriteManager) {
    let Some(path) = favorites_write_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(err) = std::fs::write(&path, encode_favorites(manager.ids())) {
        // No path: it sits under the user's profile and names the account.
        tracing::warn!("favorites were not saved: {err}");
    }
}

/// Serializes favorite ids as a JSON string array.
///
/// Hand-rolled so this crate needs no `serde_json` dependency for four
/// lines of output (`serde_json` is only a dev-dependency here).
pub fn encode_favorites(ids: &[String]) -> String {
    let mut out = String::with_capacity(2 + ids.iter().map(String::len).sum::<usize>() + ids.len());
    out.push('[');
    for (index, id) in ids.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('"');
        for ch in id.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    out.push(']');
    out
}

/// Parses a JSON string array of favorite ids.
///
/// Lenient on purpose: a corrupt/partial file yields the ids it can read
/// instead of failing the launcher, and dedup/cap/trim happen in
/// [`FavoriteManager::from_ids`].
pub fn parse_favorites(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut chars = text.chars().peekable();
    while chars.next().is_some_and(|c| c != '[') {}
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ',') {
            chars.next();
        }
        match chars.next() {
            Some('"') => {}
            _ => break,
        }
        let mut id = String::new();
        let mut closed = false;
        while let Some(c) = chars.next() {
            match c {
                '"' => {
                    closed = true;
                    break;
                }
                '\\' => match chars.next() {
                    Some('n') => id.push('\n'),
                    Some('r') => id.push('\r'),
                    Some('t') => id.push('\t'),
                    Some('u') => {
                        let hex: String = chars.by_ref().take(4).collect();
                        if let Some(ch) =
                            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                        {
                            id.push(ch);
                        }
                    }
                    Some(other) => id.push(other),
                    None => break,
                },
                c => id.push(c),
            }
        }
        if !closed {
            break;
        }
        ids.push(id);
    }
    ids
}

/// Ordered favorite ids, for the compact favorites strip (SRCH-04).
pub fn favorite_ids() -> Vec<String> {
    favorites()
        .lock()
        .expect("favorites lock poisoned")
        .export_ids()
}

/// A catalog item by stable id, for shell-side lookups (alias badges,
/// action panels, strip titles) without ranking anything.
pub fn catalog_item_by_id(id: &str) -> Option<SearchItem> {
    catalog_arc().iter().find(|item| item.id == id).cloned()
}

/// The alias badge text for a row: the display alias the whole query
/// matched exactly (SRCH-06), or `None` when the query is not an alias
/// hit. Rows that matched by title/keywords show no badge — the tag
/// promises an exact alias, like Raycast.
pub fn alias_badge(id: &str, query: &str) -> Option<String> {
    let item = catalog_item_by_id(id)?;
    matched_alias(&item, query).map(str::to_owned)
}

/// [`ItemKind`] for a stored row tag, when the row did not come from the
/// unified catalog (fixture rows in legacy labs) and the shell still
/// needs a kind — e.g. to build [`zug_search::actions::actions_for_item`]
/// panels. Unknown tags collapse to `Command`, like [`section_for_tag`].
pub fn kind_for_tag(tag: &str) -> ItemKind {
    match tag {
        "Application" | "Applications" | "apps" => ItemKind::App,
        "Windows Settings" | "setting" => ItemKind::Setting,
        "File" | "files" => ItemKind::File,
        "Folder" | "folders" => ItemKind::Folder,
        "Calculator" => ItemKind::Calculator,
        _ => ItemKind::Command,
    }
}

/// Extended calculator-query detection (CALC-01..04).
///
/// On top of `zug-search`'s own [`zug_search::is_calculator_query`],
/// currency queries (`zug_calc::is_currency_query`: `$`/`€`/`£`/`¥`
/// amounts, `won`/`zl`/`pln` and friends) and datetime queries
/// (`zug_calc::is_datetime_query`: `5pm`/`time in …`/`days until …`)
/// count, as do bare symbol/alias amounts with a digit. The wikitext
/// here stays local because `crates/zug-search/**` is outside this
/// task's owned paths; the branch in [`evaluate_for`] additionally
/// gates on the engine accepting the query, so a detector hit the
/// engine cannot evaluate (e.g. an unresolvable zone) still searches.
pub fn is_calculator_query(query: &str) -> bool {
    zug_search::is_calculator_query(query)
        || zug_calc::is_currency_query(query)
        || zug_calc::is_datetime_query(query)
        || zug_calc::travel::is_travel_query(query)
        || has_amount_currency_signal(query)
}

/// Bare symbol amounts (`$100`) and `won`/`zl`-style alias amounts
/// (`100 zl …`) that `zug_calc`'s parser wants a target currency too
/// early for: a currency symbol or a currency alias next to a digit
/// always means math, never an app name.
fn has_amount_currency_signal(query: &str) -> bool {
    if !query.chars().any(|ch| ch.is_ascii_digit()) {
        return false;
    }
    if query.contains(['$', '€', '£', '¥']) {
        return true;
    }
    query.split_whitespace().any(|token| {
        matches!(
            token
                .trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase()
                .as_str(),
            "won" | "wons" | "zl" | "zloty" | "zlotys" | "pln" | "krw"
        )
    })
}

/// The single calculator row for calculator queries, mirroring
/// `zug-search`'s own calculator row shape (id `__zug_calculator`,
/// title = the query, subtitle `Calculator`, Tier 0, total 1.50 before
/// the display clamp) so the snapshot keeps the query as `top` and the
/// count at one. The live [`zug_calc::CalcCard`] (answer + hints) is
/// re-derived by `LauncherView` from the same query via
/// `CalResult::to_card`, so this row only has to route the query.
fn calculator_search_results(query: &str) -> Option<SearchResults> {
    if !is_calculator_query(query) {
        return None;
    }
    // Gate on the engine accepting the query: an unresolvable zone or a
    // bad amount stays a normal search instead of a broken card.
    let result = zug_calc::Calculator::new().evaluate(query).ok()?;
    let _card = result.to_card();
    let item = SearchItem::new(
        "__zug_calculator",
        query.trim().to_owned(),
        ItemKind::Calculator,
    )
    .subtitle("Calculator")
    .frecency(1.0)
    .popularity_prior(0.10);
    let scored = ScoredItem {
        item,
        breakdown: zug_search::ScoreBreakdown {
            total: 1.50,
            tier: 0,
            match_score: 0.90,
            field: zug_search::FieldKind::Title,
            field_weight: zug_search::FieldKind::Title.weight(),
            position_bonus: 0.25,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty: 0.0,
            frecency: 0.35,
            query_learning: 0.0,
            type_prior: ItemKind::Calculator.type_prior(),
            popularity_prior: 0.10,
            vendor_penalty: 0.0,
            sensitivity_min: zug_search::Sensitivity::Medium.min_score(),
        },
    };
    let row = stored_row(&scored);
    Some(SearchResults {
        sections: vec![Section {
            id: "calculator".to_owned(),
            title: "Calculator".to_owned(),
        }],
        rows: vec![row],
    })
}

/// Surfaces pinned favorites that ranked below the display budget
/// (SRCH-04): a favorite always pins to the top of the list on an
/// empty query, and on a non-empty query whenever it matches — even
/// when its rank falls under `MAX_DISPLAY_ROWS`, where the plain
/// truncation would have dropped it. The injected row is scored by
/// ranking the single catalog item, so it stays on its own
/// frecency/query signals (the split preserves manager order anyway).
fn with_favorites_injected(
    mut ranked: Vec<ScoredItem>,
    catalog: &[SearchItem],
    query: &str,
    favorite_ids: &[String],
) -> Vec<ScoredItem> {
    for id in favorite_ids {
        if ranked.iter().any(|scored| &scored.item.id == id) {
            continue;
        }
        let Some(item) = catalog.iter().find(|item| &item.id == id) else {
            continue;
        };
        if let Some(scored) = rank(query, std::slice::from_ref(item)).into_iter().next() {
            ranked.push(scored);
        }
    }
    ranked
}

/// Section header for a row tag as stored in the snapshot.
///
/// New tags come from [`zug_search::ItemKind::type_tag`]; the legacy
/// 6-fixture tags (`display`, `apps`, `ai`, …) collapse to `Commands`,
/// which is also the single-section title dumps already carry.
pub fn section_for_tag(tag: &str) -> (&'static str, &'static str) {
    match tag {
        "Application" | "Applications" | "apps" => ("applications", "Applications"),
        "Command" | "Commands" | "display" | "clipboard" | "ai" | "settings" => {
            ("commands", "Commands")
        }
        "Windows Settings" | "setting" => ("windows-settings", "Windows Settings"),
        "File" | "files" => ("files", "Files"),
        "Folder" | "folders" => ("folders", "Folders"),
        "Calculator" => ("calculator", "Calculator"),
        _ => ("commands", "Commands"),
    }
}

/// Standalone shell snapshot for the non-lab window: empty query over
/// the unified catalog, always visible.
pub fn standalone_snapshot() -> StateSnapshot {
    let evaluated = evaluate("");
    StateSnapshot {
        visible: true,
        query: String::new(),
        selection: 0,
        view: "launcher".to_owned(),
        actions_open: false,
        sections: evaluated.sections,
        rows: evaluated.rows,
        toasts: Vec::new(),
        events: Vec::new(),
        idle: true,
    }
}

fn catalog_item(item: &FixtureItem) -> SearchItem {
    let kind = match item.kind {
        FixtureKind::App => ItemKind::App,
        FixtureKind::Command => ItemKind::Command,
        FixtureKind::Setting => ItemKind::Setting,
    };
    let mut search = SearchItem::new(item.id.clone(), item.title.clone(), kind)
        .subtitle(item.subtitle.clone())
        .keywords(item.keywords.clone())
        .aliases(item.aliases.clone())
        .frecency(item.frecency)
        .popularity_prior(item.popularity_prior);
    if let Some(exe) = &item.exe {
        search = search.exe(exe.clone());
    }
    search
}

fn builtin_command(
    id: &str,
    title: &str,
    subtitle: &str,
    keywords: &[&str],
    frecency: f32,
) -> SearchItem {
    SearchItem::new(id, title, ItemKind::Command)
        .subtitle(subtitle)
        .keywords(keywords.iter().map(|keyword| (*keyword).to_owned()))
        .frecency(frecency)
        .popularity_prior(0.05)
}

fn stored_row(scored: &zug_search::ScoredItem) -> Row {
    let item = &scored.item;
    Row {
        id: item.id.clone(),
        title: item.title.clone(),
        subtitle: item.subtitle.clone(),
        tag: item.kind.type_tag().to_owned(),
        score: ScoreBreakdown {
            total: scored.breakdown.total.clamp(0.0, 1.0),
            match_score: scored.breakdown.match_score.clamp(0.0, 1.0),
            frecency: f64::from(item.frecency),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard};

    use super::*;

    /// Serialises the tests that pin favorites.
    ///
    /// The favorite manager is process-wide and [`evaluate`] splits a
    /// non-empty manager into a leading `Favorites` section, so a pin in one
    /// test would otherwise reorder another test's sections (the `hdr` test
    /// asserts `Commands` comes first while the favorites test pins
    /// `toggle-hdr`).
    static FAVORITES_MUTEX: Mutex<()> = Mutex::new(());

    fn pin_lock() -> MutexGuard<'static, ()> {
        FAVORITES_MUTEX
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn catalog_carries_the_root_shell_built_ins() {
        let catalog = search_catalog();
        for title in [
            "Toggle HDR",
            "Search Files",
            "Quick AI",
            "Clipboard History",
            "Open Settings",
            "Visual Studio Code",
            "Arc",
        ] {
            assert!(
                catalog.iter().any(|item| item.title == title),
                "catalog missing {title:?}"
            );
        }
        assert!(catalog.len() > 300, "fixture PC plus built-ins");
        for item in &catalog {
            assert!(!item.title.is_empty() && !item.id.is_empty(), "{item:?}");
            assert_eq!(
                item.kind.type_tag(),
                match item.kind {
                    ItemKind::App => "Application",
                    ItemKind::Command => "Command",
                    ItemKind::Setting => "Windows Settings",
                    ItemKind::File => "File",
                    ItemKind::Folder => "Folder",
                    ItemKind::Calculator => "Calculator",
                }
            );
        }
    }

    #[test]
    fn hdr_ranks_toggle_hdr_first_with_section_tags() {
        let _pins = pin_lock();
        let evaluated = evaluate("hdr");
        assert_eq!(
            evaluated.rows.first().map(|row| row.title.as_str()),
            Some("Toggle HDR")
        );
        assert!(evaluated.rows.iter().any(|row| row.title == "HDR Settings"));
        assert_eq!(
            evaluated.sections.first().map(|s| s.title.as_str()),
            Some("Commands")
        );
        assert_eq!(evaluated.rows[0].tag, "Command");
        for row in &evaluated.rows {
            assert!(row.score.total > 0.0, "{row:?}");
            assert!((0.0..=1.0).contains(&row.score.total), "{row:?}");
        }
        assert!(evaluated.rows.len() <= MAX_DISPLAY_ROWS);
    }

    #[test]
    fn acronym_and_empty_queries_stay_grouped_and_live() {
        let evaluated = evaluate("vsc");
        assert_eq!(
            evaluated.rows.first().map(|row| row.title.as_str()),
            Some("Visual Studio Code")
        );
        assert_eq!(evaluated.rows[0].tag, "Application");
        let empty = evaluate("");
        assert!(!empty.rows.is_empty() && !empty.sections.is_empty());
        assert!(empty.rows.len() <= MAX_DISPLAY_ROWS);
    }

    #[test]
    fn section_for_tag_covers_new_and_legacy_tags() {
        assert_eq!(section_for_tag("Application").1, "Applications");
        assert_eq!(section_for_tag("Windows Settings").1, "Windows Settings");
        assert_eq!(section_for_tag("display").1, "Commands");
        assert_eq!(section_for_tag("apps").1, "Applications");
    }

    #[test]
    fn extended_calculator_detection_covers_won_zl_symbols_and_datetimes() {
        for query in [
            "52% of 900",
            "5 km to miles",
            "100 won in eur",
            "100 zl in eur",
            "$100 in eur",
            "€50 in usd",
            "5pm ldn in sf",
            "time in tokyo",
            "days until 25 dec",
        ] {
            assert!(is_calculator_query(query), "{query:?} should be calculator");
        }
        for query in ["hdr", "vsc settings", "", "toggle hdr"] {
            assert!(!is_calculator_query(query), "{query:?} should stay search");
        }
    }

    #[test]
    fn calculator_queries_short_circuit_to_one_query_titled_row() {
        for query in [
            "52% of 900",
            "100 won in eur",
            "$100 in eur",
            "5pm ldn in sf",
            "time in tokyo",
            "days until 25 dec",
        ] {
            let evaluated = evaluate(query);
            assert_eq!(evaluated.rows.len(), 1, "{query:?}");
            let row = &evaluated.rows[0];
            assert_eq!(row.id, "__zug_calculator", "{query:?}");
            assert_eq!(row.title, query, "{query:?}");
            assert_eq!(row.subtitle, "Calculator", "{query:?}");
            assert_eq!(row.tag, "Calculator", "{query:?}");
            assert_eq!(row.score.total, 1.0, "{query:?}");
            assert_eq!(row.score.match_score, 0.90, "{query:?}");
            assert_eq!(
                evaluated.sections.first().map(|s| s.id.as_str()),
                Some("calculator")
            );
        }
    }

    #[test]
    fn calculator_card_matches_the_evaluator_row() {
        // The view renders the live card from the same query; its answer
        // is the engine's, and the engine must agree with the row.
        let evaluated = evaluate("100 won in eur");
        assert_eq!(evaluated.rows[0].tag, "Calculator");
        let card = zug_calc::Calculator::new()
            .evaluate("100 won in eur")
            .expect("currency evaluates")
            .to_card();
        assert_eq!(card.query, "100 won in eur");
        assert_eq!(card.enter_hint, "Enter to copy");
        assert_eq!(card.ctrl_enter_hint, "Ctrl+Enter to paste");
        assert_eq!(card.tag, "Calculator");
    }

    #[test]
    fn alias_badge_names_exact_alias_hits_only() {
        assert_eq!(alias_badge("vscode", "vsc").as_deref(), Some("vsc"));
        assert_eq!(alias_badge("vscode", "visual"), None);
        assert_eq!(alias_badge("no-such-row", "vsc"), None);
    }

    #[test]
    fn kind_for_tag_covers_stored_tags() {
        assert_eq!(kind_for_tag("Application"), ItemKind::App);
        assert_eq!(kind_for_tag("Command"), ItemKind::Command);
        assert_eq!(kind_for_tag("Windows Settings"), ItemKind::Setting);
        assert_eq!(kind_for_tag("File"), ItemKind::File);
        assert_eq!(kind_for_tag("Folder"), ItemKind::Folder);
        assert_eq!(kind_for_tag("Calculator"), ItemKind::Calculator);
        assert_eq!(kind_for_tag("settings"), ItemKind::Command);
    }

    #[test]
    fn favorites_json_round_trips_without_serde() {
        let ids = vec![
            "arc".to_owned(),
            "quick-ai".to_owned(),
            "settings:about".to_owned(),
            "quote\"and\\slash".to_owned(),
            "tab\tnewline\n".to_owned(),
        ];
        let encoded = encode_favorites(&ids);
        assert!(encoded.starts_with('[') && encoded.ends_with(']'));
        assert_eq!(parse_favorites(&encoded), ids);
        // Empty and malformed files degrade to what can be read.
        assert!(parse_favorites("").is_empty());
        assert!(parse_favorites("not json").is_empty());
        assert_eq!(
            parse_favorites("[\n  \"arc\",\n  \"arc\",\n  \"quick-ai\"\n]"),
            vec!["arc".to_owned(), "arc".to_owned(), "quick-ai".to_owned()]
        );
        assert!(parse_favorites("[\"truncated").is_empty());
        // The manager dedupes, trims and caps on load.
        let loaded = FavoriteManager::from_ids(parse_favorites("[\" arc \",\"arc\",\"\"]"));
        assert_eq!(loaded.ids(), ["arc"]);
        // Test runs never touch the user's real favorites file.
        assert!(
            favorites_write_path().is_none(),
            "unit tests must not persist favorites"
        );
    }

    #[test]
    fn favorites_split_out_front_after_toggle() {
        let _pins = pin_lock();
        // The process-wide manager is shared, so this test pins and then
        // unpins within itself; nothing else may observe the pin. It uses
        // `arc` — no other test queries `arc`, and `hdr` never ranks it,
        // so a concurrent `hdr` evaluation is unaffected. The one pin that
        // *can* reorder another test (`toggle-hdr`, below) is why both
        // tests hold `FAVORITES_MUTEX`.
        let manager = favorites();
        let had = manager
            .lock()
            .expect("favorites lock poisoned")
            .contains("arc");
        assert!(!had, "test isolation: arc must start unpinned");
        assert!(toggle_favorite("arc"));
        let evaluated = evaluate("arc");
        assert_eq!(
            evaluated.sections.first().map(|s| s.id.as_str()),
            Some("favorites")
        );
        assert_eq!(
            evaluated.sections.first().map(|s| s.title.as_str()),
            Some("Favorites")
        );
        assert_eq!(
            evaluated.rows.first().map(|row| row.title.as_str()),
            Some("Arc")
        );
        assert_eq!(evaluated.rows[0].tag, "Application");
        assert_eq!(favorite_ids(), vec!["arc".to_owned()]);
        // Non-matching favorites stay out of non-empty queries.
        let other = evaluate("vsc");
        assert!(other.sections.iter().all(|s| s.id != "favorites"));
        // On the empty query the pin still surfaces even though the
        // regular empty-query recents do not rank it.
        let empty = evaluate("");
        assert_eq!(
            empty.sections.first().map(|s| s.id.as_str()),
            Some("favorites")
        );
        assert_eq!(empty.rows.first().map(|row| row.id.as_str()), Some("arc"));
        assert!(!toggle_favorite("arc"));
        assert!(favorite_ids().is_empty());
        // A favorite ranked below the 6-row display budget (toggle-hdr is
        // not among the empty-query recents) still pins to the top.
        assert!(toggle_favorite("toggle-hdr"));
        let empty = evaluate("");
        assert_eq!(
            empty.sections.first().map(|s| s.id.as_str()),
            Some("favorites")
        );
        assert_eq!(
            empty.rows.first().map(|row| row.id.as_str()),
            Some("toggle-hdr")
        );
        assert!(!toggle_favorite("toggle-hdr"));
        assert!(favorite_ids().is_empty());
    }

    #[test]
    fn hdr_and_empty_queries_are_not_calculator() {
        assert!(evaluate("hdr")
            .rows
            .iter()
            .all(|row| row.tag != "Calculator"));
        let empty = evaluate("");
        assert!(empty.rows.iter().all(|row| row.tag != "Calculator"));
    }
}
