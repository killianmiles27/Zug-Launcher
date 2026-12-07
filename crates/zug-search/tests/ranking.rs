//! Ranking suite: every case in `tests/ranking.toml` over the `zug-lab`
//! fixture catalog (`apps:realistic-pc` + `files:realistic-tree`).
//!
//! Run with `cargo test -p zug-search` (also via `cargo xtask check`).
//! On failure each case prints its top results with full
//! [`ScoreBreakdown`]s so weight/prior tuning can be debugged.

use std::path::Path;

use serde::Deserialize;
use zug_lab::fixtures::{
    realistic_pc_apps, realistic_pc_apps_with_frecency, realistic_tree_files, FixtureFile,
    FixtureItem, ItemKind as FixtureKind, REQUIRED_RANKING_TITLES,
};
use zug_search::{rank, ItemKind, ScoreBreakdown, ScoredItem, SearchItem};

#[derive(Debug, Deserialize)]
struct RankingFile {
    #[serde(rename = "case")]
    cases: Vec<Case>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    query: String,
    frecency: Option<String>,
    top: Option<Vec<String>>,
    top_any: Option<Vec<String>>,
    in_top: Option<TopN>,
    not_in_top: Option<TopN>,
    kind_first: Option<String>,
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TopN {
    n: usize,
    titles: Vec<String>,
}

fn load_suite() -> RankingFile {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/ranking.toml");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    toml::from_str(&text).unwrap_or_else(|err| panic!("parse {}: {err}", path.display()))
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

fn file_item(file: &FixtureFile) -> SearchItem {
    let kind = match file.kind {
        zug_lab::fixtures::FileKind::File => ItemKind::File,
        zug_lab::fixtures::FileKind::Folder => ItemKind::Folder,
    };
    SearchItem::new(file.path.clone(), file.file_name().to_owned(), kind)
        .subtitle(parent_dir(&file.path))
        .path(file.path.clone())
        .extension(file.extension().to_owned())
}

/// Immediate parent folder name for a Windows path (`Invoices`, `out`, ...).
fn parent_dir(path: &str) -> String {
    let no_leaf = path.trim_end_matches('\\');
    let parent_end = no_leaf.rfind('\\').unwrap_or(0);
    let folder = path[..parent_end]
        .rfind('\\')
        .map_or(&path[..parent_end], |at| &path[at + 1..parent_end]);
    folder.to_owned()
}
/// Formats the top results with full breakdowns for failure output.
fn dump(results: &[ScoredItem]) -> String {
    let mut out = String::new();
    for (position, row) in results.iter().take(25).enumerate() {
        out.push_str(&format!(
            "  {:>3}. {:<48} kind={:<12} {}\n",
            position + 1,
            row.item.title,
            row.kind(),
            row.breakdown
        ));
    }
    out
}

/// Joins a few top titles for assertion messages.
fn titles_top(results: &[ScoredItem], n: usize) -> String {
    let mut out = String::new();
    for (i, row) in results.iter().take(n).enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&format!("{:?}", row.item.title));
    }
    out
}

/// Ranked results for one case under its frecency profile (or baseline).
fn results_for(case: &Case) -> Vec<ScoredItem> {
    let apps = match &case.frecency {
        Some(profile) => realistic_pc_apps_with_frecency(profile),
        None => realistic_pc_apps(),
    };
    let mut items: Vec<SearchItem> = apps.iter().map(catalog_item).collect();
    items.extend(realistic_tree_files().iter().map(file_item));
    rank(&case.query, &items)
}

/// Renders the full result list (used only in failure messages).
fn breakdown_dump(results: &[ScoredItem]) -> String {
    let mut out = String::from("    top results (full score breakdown):\n");
    out.push_str(&dump(results));
    if results.len() > 25 {
        out.push_str(&format!("    … and {} more\n", results.len() - 25));
    }
    out
}

/// Every `tests/ranking.toml` case must pass against the fixture catalog.
#[test]
fn ranking_toml_cases_pass() {
    let suite = load_suite();
    assert!(
        !suite.cases.is_empty(),
        "tests/ranking.toml must contain cases"
    );
    for case in &suite.cases {
        assert_case(case);
    }
}

fn assert_case(case: &Case) {
    assert!(
        case.top.is_some()
            || case.top_any.is_some()
            || case.in_top.is_some()
            || case.not_in_top.is_some()
            || case.kind_first.is_some(),
        "ranking case {:?} has no assertion keys (would pass vacuously)",
        case.query
    );
    let results = results_for(case);
    let debug_prefix = format!(
        "case {:?} (note: {})\n{}",
        case.query,
        case.note.as_deref().unwrap_or(""),
        breakdown_dump(&results)
    );
    assert!(
        !results.is_empty(),
        "{debug_prefix}\n  no results for {:?}",
        case.query
    );

    if let Some(expected) = &case.top {
        let actual: Vec<&str> = results
            .iter()
            .take(expected.len())
            .map(|row| row.item.title.as_str())
            .collect();
        assert_eq!(
            actual,
            expected.iter().map(String::as_str).collect::<Vec<_>>(),
            "{debug_prefix}\n  top mismatch: got [{}]",
            titles_top(&results, expected.len())
        );
    }

    if let Some(any_of) = &case.top_any {
        assert!(
            any_of.contains(&results[0].item.title),
            "{debug_prefix}\n  top_any mismatch: #1 is {:?}, want one of {:?}",
            results[0].item.title,
            any_of
        );
    }

    if let Some(top_n) = &case.in_top {
        for title in &top_n.titles {
            let position = results
                .iter()
                .position(|row| &row.item.title == title)
                .map(|index| index + 1)
                .unwrap_or(usize::MAX);
            assert!(
                position <= top_n.n,
                "{debug_prefix}\n  in_top: {title:?} at position {position}, want <= {}",
                top_n.n
            );
        }
    }

    if let Some(top_n) = &case.not_in_top {
        for title in &top_n.titles {
            let position = results
                .iter()
                .take(top_n.n)
                .position(|row| &row.item.title == title)
                .map(|index| index + 1);
            assert!(
                position.is_none(),
                "{debug_prefix}\n  not_in_top: {title:?} appears at {position:?}, want absent from first {}",
                top_n.n
            );
        }
    }

    if let Some(kind) = &case.kind_first {
        assert_eq!(
            results[0].kind().as_str(),
            kind,
            "{debug_prefix}\n  kind_first mismatch: #1 kind is {:?}",
            results[0].kind()
        );
    }

    // `ext:pdf invoice`: every result must be a pdf whose name has invoice.
    if case.query.starts_with("ext:") {
        for row in &results {
            assert!(
                row.kind() == ItemKind::File
                    && row.item.extension == "pdf"
                    && row.item.title.to_ascii_lowercase().contains("invoice"),
                "{debug_prefix}\n  ext-filtered result violates filter: {:?} kind={} ext={:?}",
                row.item.title,
                row.kind(),
                row.item.extension
            );
        }
    }
}

/// The fixture catalog covers every title the ranking suite names.
#[test]
fn ranking_fixture_titles_are_covered() {
    let titles: Vec<String> = realistic_pc_apps()
        .iter()
        .map(|item| item.title.clone())
        .collect();
    for required in REQUIRED_RANKING_TITLES {
        assert!(
            titles.iter().any(|title| title == required),
            "fixture catalog missing ranking title {required:?}"
        );
    }
}

/// ScoreBreakdown dumps are printable and stable (format guard).
#[test]
fn score_breakdown_display_covers_the_formula() {
    let breakdown = ScoreBreakdown {
        total: 1.2,
        tier: 1,
        match_score: 0.8,
        field: zug_search::FieldKind::Title,
        field_weight: 0.9,
        position_bonus: 0.2,
        typo_penalty: 0.0,
        gap_penalty: 0.0,
        length_penalty: -0.01,
        frecency: 0.3,
        query_learning: 0.0,
        type_prior: 0.1,
        popularity_prior: -0.15,
        vendor_penalty: -0.2,
        sensitivity_min: 0.4,
    };
    let text = breakdown.to_string();
    for part in ["tier=", "total=", "match=", "title", "vendor=", "min="] {
        assert!(text.contains(part), "breakdown missing {part}: {text}");
    }
}
