//! Live desktop catalog for non-lab standalone mode (DESK-01).
//!
//! [`DesktopCatalog`] is the desktop backend's unified row list: real
//! installed apps, system commands, window-management commands,
//! quicklinks and built-ins merged into one item slice for
//! [`crate::search::evaluate_for`] ranking. It is deliberately
//! separate from [`crate::search::search_catalog`]: the lab/fixture
//! catalog stays exactly as the SRCH/CALC/CORE scenarios pin it —
//! this module only *reads* the shared evaluators and crates, and
//! the unit tests below prove the ranking and lookups without
//! mutating anything in [`crate::search`].
//!
//! The `DesktopCatalog::build` constructor performs the live
//! discovery (Start Menu + UWP apps, system and window commands,
//! presets + user quicklinks, built-ins and Settings page links).
//! `build` is safe in tests and
//! lab: `zug_apps::index::discover` is dry-run gated, so under
//! `ZUG_DRY_RUN=1` / lab it returns no apps instead of scanning the
//! host. Tests that need determinism on any host use
//! [`DesktopCatalog::assemble`] (crate-internal) or
//! [`DesktopCatalog::empty_catalog_for_test`].
//!
//! Deduplication is by `SearchItem.id`, first wins, in catalog
//! order (apps → system commands → window commands → quicklinks →
//! built-ins → Settings page links), with one exception: quicklink
//! ids are name slugs (`quicklink:<slug>`), so a user quicklink with
//! the same name as a preset replaces the preset (user wins).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use zug_apps::index::{discover, App};
use zug_lab::state::{
    Row as LabRow, ScoreBreakdown as LabScore, SearchResults, Section as LabSection,
};
use zug_links::{preset_quicklinks, ExtendedQuicklink};
use zug_search::{
    group_into_sections, rank, split_favorites, ItemKind, PreparedCatalog, ScoredItem, SearchItem,
    Store,
};
use zug_sys::catalog::{catalog as sys_catalog, search_item as sys_search_item, SystemCommand};
use zug_wm::{all_wm_commands, WmCommand};

/// Rows the desktop window can show. The 474 px window paints 8 at a
/// time; the rest are reached by scrolling, so a deep match (or a large
/// learned-frecency tail) is never silently dropped. The lab budget
/// (`MAX_DISPLAY_ROWS`, 6) stays untouched so lab/search tests remain
/// identical.
pub const DESKTOP_DISPLAY_ROWS: usize = 30;

/// Persistent learned-signal store for the desktop ranker.
///
/// Opened lazily on the first evaluation or launch: `%LOCALAPPDATA%\Zug\
/// search.db` in live desktop mode, an in-memory store under dry-run/lab
/// (which never writes host state) and as the fallback when the file
/// cannot be opened. The ranker reads it through
/// [`PreparedCatalog::rank_with_store`]; [`record_desktop_pick`] writes
/// launches back so frecency and per-query picks teach the list.
///
/// Unit tests never share this store: it is process-wide and would make
/// empty-query order depend on which other test launched a row. The
/// learning path is covered by ranking through [`desktop_evaluate_with`]
/// with a local in-memory store.
static DESKTOP_STORE: OnceLock<Option<Store>> = OnceLock::new();

fn desktop_store() -> Option<&'static Store> {
    if cfg!(test) {
        return None;
    }
    DESKTOP_STORE
        .get_or_init(|| {
            if zug_platform::dry_run_enabled() {
                return Store::open_in_memory().ok();
            }
            open_desktop_store().or_else(|| Store::open_in_memory().ok())
        })
        .as_ref()
}

fn open_desktop_store() -> Option<Store> {
    let path = desktop_store_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    match Store::open_on_disk(&path) {
        Ok(store) => Some(store),
        Err(err) => {
            // No path: the store lives under the user's profile, and
            // `err` alone says enough to debug a missing database.
            tracing::warn!("search store unavailable: {err}; using in-memory");
            None
        }
    }
}

/// `%LOCALAPPDATA%\Zug\search.db` — the desktop learned-signal store.
pub(crate) fn desktop_store_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())?;
    Some(PathBuf::from(local).join("Zug").join("search.db"))
}

/// Records a launched row under the query that found it.
///
/// One frecency use plus one query pick per prefix, exactly as the lab
/// ranker expects, so launching an item teaches the next ranking. Never
/// panics: a store error only loses the signal.
pub fn record_desktop_pick(query: &str, item_id: &str) {
    let Some(store) = desktop_store() else {
        return;
    };
    if item_id.trim().is_empty() {
        return;
    }
    if let Err(err) = store.record_pick(query, item_id, now_unix_secs()) {
        tracing::warn!("desktop pick was not recorded: {err}");
    }
}

/// UNIX epoch seconds (learned-frecency decay clock).
pub(crate) fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// UNIX epoch milliseconds (quicklink `{date}`/`{time}` templates).
pub(crate) fn now_unix_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Unified live row list plus the launch maps the executor needs.
#[derive(Clone, Debug)]
pub struct DesktopCatalog {
    search: PreparedCatalog,
    apps: HashMap<String, App>,
    system_commands: HashMap<String, SystemCommand>,
    wm_commands: HashMap<String, WmCommand>,
    quicklinks: HashMap<String, ExtendedQuicklink>,
}

impl DesktopCatalog {
    /// Builds the live desktop catalog (non-lab standalone mode).
    ///
    /// * apps via `zug_apps::index::discover(&[], true)` (Start Menu,
    ///   UWP store apps and PATH);
    /// * every system command from `zug_sys::catalog::catalog()`;
    /// * every window command from `zug_wm::all_wm_commands()`;
    /// * preset quicklinks plus the user's `quicklinks.toml` entries;
    /// * built-ins (`open-settings`, `toggle-game-mode`,
    ///   `clipboard-history`, `quick-ai`, `search-files`,
    ///   `check-updates`, `quit-zug` and the AI / tool / media sub-view
    ///   rows — see [`builtin_items`]);
    /// * Settings page deep links (`settings:<page>`);
    /// * every installed extension command and Script Command
    ///   (`ext:<extension>:<command>`, `script:<slug>`), appended last
    ///   through [`DesktopCatalog::with_extension_items`].
    pub fn build(configured_quicklinks: &[zug_config::Quicklink]) -> Self {
        let apps = discover(&[], true);
        let system_commands = sys_catalog();
        let wm_commands = all_wm_commands();
        let mut quicklinks = preset_quicklinks();
        for entry in configured_quicklinks {
            quicklinks.push(ExtendedQuicklink::from_config(entry));
        }
        let builtins = builtin_items();
        let mut settings_pages: Vec<SearchItem> = crate::settings::settings_search_items()
            .into_iter()
            .filter(|item| item.id.starts_with("settings:") && !item.id.contains('/'))
            .collect();
        // WINT-01: include the curated Windows Settings + Control Panel catalog
        // (`win-setting:<slug>`, ItemKind::Setting, popularity_prior 0.02 so it
        // never crowds empty-query top rows).
        settings_pages.extend(zug_win::settings::search_items());
        // EXT-01: installed extensions and Script Commands are discovered
        // folders, not part of the app/system/window catalogs, so their rows
        // are merged after assembly. `from_env()` resolves the real config
        // dir (or the lab instance's) and never writes to the host.
        let extensions = crate::ext_runtime::ExtensionsHost::from_env();
        let extension_items = extensions.search_items();
        if !extension_items.is_empty() {
            tracing::debug!(
                extensions = extensions.catalog().extensions().len(),
                scripts = extensions.catalog().scripts().len(),
                "extension rows joined the desktop catalog"
            );
        }
        Self::assemble(
            apps,
            system_commands,
            wm_commands,
            quicklinks,
            builtins,
            settings_pages,
        )
        .with_extension_items(extension_items)
    }

    /// Appends `ext:` / `script:` rows discovered by
    /// [`crate::ext_runtime::ExtensionsHost`].
    ///
    /// Extension and Script Command rows are discovered from disk rather than
    /// from the app/system/window catalogs, so they are merged after
    /// [`Self::assemble`]. Ids already present win (first wins, exactly like
    /// `assemble`), so a re-discovery — or a shell that mounts its own host —
    /// can never double a row. The prepared field index is rebuilt only when
    /// something was actually added (startup cost, never per keystroke).
    pub fn with_extension_items(mut self, items: impl IntoIterator<Item = SearchItem>) -> Self {
        let mut all = self.search.items().to_vec();
        let mut seen: HashSet<String> = all.iter().map(|item| item.id.clone()).collect();
        let mut added = 0usize;
        for item in items {
            if seen.insert(item.id.clone()) {
                all.push(item);
                added += 1;
            }
        }
        if added > 0 {
            self.search = PreparedCatalog::new(all);
        }
        self
    }

    /// The unified rankable items, in catalog order.
    pub fn items(&self) -> &[SearchItem] {
        self.search.items()
    }

    /// Evaluator for [`zug_lab::state::SearchEvaluator`] consumers.
    ///
    /// Ranks `query` over [`Self::items`] with the desktop learned-signal
    /// store and the shared favorites/recent logic, truncating to
    /// [`DESKTOP_DISPLAY_ROWS`] (30) instead of the lab `MAX_DISPLAY_ROWS`
    /// (6) so scrollable desktop lists can reach deep matches. This never
    /// mutates [`crate::search`]'s process-wide catalog.
    pub fn evaluator(catalog: Arc<Self>) -> zug_lab::state::SearchEvaluator {
        Arc::new(move |query: &str| desktop_evaluate(&catalog.search, query))
    }

    /// The discovered app behind a `SearchItem` id, if any.
    pub fn app_by_id(&self, id: &str) -> Option<&App> {
        self.apps.get(id)
    }

    /// The system command behind a `SearchItem` id, if any.
    pub fn system_command_by_id(&self, id: &str) -> Option<SystemCommand> {
        self.system_commands.get(id).copied()
    }

    /// The window-management command behind a `SearchItem` id, if any.
    pub fn wm_command_by_id(&self, id: &str) -> Option<WmCommand> {
        self.wm_commands.get(id).copied()
    }

    /// The quicklink behind a `SearchItem` id (`quicklink:<slug>`), if any.
    pub fn quicklink_by_id(&self, id: &str) -> Option<&ExtendedQuicklink> {
        self.quicklinks.get(id)
    }

    /// An empty catalog for unit tests (no items, no maps).
    pub fn empty_catalog_for_test() -> Self {
        Self::assemble(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
    }

    /// Assembles a catalog from parts, deduplicating by item id.
    ///
    /// Shared by [`Self::build`], [`Self::empty_catalog_for_test`]
    /// and the unit tests in this crate (which inject synthetic
    /// parts instead of touching the host). Order is apps →
    /// system → window → quicklinks → built-ins → Settings pages;
    /// first id wins except that a later quicklink replaces an
    /// earlier one with the same name slug (user wins over preset).
    pub(crate) fn assemble(
        apps: Vec<App>,
        system_commands: Vec<SystemCommand>,
        wm_commands: Vec<WmCommand>,
        quicklinks: Vec<ExtendedQuicklink>,
        builtins: Vec<SearchItem>,
        settings_pages: Vec<SearchItem>,
    ) -> Self {
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut apps_map = HashMap::new();
        let mut system_map = HashMap::new();
        let mut wm_map = HashMap::new();
        let mut quicklink_map = HashMap::new();
        for app in apps {
            // DESK-03: real discovered apps sit above repetitive
            // volume/media commands on an empty query (those are
            // lowered below), but under the boosted built-ins.
            let mut item = app.search_item();
            item.frecency = 0.45;
            item.popularity_prior = 0.04;
            if seen.insert(item.id.clone()) {
                apps_map.insert(item.id.clone(), app);
                items.push(item);
            }
        }
        for command in system_commands {
            let mut item = sys_search_item(command);
            // DESK-03: keep repetitive volume/media commands off the
            // empty-query top-8 — built-ins + real apps take the room.
            if is_volume_or_media(command) {
                item.frecency = 0.05;
                item.popularity_prior = 0.01;
            }
            if seen.insert(item.id.clone()) {
                system_map.insert(item.id.clone(), command);
                items.push(item);
            }
        }
        for command in wm_commands {
            let item = wm_search_item(command);
            if seen.insert(item.id.clone()) {
                wm_map.insert(item.id.clone(), command);
                items.push(item);
            }
        }
        // Quicklinks overwrite on slug collision so user entries beat
        // presets with the same name (otherwise first wins). Only an
        // earlier quicklink can be overwritten: the `quicklink:` prefix
        // cannot collide with app/system/window ids, so any other
        // collision keeps the first row (invariant: maps match items).
        for quicklink in quicklinks {
            let id = quicklink_id(&quicklink.name);
            if let Some(existing) = quicklink_map.get_mut(&id) {
                let item = quicklink_search_item(&quicklink, &id);
                if let Some(row) = items.iter_mut().find(|row| row.id == id) {
                    *row = item;
                }
                *existing = quicklink;
            } else if seen.insert(id.clone()) {
                let item = quicklink_search_item(&quicklink, &id);
                quicklink_map.insert(id, quicklink);
                items.push(item);
            }
        }
        for item in builtins {
            if seen.insert(item.id.clone()) {
                items.push(item);
            }
        }
        for item in settings_pages {
            if seen.insert(item.id.clone()) {
                items.push(item);
            }
        }
        Self {
            search: PreparedCatalog::new(items),
            apps: apps_map,
            system_commands: system_map,
            wm_commands: wm_map,
            quicklinks: quicklink_map,
        }
    }
}

/// Stable quicklink id for a quicklink name: `quicklink:<slug>` where
/// the slug lowercases and maps every run of non-alphanumerics to one
/// `-`. Blank names slug to `quicklink:untitled`.
pub(crate) fn quicklink_id(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "untitled" } else { slug };
    format!("quicklink:{slug}")
}

/// Whether a system command is a repetitive volume/media adjustment.
///
/// DESK-03: these carry the highest raw frecencies in `zug-sys`
/// (volume-up/down at 0.70), which would crowd the empty-query top-8.
/// The desktop catalog lowers them so built-ins + real apps take the
/// room; the lab catalog (`zug-sys` direct) is untouched.
fn is_volume_or_media(command: SystemCommand) -> bool {
    matches!(
        command,
        SystemCommand::VolumeUp
            | SystemCommand::VolumeDown
            | SystemCommand::SetVolume0
            | SystemCommand::SetVolume25
            | SystemCommand::SetVolume50
            | SystemCommand::SetVolume75
            | SystemCommand::SetVolume100
            | SystemCommand::MuteVolume
            | SystemCommand::UnmuteVolume
            | SystemCommand::PlayOrPauseMedia
            | SystemCommand::NextTrack
            | SystemCommand::PreviousTrack
            | SystemCommand::SeekForward
            | SystemCommand::SeekBackward
    )
}

/// Desktop evaluation: the shared ranking with the
/// [`DESKTOP_DISPLAY_ROWS`] budget instead of the lab 6, plus the
/// persistent learned-signal store (frecency + query picks).
///
/// Calculator queries delegate (single row, budget-independent).
/// Otherwise the prepared catalog ranks with the top-k budget and the
/// learned signals in one call, then the shared favorites inject + split
/// runs exactly as in `search::evaluate_for`, with
/// `room = 30 - favorites`. A non-empty query that matches nothing gets
/// the launchable web-search rows (SRCH-09, [`WEB_FALLBACKS`]); the
/// `Ask AI` / `Search Files` / path-search kinds still need their dispatch
/// in `desktop_exec`, so they are not surfaced yet (no dead rows).
fn desktop_evaluate(catalog: &PreparedCatalog, query: &str) -> SearchResults {
    desktop_evaluate_with(catalog, query, desktop_store())
}

/// [`desktop_evaluate`] with an explicit learned-signal store.
///
/// Split out so the learning path is unit-testable against a local store
/// without touching the process-wide one.
fn desktop_evaluate_with(
    catalog: &PreparedCatalog,
    query: &str,
    store: Option<&Store>,
) -> SearchResults {
    if crate::search::is_calculator_query(query) {
        return crate::search::evaluate_for(catalog.items(), query);
    }
    // Snapshot the short favorites list before ranking so input never holds
    // the shared favorites lock across matching and sorting.
    let favorites = crate::search::favorite_ids();
    let budget = DESKTOP_DISPLAY_ROWS + favorites.len();
    // Track 2 hot path: `rank_with_store` reuses the catalog's prepared
    // field index and passes the top-k budget into the ranker, so a
    // keystroke neither rebuilds the normalized fields nor sorts the whole
    // catalog (the old `rank_with(... None, usize::MAX) + take(budget)` did
    // both on every key). `catalog.rank` is the same call without a store.
    let ranked = match store {
        Some(store) => catalog.rank_with_store(query, budget, store, now_unix_secs()),
        None => catalog.rank(query, budget),
    };
    let mut sections = Vec::new();
    let (favorite_rows, rest) = if favorites.is_empty() {
        (Vec::new(), ranked)
    } else {
        let ranked = desktop_favorites_injected(ranked, catalog.items(), query, &favorites);
        split_favorites(ranked, &favorites)
    };
    let room = DESKTOP_DISPLAY_ROWS.saturating_sub(favorite_rows.len());
    if !favorite_rows.is_empty() {
        sections.push(zug_search::SearchSection {
            id: "favorites".to_owned(),
            title: "Favorites".to_owned(),
            rows: favorite_rows,
        });
    }
    sections.extend(group_into_sections(rest.into_iter().take(room).collect()));
    let mut results = SearchResults {
        sections: Vec::with_capacity(sections.len()),
        rows: Vec::with_capacity(DESKTOP_DISPLAY_ROWS),
    };
    for section in sections {
        results.sections.push(LabSection {
            id: section.id,
            title: section.title,
        });
        results
            .rows
            .extend(section.rows.into_iter().map(desktop_stored_row));
    }
    // SRCH-09: a typed query the catalog cannot answer offers the web
    // search engines it actually carries (see [`WEB_FALLBACKS`]), so a
    // dead-end query still has somewhere to go. This runs only when
    // nothing matched, so it can never displace or reorder a real hit, and
    // a blank query keeps the recents list untouched.
    if results.rows.is_empty() {
        let web = web_fallback_rows(catalog.items(), query);
        if !web.is_empty() {
            results.sections.push(LabSection {
                id: WEB_FALLBACK_SECTION_ID.to_owned(),
                title: WEB_FALLBACK_SECTION_TITLE.to_owned(),
            });
            results.rows.extend(web);
        }
    }
    results
}

/// Section id for the zero-result web-search rows.
pub const WEB_FALLBACK_SECTION_ID: &str = "fallbacks";
/// Section title for the zero-result web-search rows.
pub const WEB_FALLBACK_SECTION_TITLE: &str = "Search the web";

/// The web-search engines a zero-result query offers (SRCH-09), as
/// `(catalog id, title verb, subtitle)`.
///
/// Every id is `quicklink:<slug>` of a [`zug_links::preset_quicklinks`]
/// entry, so the row dispatches through the real quicklink launch path
/// (`{argument}` = the typed query) instead of an unwired `fallback-*`
/// stub. The verbs mirror [`zug_search::FallbackKind::title`], and a test
/// pins the Google row to that wording so the two cannot drift.
const WEB_FALLBACKS: [(&str, &str, &str); 3] = [
    (
        "quicklink:google-search",
        "Search Google for",
        "Search Google",
    ),
    (
        "quicklink:duckduckgo-search",
        "Search DuckDuckGo for",
        "Search DuckDuckGo",
    ),
    (
        "quicklink:github-search",
        "Search GitHub for",
        "Search GitHub",
    ),
];

/// Rows for the web-search engines in [`WEB_FALLBACKS`] that `items`
/// actually carries (and only for a non-blank query).
///
/// Pinned to the same flat score `zug_search::fallbacks` gives its rows
/// (total `0.10`), so a future tail-under-results wiring keeps them at the
/// bottom.
fn web_fallback_rows(items: &[SearchItem], query: &str) -> Vec<LabRow> {
    let queried = query.trim();
    if queried.is_empty() {
        return Vec::new();
    }
    WEB_FALLBACKS
        .iter()
        .filter_map(|(id, verb, subtitle)| {
            // Only offer an engine whose quicklink is really in the
            // catalog: an id the executor cannot resolve would toast
            // "unknown row id", which is worse than an empty list.
            items.iter().find(|item| item.id == *id)?;
            Some(LabRow {
                id: (*id).to_owned(),
                title: format!("{verb} {queried}"),
                subtitle: (*subtitle).to_owned(),
                tag: ItemKind::Command.type_tag().to_owned(),
                score: LabScore {
                    total: 0.10,
                    match_score: 0.10,
                    frecency: 0.0,
                },
            })
        })
        .collect()
}

/// Mirrors `search::with_favorites_injected` (crate-private there): a
/// favorite that ranked below the budget still pins to the top.
fn desktop_favorites_injected(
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

fn desktop_stored_row(scored: ScoredItem) -> LabRow {
    let item = scored.item;
    LabRow {
        id: item.id,
        title: item.title,
        subtitle: item.subtitle,
        tag: item.kind.type_tag().to_owned(),
        score: LabScore {
            total: scored.breakdown.total.clamp(0.0, 1.0),
            match_score: scored.breakdown.match_score.clamp(0.0, 1.0),
            frecency: f64::from(item.frecency),
        },
    }
}

fn wm_search_item(command: WmCommand) -> SearchItem {
    let mut keywords: Vec<String> = command
        .keywords
        .iter()
        .map(|word| (*word).to_owned())
        .collect();
    for word in wm_extra_keywords(&command) {
        if !keywords.iter().any(|existing| existing == word) {
            keywords.push((*word).to_owned());
        }
    }
    SearchItem::new(command.id, command.title, ItemKind::Command)
        .subtitle(command.subtitle)
        .keywords(keywords)
        .aliases(command.aliases.iter().map(|word| (*word).to_owned()))
        .frecency(0.45)
        .popularity_prior(0.03)
}

fn quicklink_search_item(quicklink: &ExtendedQuicklink, id: &str) -> SearchItem {
    let subtitle = if quicklink.description.is_empty() {
        "Quicklink".to_owned()
    } else {
        quicklink.description.clone()
    };
    let mut keywords = vec!["quicklink".to_owned()];
    for word in quicklink.name.split_whitespace() {
        keywords.push(word.to_ascii_lowercase());
    }
    if !quicklink.description.is_empty() {
        for word in quicklink.description.split_whitespace() {
            keywords.push(word.to_ascii_lowercase());
        }
    }
    SearchItem::new(id, quicklink.name.clone(), ItemKind::Command)
        .subtitle(subtitle)
        .keywords(keywords)
        .frecency(0.55)
        .popularity_prior(0.03)
}

/// Built-in launcher commands the desktop shell always offers.
///
/// Titles/subtitles mirror [`crate::search::search_catalog`]'s
/// built-ins for parity where the lab catalog already carries them.
/// DESK-03: core built-ins are boosted so an empty query opens with
/// a clean mix of top commands + real installed apps, like Raycast.
pub(crate) fn builtin_items() -> Vec<SearchItem> {
    vec![
        SearchItem::new("open-settings", "Open Settings", ItemKind::Command)
            .subtitle("Zug settings")
            .keywords(
                ["open settings", "settings", "preferences", "zug settings"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.85)
            .popularity_prior(0.06),
        SearchItem::new("toggle-game-mode", "Toggle Game Mode", ItemKind::Command)
            .subtitle("Pause hotkeys in games")
            .keywords(
                ["toggle", "game mode", "gaming", "pause hotkeys"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.65)
            .popularity_prior(0.05),
        SearchItem::new("clipboard-history", "Clipboard History", ItemKind::Command)
            .subtitle("Search copied items")
            .keywords(
                ["clipboard", "history", "copy", "copied"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.85)
            .popularity_prior(0.06),
        SearchItem::new("quick-ai", "Quick AI", ItemKind::Command)
            .subtitle("Ask AI about selection")
            .keywords(
                ["quick ai", "ai", "ask", "ask ai"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.85)
            .popularity_prior(0.06),
        SearchItem::new("search-files", "Search Files", ItemKind::Command)
            .subtitle("Find files by name")
            .keywords(
                [
                    "search files",
                    "find files",
                    "file search",
                    "files",
                    "file",
                    "open file",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["find a file", "open a file", "locate file"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.85)
            .popularity_prior(0.06),
        SearchItem::new("emoji-picker", "Search Emoji & Symbols", ItemKind::Command)
            .subtitle("Insert emoji and unicode symbols")
            .keywords(
                ["emoji", "symbols", "emoticons", "unicode", "kaomoji"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.75)
            .popularity_prior(0.05),
        SearchItem::new("notes", "Search Notes", ItemKind::Command)
            .subtitle("Browse and copy markdown notes")
            .keywords(
                ["notes", "markdown", "scratchpad", "memo", "todo"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.75)
            .popularity_prior(0.05),
        SearchItem::new("snippets", "Search Snippets", ItemKind::Command)
            .subtitle("Search and insert text snippets")
            .keywords(
                ["snippets", "text expansion", "templates", "macros"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.75)
            .popularity_prior(0.05),
        // AI-02: the full conversation surface behind inline Quick AI.
        SearchItem::new("ai-chat", "AI Chat", ItemKind::Command)
            .subtitle("Chat with your own AI models")
            .keywords(
                [
                    "ai chat",
                    "chat",
                    "ai",
                    "assistant",
                    "conversation",
                    "ask ai",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["open chat", "start chat", "ai conversation"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.70)
            .popularity_prior(0.05),
        // AI-03: AI Commands / Quick Fix on the current selection.
        SearchItem::new("ai-commands", "AI Commands", ItemKind::Command)
            .subtitle("Explain, fix, summarize or rewrite text")
            .keywords(
                [
                    "ai commands",
                    "ai",
                    "quick fix",
                    "fix",
                    "explain",
                    "summarize",
                    "rewrite",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["fix this", "explain this", "summarize this", "ai actions"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.66)
            .popularity_prior(0.05),
        // WINT: Translate Text (the translator sub-view).
        SearchItem::new("translator", "Translate Text", ItemKind::Command)
            .subtitle("Translate between languages")
            .keywords(
                ["translate", "translation", "translator", "language"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["translate this", "to english", "to german", "to spanish"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.60)
            .popularity_prior(0.04),
        // WINT: My Schedule / Calendar (join the next meeting).
        SearchItem::new("calendar", "My Schedule", ItemKind::Command)
            .subtitle("Join your next meeting")
            .keywords(
                [
                    "calendar",
                    "schedule",
                    "meetings",
                    "events",
                    "agenda",
                    "my schedule",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["next meeting", "join meeting", "what is next"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.64)
            .popularity_prior(0.05),
        // WINT: Focus Session (Pomodoro + app blocklist).
        SearchItem::new("focus-session", "Focus Session", ItemKind::Command)
            .subtitle("Start a Pomodoro and block distractions")
            .keywords(
                [
                    "focus",
                    "focus session",
                    "pomodoro",
                    "timer",
                    "deep work",
                    "block apps",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["start focus", "start timer", "pomodoro timer"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.58)
            .popularity_prior(0.04),
        // WINT: Dictation (speech to text).
        SearchItem::new("dictation", "Dictation", ItemKind::Command)
            .subtitle("Turn speech into text")
            .keywords(
                [
                    "dictation",
                    "dictate",
                    "speech",
                    "voice",
                    "transcribe",
                    "speech to text",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["start dictation", "voice typing", "speech to text"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.56)
            .popularity_prior(0.04),
        // WINT: browser tabs / bookmarks / history search.
        SearchItem::new(
            "browser-search",
            "Search Browser Tabs & Bookmarks",
            ItemKind::Command,
        )
        .subtitle("Jump to an open tab, bookmark or history entry")
        .keywords(
            [
                "browser",
                "tabs",
                "bookmarks",
                "history",
                "browser search",
                "chrome",
                "edge",
                "firefox",
            ]
            .iter()
            .map(|word| (*word).to_owned()),
        )
        .aliases(
            [
                "search tabs",
                "open tabs",
                "search bookmarks",
                "search history",
            ]
            .iter()
            .map(|word| (*word).to_owned()),
        )
        .frecency(0.60)
        .popularity_prior(0.04),
        // WINT: games launcher (Steam / Epic / Xbox libraries).
        SearchItem::new("games-launcher", "Search Games", ItemKind::Command)
            .subtitle("Launch a game from Steam, Epic or Xbox")
            .keywords(
                ["games", "game", "launcher", "steam", "epic", "xbox", "play"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .aliases(
                ["play a game", "launch game", "search games"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.55)
            .popularity_prior(0.04),
        // WINT: screenshots OCR search.
        SearchItem::new(
            "screenshots-search",
            "Search Screenshots",
            ItemKind::Command,
        )
        .subtitle("Find screenshots by their OCR text")
        .keywords(
            [
                "screenshots",
                "screenshot",
                "screen capture",
                "ocr",
                "images",
                "snips",
            ]
            .iter()
            .map(|word| (*word).to_owned()),
        )
        .aliases(
            [
                "find screenshot",
                "search screenshots",
                "search screen captures",
            ]
            .iter()
            .map(|word| (*word).to_owned()),
        )
        .frecency(0.54)
        .popularity_prior(0.04),
        SearchItem::new("check-updates", "Check for Updates", ItemKind::Command)
            .subtitle("Update Zug via Velopack")
            .keywords(
                ["check", "updates", "update", "velopack", "upgrade"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.65)
            .popularity_prior(0.05),
        // DESK-04B: desktop hook toggles (Start Menu / Win+V / Hyper /
        // snippets). They dispatch through `DesktopHooks` in the live
        // shell; in lab they report dry-run toasts.
        SearchItem::new(
            "toggle-start-menu",
            "Toggle Replace Start Menu",
            ItemKind::Command,
        )
        .subtitle("Replace the Start Menu with Zug")
        .keywords(
            [
                "toggle",
                "replace start menu",
                "start menu",
                "win key",
                "windows key",
            ]
            .iter()
            .map(|word| (*word).to_owned()),
        )
        .frecency(0.60)
        .popularity_prior(0.04),
        SearchItem::new("toggle-winv", "Toggle Replace Win+V", ItemKind::Command)
            .subtitle("Replace Win+V with Clipboard History")
            .keywords(
                [
                    "toggle",
                    "replace win+v",
                    "win+v",
                    "win v",
                    "winv",
                    "clipboard",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .frecency(0.60)
            .popularity_prior(0.04),
        SearchItem::new("toggle-hyper-key", "Toggle Hyper Key", ItemKind::Command)
            .subtitle("Caps Lock as Ctrl+Alt+Shift+Win")
            .keywords(
                ["toggle", "hyper key", "hyper", "caps lock", "caps"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.60)
            .popularity_prior(0.04),
        SearchItem::new(
            "toggle-snippets",
            "Toggle Snippet Expansion",
            ItemKind::Command,
        )
        .subtitle("Expand snippets while typing")
        .keywords(
            [
                "toggle",
                "snippet expansion",
                "snippets",
                "text expander",
                "expand",
            ]
            .iter()
            .map(|word| (*word).to_owned()),
        )
        .frecency(0.60)
        .popularity_prior(0.04),
        // WIN-17: the fuzzy window switcher is also a built-in so the
        // row survives catalogs assembled without the full WM list.
        // (`DesktopCatalog::assemble` dedupes by id, keeping the WM row.)
        SearchItem::new("switch-windows", "Switch Windows", ItemKind::Command)
            .subtitle("Window Management")
            .keywords(
                ["switch", "windows", "alt tab", "focus"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .aliases(
                [
                    "switch windows",
                    "window switcher",
                    "alt tab",
                    "focus window",
                ]
                .iter()
                .map(|word| (*word).to_owned()),
            )
            .frecency(0.60)
            .popularity_prior(0.04),
        SearchItem::new("quit-zug", "Quit Zug", ItemKind::Command)
            .subtitle("Exit Zug Launcher")
            .keywords(
                ["quit zug", "exit zug", "quit", "exit", "close zug"]
                    .iter()
                    .map(|word| (*word).to_owned()),
            )
            .frecency(0.50)
            .popularity_prior(0.05),
    ]
}

/// Window-management keywords added on top of each [`WmCommand`]'s own
/// keyword list, so `window left`, `left half` and `snap left` all reach
/// their row even when the WM command only carries single words.
fn wm_extra_keywords(command: &WmCommand) -> &'static [&'static str] {
    match command.id {
        "window-left-half" => &["window left", "left half", "snap left", "move left"],
        "window-right-half" => &["window right", "right half", "snap right", "move right"],
        "maximize-window" => &["maximize window", "make full", "full screen window"],
        "center-window" => &[
            "center window",
            "window center",
            "centre window",
            "move to center",
        ],
        "switch-windows" => &[
            "switch windows",
            "switch window",
            "alt tab",
            "focus",
            "window switcher",
        ],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_sys::catalog::SystemCommand;

    fn test_app(title: &str, target: &str) -> App {
        App {
            title: title.to_owned(),
            target: Some(target.to_owned()),
            aumid: None,
            launch_args: Vec::new(),
        }
    }

    #[test]
    fn deduplicates_by_id_and_keeps_lookups_consistent() {
        let app = test_app("Editor", r"C:\Apps\Editor.exe");
        let dup_app = test_app("Editor again", r"C:\Apps\Editor.exe");
        let catalog = DesktopCatalog::assemble(
            vec![app, dup_app],
            vec![SystemCommand::VolumeUp, SystemCommand::VolumeUp],
            vec![all_wm_commands()[0], all_wm_commands()[0]],
            vec![
                ExtendedQuicklink::new("Docs", "https://example.test/{argument}"),
                ExtendedQuicklink::new("Docs", "https://user.test/{argument}"),
            ],
            builtin_items(),
            builtin_items(),
        );
        let ids: Vec<&str> = catalog
            .items()
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "every item id is unique: {ids:?}");
        // App dedup: one Editor row, one launch map entry.
        assert_eq!(
            catalog
                .app_by_id(r"C:\Apps\Editor.exe")
                .map(|app| app.title.as_str()),
            Some("Editor"),
            "the first (kept) app is the lookup winner"
        );
        let app_items: Vec<_> = catalog
            .items()
            .iter()
            .filter(|item| item.kind == ItemKind::App)
            .collect();
        assert_eq!(app_items.len(), 1, "same-target apps collapse to one row");
        assert_eq!(
            catalog.system_command_by_id("volume-up"),
            Some(SystemCommand::VolumeUp)
        );
        let wm_id = all_wm_commands()[0].id;
        assert_eq!(
            catalog.wm_command_by_id(wm_id).map(|cmd| cmd.id),
            Some(wm_id)
        );
        // Quicklink collision: the last (user) entry wins.
        let ql = catalog
            .quicklink_by_id("quicklink:docs")
            .expect("quicklink");
        assert_eq!(ql.url, "https://user.test/{argument}");
        // Built-ins passed twice still surface once.
        assert_eq!(
            catalog
                .items()
                .iter()
                .filter(|item| item.id == "quick-ai")
                .count(),
            1
        );
        assert_eq!(catalog.app_by_id("no-such-app"), None);
        assert_eq!(catalog.system_command_by_id("no-such-command"), None);
    }

    #[test]
    fn evaluator_ranks_desktop_items_without_touching_the_lab_catalog() {
        let before = crate::search::catalog_arc().len();
        let catalog = Arc::new(DesktopCatalog::assemble(
            vec![],
            sys_catalog(),
            all_wm_commands(),
            vec![],
            builtin_items(),
            vec![],
        ));
        let evaluator = DesktopCatalog::evaluator(Arc::clone(&catalog));
        let hdr = evaluator("hdr");
        assert_eq!(
            hdr.rows.first().map(|row| row.title.as_str()),
            Some("Toggle HDR"),
            "system commands rank by keyword like the lab catalog"
        );
        assert_eq!(
            hdr.rows.first().map(|row| row.id.as_str()),
            Some("toggle-hdr")
        );
        let left = evaluator("snap left");
        assert_eq!(
            left.rows.first().map(|row| row.id.as_str()),
            Some("window-left-half")
        );
        let settings = evaluator("open settings");
        assert!(settings.rows.iter().any(|row| row.id == "open-settings"));
        // Ranking the desktop catalog must not mutate crate::search.
        assert_eq!(crate::search::catalog_arc().len(), before);
        assert!(catalog.app_by_id("definitely-not-an-app-id").is_none());
        assert_eq!(
            catalog.system_command_by_id("toggle-hdr"),
            Some(SystemCommand::ToggleHdr)
        );
    }

    #[test]
    fn empty_catalog_evaluates_to_no_rows() {
        let empty = DesktopCatalog::empty_catalog_for_test();
        assert!(empty.items().is_empty());
        assert_eq!(empty.app_by_id("x"), None);
        assert_eq!(empty.system_command_by_id("x"), None);
        assert_eq!(empty.wm_command_by_id("x"), None);
        assert_eq!(empty.quicklink_by_id("x"), None);
        let evaluator = DesktopCatalog::evaluator(Arc::new(empty));
        // No catalog, no launchable web rows either: a fallback row whose
        // id the executor cannot resolve would only toast an error.
        assert!(evaluator("hdr").rows.is_empty());
        assert!(evaluator("").rows.is_empty());
    }

    #[test]
    fn quicklink_ids_slug_stably() {
        assert_eq!(quicklink_id("GitHub search"), "quicklink:github-search");
        assert_eq!(quicklink_id("Rust  Docs!"), "quicklink:rust-docs");
        assert_eq!(quicklink_id("  "), "quicklink:untitled");
        let catalog =
            DesktopCatalog::assemble(vec![], vec![], vec![], preset_quicklinks(), vec![], vec![]);
        let github = catalog
            .quicklink_by_id("quicklink:github-search")
            .expect("preset");
        assert_eq!(github.name, "GitHub search");
        assert_eq!(github.url, "https://github.com/search?q={argument}");
        // Every preset renders through the desktop catalog item.
        for item in catalog.items() {
            assert!(item.id.starts_with("quicklink:"), "{item:?}");
        }
    }

    #[test]
    fn settings_page_links_are_built_ins_of_their_own() {
        let pages: Vec<SearchItem> = crate::settings::settings_search_items()
            .into_iter()
            .filter(|item| item.id.starts_with("settings:") && !item.id.contains('/'))
            .collect();
        assert_eq!(pages.len(), zug_config::SettingsPage::ALL.len());
        assert!(pages.iter().any(|item| item.id == "settings:general"));
        assert!(pages.iter().any(|item| item.id == "settings:about"));
        let catalog = DesktopCatalog::assemble(vec![], vec![], vec![], vec![], vec![], pages);
        assert_eq!(catalog.items().len(), zug_config::SettingsPage::ALL.len());
    }

    #[test]
    fn desktop_evaluator_scrolls_up_to_thirty_rows() {
        // DESK-03: the desktop window shows up to 30 rows (lab stays 6) so
        // scrollable lists reach deep matches.
        assert_eq!(DESKTOP_DISPLAY_ROWS, 30);
        assert_eq!(zug_search::MAX_DISPLAY_ROWS, 6, "lab budget untouched");
        let catalog = Arc::new(DesktopCatalog::assemble(
            vec![],
            sys_catalog(),
            all_wm_commands(),
            vec![],
            builtin_items(),
            vec![],
        ));
        let expected = DESKTOP_DISPLAY_ROWS.min(catalog.items().len());
        let evaluator = DesktopCatalog::evaluator(Arc::clone(&catalog));
        let empty = evaluator("");
        assert_eq!(
            empty.rows.len(),
            expected,
            "empty query fills the desktop budget: {:?}",
            empty
                .rows
                .iter()
                .map(|row| row.title.clone())
                .collect::<Vec<_>>()
        );
        // A typed query is truncated to the same budget.
        let e = evaluator("e");
        assert!(e.rows.len() <= DESKTOP_DISPLAY_ROWS);
    }

    #[test]
    fn desktop_empty_query_prefers_builtins_and_apps_over_volume_media() {
        let catalog = Arc::new(DesktopCatalog::assemble(
            vec![test_app("Arc", r"C:\Apps\Arc.exe")],
            vec![
                SystemCommand::VolumeUp,
                SystemCommand::VolumeDown,
                SystemCommand::MuteVolume,
                SystemCommand::NextTrack,
            ],
            vec![],
            vec![],
            builtin_items(),
            vec![],
        ));
        let frecency = |id: &str| {
            catalog
                .items()
                .iter()
                .find(|item| item.id == id)
                .map(|item| item.frecency)
                .expect("item present")
        };
        // Boosted built-ins sit above lowered volume/media.
        for builtin in [
            "search-files",
            "clipboard-history",
            "quick-ai",
            "open-settings",
        ] {
            assert!(
                frecency(builtin) > frecency("volume-up"),
                "{builtin} must outrank volume-up: {} vs {}",
                frecency(builtin),
                frecency("volume-up")
            );
        }
        // Real discovered apps also sit above volume/media.
        assert!(
            frecency(r"C:\Apps\Arc.exe") > frecency("volume-up"),
            "discovered apps must outrank volume-up"
        );
        let evaluator = DesktopCatalog::evaluator(Arc::clone(&catalog));
        let empty = evaluator("");
        let titles: Vec<&str> = empty
            .rows
            .iter()
            .take(8)
            .map(|row| row.title.as_str())
            .collect();
        assert!(
            titles.contains(&"Search Files"),
            "Search Files opens the empty query: {titles:?}"
        );
        assert!(
            !titles.contains(&"Raise Volume"),
            "volume commands must not crowd the first eight: {titles:?}"
        );
    }

    /// EXT-01: installed extension and Script Command rows are searchable
    /// from root search, and a duplicate id never doubles a row.
    #[test]
    fn extension_rows_join_the_catalog() {
        let ext = SearchItem::new("ext:gh-prs:open-issues", "Open Issues", ItemKind::Command)
            .keywords(["github".to_owned(), "issues".to_owned()]);
        let script = SearchItem::new(
            "script:toggle-dark-mode",
            "Toggle Dark Mode",
            ItemKind::Command,
        )
        .keywords(["script".to_owned(), "dark".to_owned()]);
        let catalog = DesktopCatalog::empty_catalog_for_test().with_extension_items(vec![
            ext.clone(),
            ext,
            script,
        ]);
        assert_eq!(catalog.items().len(), 2, "duplicate ids collapse");
        assert!(catalog
            .items()
            .iter()
            .any(|item| item.id == "ext:gh-prs:open-issues"));
        assert!(catalog
            .items()
            .iter()
            .any(|item| item.id == "script:toggle-dark-mode"));
        // They rank from root search exactly like a built-in command row.
        let evaluator = DesktopCatalog::evaluator(Arc::new(catalog));
        assert_eq!(
            evaluator("issues").rows.first().map(|row| row.id.as_str()),
            Some("ext:gh-prs:open-issues")
        );
    }

    /// AI-02/AI-03/WINT: the newer sub-view built-ins are real catalog rows
    /// (the executor routes them) and they reach their own row by keyword.
    #[test]
    fn feature_builtins_are_searchable() {
        let items = builtin_items();
        let expected = [
            "ai-chat",
            "ai-commands",
            "translator",
            "calendar",
            "focus-session",
            "dictation",
            "browser-search",
            "games-launcher",
            "screenshots-search",
        ];
        for id in expected {
            assert!(
                items.iter().any(|item| item.id == id),
                "{id} must be a built-in row: {:?}",
                items
                    .iter()
                    .map(|item| item.id.as_str())
                    .collect::<Vec<_>>()
            );
        }
        let catalog =
            DesktopCatalog::assemble(vec![], vec![], vec![], vec![], builtin_items(), vec![]);
        let evaluator = DesktopCatalog::evaluator(Arc::new(catalog));
        for (query, id) in [
            ("ai chat", "ai-chat"),
            ("quick fix", "ai-commands"),
            ("translate", "translator"),
            ("my schedule", "calendar"),
            ("pomodoro", "focus-session"),
            ("dictation", "dictation"),
            ("bookmarks", "browser-search"),
            ("games", "games-launcher"),
            ("ocr screenshots", "screenshots-search"),
        ] {
            let rows = evaluator(query);
            assert!(
                rows.rows.iter().any(|row| row.id == id),
                "{query:?} must reach {id}: {:?}",
                rows.rows
                    .iter()
                    .map(|row| row.id.as_str())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn recorded_desktop_picks_teach_the_ranker() {
        // A local store keeps this test independent of the shared
        // process-wide one (which is disabled under `cfg!(test)`), while
        // exercising the same store-aware ranking path `desktop_evaluate`
        // runs in production.
        let store = Store::open_in_memory().expect("in-memory store");
        let item = SearchItem::new("w1-safety-learned", "W1 Safety Learned", ItemKind::Command)
            .keywords(["w1".to_owned(), "safety".to_owned(), "learned".to_owned()]);
        let catalog = DesktopCatalog::assemble(vec![], vec![], vec![], vec![], vec![item], vec![]);
        let score = |results: &SearchResults| {
            results
                .rows
                .iter()
                .find(|row| row.id == "w1-safety-learned")
                .expect("the row ranks")
                .score
                .total
        };
        // A typo query starts below the 1.0 display clamp, so the learned
        // contribution is observable.
        let before = score(&desktop_evaluate_with(
            &catalog.search,
            "safetyy",
            Some(&store),
        ));
        store
            .record_pick("safetyy", "w1-safety-learned", now_unix_secs())
            .expect("record the pick");
        let after = score(&desktop_evaluate_with(
            &catalog.search,
            "safetyy",
            Some(&store),
        ));
        assert!(
            after > before,
            "a recorded pick raises the learned score ({before} -> {after})"
        );
        // Without a store the ranking is exactly the plain catalog rank.
        let plain = desktop_evaluate_with(&catalog.search, "safetyy", None);
        assert_eq!(score(&plain), before, "no store, no learned signals");
    }

    /// SRCH-09: a typed query that matches nothing falls back to the
    /// web/file/AI rows instead of showing an empty list.
    #[test]
    fn zero_result_query_surfaces_fallbacks() {
        let hdr = SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command)
            .keywords(["hdr".to_owned(), "toggle".to_owned()])
            .frecency(0.55);
        let catalog = DesktopCatalog::assemble(
            vec![],
            vec![],
            vec![],
            preset_quicklinks(),
            vec![hdr],
            vec![],
        );
        let none = desktop_evaluate_with(&catalog.search, "zzzqqq", None);
        let ids: Vec<&str> = none.rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "quicklink:google-search",
                "quicklink:duckduckgo-search",
                "quicklink:github-search",
            ],
            "the web engines in WEB_FALLBACKS order"
        );
        assert_eq!(
            none.sections.last().map(|s| s.id.as_str()),
            Some("fallbacks")
        );
        // The title wording is the crate's fallback wording, and `{argument}`
        // carries the typed query (the row is a real quicklink, not a stub).
        assert_eq!(
            none.rows[0].title,
            zug_search::FallbackKind::Google.title("zzzqqq")
        );
        assert_eq!(none.rows[0].subtitle, "Search Google");
        assert_eq!(none.rows[1].title, "Search DuckDuckGo for zzzqqq");
        assert_eq!(none.rows[2].title, "Search GitHub for zzzqqq");
        // Every offered row resolves to a quicklink the executor can launch,
        // so the list never paints a dead row (EVALUATION §1.3).
        for row in &none.rows {
            assert!(
                catalog.quicklink_by_id(&row.id).is_some(),
                "{} must be dispatchable",
                row.id
            );
        }
        assert!(
            !none.rows.iter().any(|row| row.id == "toggle-hdr"),
            "the real command must not match a junk query"
        );
    }

    /// SRCH-09: web rows never appear while a real hit owns the list, and a
    /// blank query keeps the recents list web-free.
    #[test]
    fn matched_and_blank_queries_stay_web_free() {
        let hdr = SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command)
            .keywords(["hdr".to_owned(), "toggle".to_owned()])
            .frecency(0.55);
        let catalog = DesktopCatalog::assemble(
            vec![],
            vec![],
            vec![],
            preset_quicklinks(),
            vec![hdr],
            vec![],
        );
        let results = desktop_evaluate_with(&catalog.search, "hdr", None);
        assert_eq!(results.rows[0].id, "toggle-hdr", "the real row leads");
        assert!(
            !results.sections.iter().any(|s| s.id == "fallbacks"),
            "no web section while a real hit matched: {:?}",
            results.sections.iter().map(|s| &s.id).collect::<Vec<_>>()
        );
        assert!(!results.rows.is_empty());
        assert!(results.rows.len() <= DESKTOP_DISPLAY_ROWS);
        // Blank query: recents only, never web/AI rows. (`quicklink:`
        // presets are ordinary recents rows; only the query-carrying web
        // rows are fallbacks.)
        let empty = desktop_evaluate_with(&catalog.search, "   ", None);
        assert!(
            !empty.sections.iter().any(|s| s.id == "fallbacks"),
            "a blank query must not offer web search"
        );
        assert!(
            empty
                .rows
                .iter()
                .all(|row| !row.title.starts_with("Search Google for")),
            "titles: {:?}",
            empty.rows.iter().map(|row| &row.title).collect::<Vec<_>>()
        );
    }
}
