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

use std::sync::{Arc, OnceLock};

use zug_lab::fixtures::{realistic_pc_apps, FixtureItem, ItemKind as FixtureKind};
use zug_lab::state::{Row, ScoreBreakdown, SearchEvaluator, SearchResults, Section, StateSnapshot};
use zug_search::ItemKind;
use zug_search::{flatten_sections, group_into_sections, rank, SearchItem, MAX_DISPLAY_ROWS};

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
pub fn evaluate_for(catalog: &[SearchItem], query: &str) -> SearchResults {
    let ranked = rank(query, catalog);
    let limited: Vec<_> = ranked.into_iter().take(MAX_DISPLAY_ROWS).collect();
    let sections = group_into_sections(limited);
    let rows = flatten_sections(&sections)
        .iter()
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

/// Section header for a row tag as stored in the snapshot.
///
/// New tags come from [`zug_search::ItemKind::type_tag`]; the legacy
/// 6-fixture tags (`display`, `apps`, `ai`, …) collapse to `Commands`,
/// which is also the single-section title dumps already carry.
pub fn section_for_tag(tag: &str) -> (String, String) {
    let (id, title) = match tag {
        "Application" | "Applications" | "apps" => ("applications", "Applications"),
        "Command" | "Commands" | "display" | "clipboard" | "ai" | "settings" => {
            ("commands", "Commands")
        }
        "Windows Settings" | "setting" => ("windows-settings", "Windows Settings"),
        "File" | "files" => ("files", "Files"),
        "Folder" | "folders" => ("folders", "Folders"),
        "Calculator" => ("calculator", "Calculator"),
        _ => ("commands", "Commands"),
    };
    (id.to_owned(), title.to_owned())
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
    use super::*;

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
}
