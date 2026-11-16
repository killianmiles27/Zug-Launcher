//! The ranking pipeline: query parsing, frizbee candidate generation, the
//! blended score assembly, tiers, and the special query modes (calculator,
//! `%ENV%` path mode, `ext:` file filters).

use std::collections::{HashMap, HashSet};

use frizbee::{CaseMatching, Config as FrizbeeConfig, Matcher as FrizbeeMatcher};

use crate::item::{ItemKind, SearchItem};
use crate::matching::{
    acronym, expand_token, match_acronym, match_token_against_field, max_typos_for_len, normalize,
};
use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};
use crate::store::Store;

/// Ranking configuration. Defaults to Medium sensitivity (spec default).
///
/// The optional [`Store`] adds learned signals (SRCH-02): the ranker reads
/// two bulk maps once per keystroke (`frecency_map` + `query_learning_map`
/// at [`RankConfig::now_epoch_secs`]) and adds them to the blended score.
/// With a store it also reads the SRCH-16 disabled-command set and skips
/// those ids before scoring (disabled commands never rank). Without a
/// store the config is exactly the LAB-07 ranking.
#[derive(Clone)]
pub struct RankConfig<'a> {
    /// Sensitivity (min score + typo budget).
    pub sensitivity: Sensitivity,
    /// Learned-signal store, if any.
    pub store: Option<&'a Store>,
    /// `now_epoch_secs` for decay math (`FakeClock` in lab, never wall time).
    pub now_epoch_secs: i64,
}

impl std::fmt::Debug for RankConfig<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RankConfig")
            .field("sensitivity", &self.sensitivity)
            .field("has_store", &self.store.is_some())
            .field("now_epoch_secs", &self.now_epoch_secs)
            .finish()
    }
}

impl Default for RankConfig<'_> {
    fn default() -> Self {
        Self {
            sensitivity: Sensitivity::Medium,
            store: None,
            now_epoch_secs: 0,
        }
    }
}

impl<'a> RankConfig<'a> {
    /// Medium sensitivity without learned signals, the spec default.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sensitivity without learned signals.
    pub fn with_sensitivity(sensitivity: Sensitivity) -> Self {
        Self {
            sensitivity,
            store: None,
            now_epoch_secs: 0,
        }
    }

    /// Medium sensitivity with learned signals at `now_epoch_secs`.
    pub fn with_store(store: &'a Store, now_epoch_secs: i64) -> Self {
        Self {
            sensitivity: Sensitivity::Medium,
            store: Some(store),
            now_epoch_secs,
        }
    }

    /// Sensitivity plus learned signals at `now_epoch_secs`.
    pub fn with_store_and_sensitivity(
        store: &'a Store,
        now_epoch_secs: i64,
        sensitivity: Sensitivity,
    ) -> Self {
        Self {
            sensitivity,
            store: Some(store),
            now_epoch_secs,
        }
    }
}

/// One ranked row with its full score breakdown.
#[derive(Clone, Debug, PartialEq)]
pub struct ScoredItem {
    /// The ranked item (owned; the synthetic calculator row is created by
    /// the ranker and is not borrowed from the input slice).
    pub item: SearchItem,
    /// Why this row ranked here.
    pub breakdown: ScoreBreakdown,
}

impl ScoredItem {
    /// Display title.
    pub fn title(&self) -> &str {
        &self.item.title
    }

    /// Row kind.
    pub fn kind(&self) -> ItemKind {
        self.item.kind
    }
}

/// Ranks `items` (apps/commands/settings/files) for `query`, best first.
/// See [`rank_with`] for sensitivity configuration.
pub fn rank(query: &str, items: &[SearchItem]) -> Vec<ScoredItem> {
    rank_with(query, items, RankConfig::new())
}

/// Ranks `items` for `query`, best first (Tier 0, then 1, then 2 by blended
/// score; deterministic title/id tie-breaks).
///
/// When `config.store` is present, two bulk maps are read once per call at
/// `config.now_epoch_secs` (one scan each of the store tables, not one
/// query per item) and their per-item contributions are added to the
/// blended total. DB errors degrade to empty signals: the store can never
/// take search down.
pub fn rank_with(query: &str, items: &[SearchItem], config: RankConfig<'_>) -> Vec<ScoredItem> {
    let sensitivity = config.sensitivity;
    let parsed = parse_query(query);
    let min_score = sensitivity.min_score();

    // Calculator queries never search the catalog.
    if parsed.calculator {
        return vec![calculator_row(&parsed.raw, min_score)];
    }

    // Learned signals (one scan each, only when a store is configured).
    let (frecency_map, query_map) = learned_maps(query, &parsed, &config);
    // SRCH-16: disabled commands are excluded before scoring.
    let disabled = disabled_ids(&config);

    // `%ENV%` path mode searches file-tree folders first.
    if let Some(term) = parsed.path_mode.as_deref() {
        return rank_path_mode(term, items, min_score, &frecency_map);
    }

    // Empty query: recents, catalog only, by frecency + priors.
    if parsed.tokens.is_empty() && parsed.ext_filter.is_none() {
        return rank_empty(items, min_score, &frecency_map, &disabled);
    }

    let short = parsed.is_short();

    // Files are excluded from short (1-2 char) queries; `ext:` queries keep
    // only files with the extension. Acronyms are built once per item.
    let mut candidate_idx: Vec<usize> = Vec::new();
    let mut acron: Vec<String> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        acron.push(acronym(&item.title));
        if short && item.kind.is_file_tree() {
            continue;
        }
        if disabled.contains(&item.id) {
            continue;
        }
        if let Some(ext) = parsed.ext_filter.as_deref() {
            if item.kind != ItemKind::File || item.extension != ext {
                continue;
            }
        }
        candidate_idx.push(index);
    }

    let fields = build_flat_fields(items, &candidate_idx, &acron);
    let item_fields = group_fields_by_item(items.len(), &fields);

    // One frizbee pass per token over all flattened fields (Pipeline 3):
    // candidate generation only. The deterministic scorer below decides.
    let gates: Vec<HashSet<usize>> = parsed
        .tokens
        .iter()
        .map(|token| {
            frizbee_gate(
                &expand_token(token),
                &fields,
                max_typos_for_len(token.len(), sensitivity),
            )
        })
        .collect();

    let mut results: Vec<ScoredItem> = Vec::new();
    for &index in &candidate_idx {
        let learned_frecency = frecency_map.get(&items[index].id).copied().unwrap_or(0.0);
        let learned_query = query_map.get(&items[index].id).copied().unwrap_or(0.0);
        if let Some(breakdown) = score_item(
            &items[index],
            &item_fields[index],
            &fields,
            &gates,
            &parsed,
            short,
            sensitivity,
            min_score,
            learned_frecency,
            learned_query,
        ) {
            results.push(ScoredItem {
                item: items[index].clone(),
                breakdown,
            });
        }
    }
    sort_results(&mut results);
    results
}

/// One flattened field the deterministic scorer checks (the frizbee
/// prefilter runs over `text`).
struct FlatField {
    item: usize,
    kind: FieldKind,
    text: String, // normalized
    raw: String,
    acronym: bool,
}

fn build_flat_fields(
    items: &[SearchItem],
    candidate_idx: &[usize],
    acron: &[String],
) -> Vec<FlatField> {
    let mut fields = Vec::new();
    for &index in candidate_idx {
        let item = &items[index];
        let push = |kind: FieldKind, raw: &str, acronym: bool, fields: &mut Vec<FlatField>| {
            if raw.is_empty() {
                return;
            }
            fields.push(FlatField {
                item: index,
                kind,
                text: normalize(raw),
                raw: raw.to_owned(),
                acronym,
            });
        };
        push(FieldKind::Title, &item.title, false, &mut fields);
        // Alias entries that merely restate the exe stem are skipped: they
        // are covered by the Exe field (weight 0.60) and must not outvote
        // the title via the alias weight (1.00).
        let exe_stem = item
            .exe
            .as_deref()
            .map(|exe| normalize(exe.strip_suffix(".exe").unwrap_or(exe)));
        for alias in &item.aliases {
            let norm = normalize(alias);
            if exe_stem.as_deref() == Some(norm.as_str()) {
                continue;
            }
            fields.push(FlatField {
                item: index,
                kind: FieldKind::Alias,
                text: norm,
                raw: alias.clone(),
                acronym: false,
            });
        }
        if !acron[index].is_empty() {
            fields.push(FlatField {
                item: index,
                kind: FieldKind::Acronym,
                text: acron[index].clone(),
                raw: acron[index].clone(),
                acronym: true,
            });
        }
        for keyword in &item.keywords {
            push(FieldKind::Keyword, keyword, false, &mut fields);
        }
        if let Some(exe) = &item.exe {
            push(FieldKind::Exe, exe, false, &mut fields);
        }
        push(FieldKind::Subtitle, &item.subtitle, false, &mut fields);
        if let Some(path) = &item.path {
            push(FieldKind::Path, path, false, &mut fields);
        }
    }
    fields
}

/// Positions of each item's flattened fields (avoids rescanning every
/// field for every item when there are tens of thousands of files).
fn group_fields_by_item(item_count: usize, fields: &[FlatField]) -> Vec<Vec<usize>> {
    let mut grouped: Vec<Vec<usize>> = vec![Vec::new(); item_count];
    for (pos, field) in fields.iter().enumerate() {
        if let Some(slot) = grouped.get_mut(field.item) {
            slot.push(pos);
        }
    }
    grouped
}

/// Reads the SRCH-16 disabled-command set, or an empty set without a
/// store. Errors degrade to empty (search must survive a broken DB).
fn disabled_ids(config: &RankConfig<'_>) -> HashSet<String> {
    match config.store {
        Some(store) => store
            .disabled_command_ids()
            .unwrap_or_default()
            .into_iter()
            .collect(),
        None => HashSet::new(),
    }
}

/// Reads the two bulk learned maps for `parsed.raw`, or empty maps without
/// a store. Errors degrade to empty (search must survive a broken DB).
fn learned_maps(
    query: &str,
    _parsed: &ParsedQuery,
    config: &RankConfig<'_>,
) -> (HashMap<String, f64>, HashMap<String, f64>) {
    match config.store {
        Some(store) => {
            let frecency = store
                .frecency_map(config.now_epoch_secs)
                .unwrap_or_default();
            let learning = store
                .query_learning_map(query, config.now_epoch_secs)
                .unwrap_or_default();
            (frecency, learning)
        }
        None => (HashMap::new(), HashMap::new()),
    }
}

/// Scores one item against the query, or returns `None` when any token has
/// no match (multi-token AND, Pipeline 5).
#[allow(clippy::too_many_arguments)]
fn score_item(
    item: &SearchItem,
    field_positions: &[usize],
    fields: &[FlatField],
    gates: &[HashSet<usize>],
    query: &ParsedQuery,
    short: bool,
    sensitivity: Sensitivity,
    min_score: f64,
    learned_frecency: f64,
    learned_query: f64,
) -> Option<ScoreBreakdown> {
    let mut total_match = 0.0;
    let mut total_pos = 0.0;
    let mut total_typo = 0.0;
    let mut total_gap = 0.0;
    let mut total_len = 0.0;
    let mut best_field = FieldKind::Title;
    let mut best_field_weight = 0.0f64;

    let token_count = query.tokens.len() as f64;
    for (token_pos, token) in query.tokens.iter().enumerate() {
        let alternatives = expand_token(token);
        let max_typos = max_typos_for_len(token.len(), sensitivity);
        let gate = &gates[token_pos];

        let mut token_best: Option<(FieldKind, crate::matching::TokenMatch, f64)> = None;
        for &field_pos in field_positions {
            let field = &fields[field_pos];
            if !gate.contains(&field_pos) {
                continue;
            }
            for alt in &alternatives {
                let matched = if field.acronym {
                    match_acronym(&field.text, alt)
                } else {
                    match_token_against_field(
                        &field.text,
                        alt,
                        &field.raw,
                        &query.raw_tokens[token_pos],
                        max_typos,
                        short,
                        field.kind == FieldKind::Title,
                    )
                };
                if let Some(m) = matched {
                    let weighted = field.kind.weight() * m.quality;
                    let score = weighted + m.position_bonus + m.typo_penalty + m.gap_penalty;
                    let is_better = token_best.is_none_or(|(_, _, best)| score > best);
                    if is_better {
                        token_best = Some((field.kind, m, score));
                    }
                }
            }
        }
        let (kind, m, _) = token_best?;
        total_match += kind.weight() * m.quality;
        total_pos += m.position_bonus;
        total_typo += m.typo_penalty;
        total_gap += m.gap_penalty;
        total_len += m.length_penalty;
        if kind.weight() > best_field_weight {
            best_field = kind;
            best_field_weight = kind.weight();
        }
    }

    let n = token_count.max(1.0);
    let match_score = total_match / n;
    let position_bonus = total_pos / n;
    let typo_penalty = total_typo / n;
    let gap_penalty = total_gap / n;
    let length_penalty = total_len / n;

    let tier = tier_of(item, query);
    let base_frecency = (item.frecency as f64 * 0.35).min(0.35);
    let frecency_contrib = base_frecency + learned_frecency;
    let type_prior = item.kind.type_prior();
    let popularity = item.popularity_prior as f64;
    let vendor_penalty = if item.is_under_vendor_dir() {
        -0.20
    } else {
        0.0
    };
    let total = match_score
        + position_bonus
        + typo_penalty
        + gap_penalty
        + length_penalty
        + frecency_contrib
        + learned_query
        + type_prior
        + popularity
        + vendor_penalty;

    // Sensitivity minimum applies to Tier 2 only; exact tiers always show.
    if tier == 2 && total < min_score {
        return None;
    }

    Some(ScoreBreakdown {
        total,
        tier,
        match_score,
        field: best_field,
        field_weight: best_field_weight,
        position_bonus,
        typo_penalty,
        gap_penalty,
        length_penalty,
        frecency: frecency_contrib,
        query_learning: learned_query,
        type_prior,
        popularity_prior: popularity,
        vendor_penalty,
        sensitivity_min: min_score,
    })
}

/// Tier assignment: `0` exact alias, `1` exact title, `2` blended.
fn tier_of(item: &SearchItem, query: &ParsedQuery) -> u8 {
    let whole = normalize(&query.tokens.join(" "));
    let aliases_norm: Vec<String> = item.aliases.iter().map(|alias| normalize(alias)).collect();
    if aliases_norm.contains(&whole) {
        return 0;
    }
    // Exe stems also count as aliases for exactness (catalog aliases already
    // include them, but a hand-built item may only set `exe`).
    if let Some(exe) = &item.exe {
        let stem = exe.strip_suffix(".exe").unwrap_or(exe);
        if normalize(stem) == whole {
            return 0;
        }
    }
    if normalize(&item.title) == whole {
        return 1;
    }
    2
}

/// Frizbee candidate gate for one token: global indices (into `fields`) the
/// SIMD matcher finds for any synonym alternative.
fn frizbee_gate(alternatives: &[String], fields: &[FlatField], max_typos: u16) -> HashSet<usize> {
    let texts: Vec<&str> = fields.iter().map(|field| field.text.as_str()).collect();
    let mut out = HashSet::new();
    if texts.is_empty() {
        return out;
    }
    for alt in alternatives {
        if alt.is_empty() {
            continue;
        }
        let mut matcher = FrizbeeMatcher::new(
            alt.as_str(),
            &FrizbeeConfig::default()
                .max_typos(Some(max_typos))
                .casing(CaseMatching::Ignore),
        );
        for hit in matcher.match_list(&texts) {
            out.insert(hit.index as usize);
        }
    }
    out
}

/// Whether a query is an arithmetic/currency expression that should surface
/// the calculator instead of fuzzy noise.
pub fn is_calculator_query(query: &str) -> bool {
    let lower = normalize(query);
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }
    let has_digit = lower.chars().any(|ch| ch.is_ascii_digit());
    if !has_digit {
        return false;
    }
    let currencies = [
        "usd", "eur", "gbp", "chf", "cad", "aud", "nzd", "jpy", "cny", "inr", "krw",
    ];
    let has_currency = tokens.iter().any(|token| currencies.contains(token));
    let has_operator = lower.chars().any(|ch| "+*/^%()=<>|".contains(ch));
    let has_conversion_word = tokens
        .iter()
        .any(|token| *token == "in" || *token == "to" || *token == "from");
    let all_digit_tokens = tokens
        .iter()
        .any(|token| token.chars().all(|ch| ch.is_ascii_digit()));
    has_currency || has_operator || (has_conversion_word && all_digit_tokens)
}

/// The synthetic calculator row for calculator queries.
fn calculator_row(query: &str, min_score: f64) -> ScoredItem {
    let item = SearchItem::new(
        "__zug_calculator",
        query.trim().to_owned(),
        ItemKind::Calculator,
    )
    .subtitle("Calculator")
    .frecency(1.0)
    .popularity_prior(0.10);
    ScoredItem {
        item,
        breakdown: ScoreBreakdown {
            total: 1.50,
            tier: 0,
            match_score: 0.90,
            field: FieldKind::Title,
            field_weight: FieldKind::Title.weight(),
            position_bonus: 0.25,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty: 0.0,
            frecency: 0.35,
            query_learning: 0.0,
            type_prior: ItemKind::Calculator.type_prior(),
            popularity_prior: 0.10,
            vendor_penalty: 0.0,
            sensitivity_min: min_score,
        },
    }
}

/// `%ENV%` path mode: folders (and files) whose full path contains the
/// expanded term; folders always before files.
fn rank_path_mode(
    term: &str,
    items: &[SearchItem],
    min_score: f64,
    frecency_map: &HashMap<String, f64>,
) -> Vec<ScoredItem> {
    let needle = normalize(term);
    let mut out: Vec<ScoredItem> = Vec::new();
    for item in items {
        if !item.kind.is_file_tree() {
            continue;
        }
        let Some(path) = item.path.as_deref() else {
            continue;
        };
        if !normalize(path).contains(&needle) {
            continue;
        }
        let tier = if normalize(&item.title) == needle {
            1
        } else {
            2
        };
        let folder_bonus = if item.kind == ItemKind::Folder {
            0.05
        } else {
            0.0
        };
        let vendor_penalty = if item.is_under_vendor_dir() {
            -0.20
        } else {
            0.0
        };
        let match_score = FieldKind::Path.weight() * 0.85;
        let learned = frecency_map.get(&item.id).copied().unwrap_or(0.0);
        let total = match_score + 0.20 + folder_bonus + vendor_penalty + learned;
        out.push(ScoredItem {
            item: item.clone(),
            breakdown: ScoreBreakdown {
                total,
                tier,
                match_score,
                field: FieldKind::Path,
                field_weight: FieldKind::Path.weight(),
                position_bonus: 0.20,
                typo_penalty: 0.0,
                gap_penalty: 0.0,
                length_penalty: 0.0,
                frecency: learned,
                query_learning: 0.0,
                type_prior: item.kind.type_prior(),
                popularity_prior: item.popularity_prior as f64,
                vendor_penalty,
                sensitivity_min: min_score,
            },
        });
    }
    sort_results(&mut out);
    out
}

/// Empty query: catalog recents sorted by frecency + priors (no files).
fn rank_empty(
    items: &[SearchItem],
    min_score: f64,
    frecency_map: &HashMap<String, f64>,
    disabled: &HashSet<String>,
) -> Vec<ScoredItem> {
    let mut out: Vec<ScoredItem> = Vec::new();
    for item in items {
        if item.kind.is_file_tree() {
            continue;
        }
        if disabled.contains(&item.id) {
            continue;
        }
        let base = (item.frecency as f64 * 0.35).min(0.35);
        let frecency_contrib = base + frecency_map.get(&item.id).copied().unwrap_or(0.0);
        let total = frecency_contrib + item.kind.type_prior() + item.popularity_prior as f64;
        out.push(ScoredItem {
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
                frecency: frecency_contrib,
                query_learning: 0.0,
                type_prior: item.kind.type_prior(),
                popularity_prior: item.popularity_prior as f64,
                vendor_penalty: 0.0,
                sensitivity_min: min_score,
            },
        });
    }
    sort_results(&mut out);
    out
}

/// Sorts best-first: tier asc, total desc, then match score, then title/id.
fn sort_results(results: &mut [ScoredItem]) {
    results.sort_by(|a, b| {
        a.breakdown
            .tier
            .cmp(&b.breakdown.tier)
            .then_with(|| b.breakdown.total.total_cmp(&a.breakdown.total))
            .then_with(|| b.breakdown.match_score.total_cmp(&a.breakdown.match_score))
            .then_with(|| a.item.title.cmp(&b.item.title))
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
}

/// Parsed query: calculator flag, path mode, `ext:` filter, search tokens
/// (normalized) plus their raw text for the exact-case bonus.
#[derive(Clone, Debug)]
struct ParsedQuery {
    raw: String,
    calculator: bool,
    path_mode: Option<String>,
    ext_filter: Option<String>,
    tokens: Vec<String>,
    raw_tokens: Vec<String>,
}

impl ParsedQuery {
    /// Single-token query with length <= 2 (short-query rule).
    fn is_short(&self) -> bool {
        self.tokens.len() == 1 && self.tokens[0].chars().count() <= 2
    }
}

fn parse_query(query: &str) -> ParsedQuery {
    let raw = query.trim().to_owned();
    let path_mode = parse_path_mode(&raw).map(expand_env);
    let mut tokens = Vec::new();
    let mut raw_tokens = Vec::new();
    let mut ext_filter = None;
    for word in raw.split_whitespace() {
        let norm = normalize(word);
        if let Some(ext) = norm.strip_prefix("ext:") {
            ext_filter = Some(ext.trim_start_matches('.').to_owned());
        } else {
            tokens.push(norm);
            raw_tokens.push(word.to_owned());
        }
    }
    let calculator = path_mode.is_none() && is_calculator_query(&raw);
    ParsedQuery {
        raw,
        calculator,
        path_mode,
        ext_filter,
        tokens,
        raw_tokens,
    }
}

/// `%NAME%` -> `NAME` (lowercase); plain queries return `None`.
fn parse_path_mode(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('%') && trimmed.ends_with('%') {
        let inner = trimmed[1..trimmed.len() - 1].trim();
        if inner.is_empty() {
            None
        } else {
            Some(inner)
        }
    } else {
        None
    }
}

/// Expands well-known `%ENV%` names used by the fixture tree to path terms.
fn expand_env(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "appdata" => "appdata".to_owned(),
        "localappdata" => r"local\appdata".to_owned(),
        "temp" => "temp".to_owned(),
        "programfiles" => "program files".to_owned(),
        "systemroot" => "windows".to_owned(),
        "userprofile" => r"users\dev".to_owned(),
        other => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::SearchItem;

    fn items() -> Vec<SearchItem> {
        vec![
            SearchItem::new("arc", "Arc", ItemKind::App)
                .frecency(1.0)
                .popularity_prior(0.10),
            SearchItem::new("vscode", "Visual Studio Code", ItemKind::App)
                .keywords(["code".to_owned(), "editor".to_owned()])
                .aliases(["code".to_owned(), "vsc".to_owned()])
                .frecency(0.90)
                .popularity_prior(0.10),
            SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command)
                .keywords(["hdr".to_owned(), "toggle".to_owned()])
                .frecency(0.55)
                .popularity_prior(0.06),
            SearchItem::new("av", "Application Verifier (WOW)", ItemKind::App)
                .popularity_prior(-0.15),
        ]
    }

    #[test]
    fn calculator_queries_are_detected() {
        assert!(is_calculator_query("100 usd in eur"));
        assert!(is_calculator_query("100+50"));
        assert!(!is_calculator_query("hdr"));
        assert!(!is_calculator_query("invoice 2025"));
    }

    #[test]
    fn calculator_ranking_beats_the_catalog() {
        let results = rank("100 usd in eur", &items());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].kind(), ItemKind::Calculator);
        assert_eq!(results[0].breakdown.tier, 0);
    }

    #[test]
    fn exact_alias_wins_via_tier_zero() {
        let results = rank("vsc", &items());
        assert_eq!(results[0].title(), "Visual Studio Code");
        assert_eq!(results[0].breakdown.tier, 0);
    }

    #[test]
    fn obscure_negative_prior_stays_out_on_short_queries() {
        let set = vec![
            SearchItem::new("arc", "Arc", ItemKind::App)
                .frecency(1.0)
                .popularity_prior(0.10),
            SearchItem::new("acrobat", "Adobe Acrobat", ItemKind::App)
                .frecency(0.30)
                .popularity_prior(0.05),
            SearchItem::new("audacity", "Audacity", ItemKind::App)
                .frecency(0.25)
                .popularity_prior(0.04),
            SearchItem::new("av", "Application Verifier (WOW)", ItemKind::App)
                .popularity_prior(-0.15),
        ];
        let results = rank("a", &set);
        assert_eq!(results[0].title(), "Arc");
        assert_eq!(
            results[results.len() - 1].title(),
            "Application Verifier (WOW)"
        );
    }

    #[test]
    fn ext_filter_and_path_mode_parse() {
        let parsed = parse_query("ext:pdf invoice");
        assert_eq!(parsed.ext_filter.as_deref(), Some("pdf"));
        assert_eq!(parsed.tokens, vec!["invoice".to_owned()]);
        let parsed = parse_query("%appdata%");
        assert_eq!(parsed.path_mode.as_deref(), Some("appdata"));
    }

    /// SRCH-02: a learned pick on `"a"` flips the single-char winner, and
    /// `'Reset Ranking'` restores the cold-start (frecency + priors) order.
    #[test]
    fn learned_pick_flips_single_char_winner_and_reset_restores_it() {
        let set = vec![
            SearchItem::new("arc", "Arc", ItemKind::App)
                .frecency(1.0)
                .popularity_prior(0.10),
            SearchItem::new("av", "Application Verifier (WOW)", ItemKind::App)
                .popularity_prior(-0.15),
        ];
        let store = Store::open_in_memory().unwrap();
        let config = RankConfig::with_store(&store, 10_000);
        // Cold start: Arc wins (frecency + popularity prior).
        assert_eq!(rank_with("a", &set, config.clone())[0].title(), "Arc");
        // One pick on "a" saturates both learned caps (0.35 + 0.50).
        store.record_pick("a", "av", 10_000).unwrap();
        let learned = rank_with("a", &set, config.clone());
        assert_eq!(learned[0].title(), "Application Verifier (WOW)");
        assert!((learned[0].breakdown.query_learning - 0.50).abs() < 1e-9);
        assert!((learned[0].breakdown.frecency - 0.35).abs() < 1e-9);
        // Per-item reset restores Arc; the store is the only thing that moved.
        store.reset_item("av").unwrap();
        assert_eq!(rank_with("a", &set, config)[0].title(), "Arc");
    }

    /// SRCH-02: picking `X` on `"te"` boosts `X` for both `"te"` and `"t"`
    /// (prefix propagation through the store).
    #[test]
    fn pick_on_te_boosts_both_te_and_t() {
        let set = vec![
            SearchItem::new("teams", "Teams", ItemKind::App)
                .frecency(0.5)
                .popularity_prior(0.10),
            SearchItem::new("terminal", "Terminal", ItemKind::App)
                .frecency(0.5)
                .popularity_prior(0.10),
        ];
        let store = Store::open_in_memory().unwrap();
        let config = RankConfig::with_store(&store, 5_000);
        // Equal baselines: deterministic title order (Teams < Terminal).
        assert_eq!(rank_with("t", &set, config.clone())[0].title(), "Teams");
        store.record_pick("te", "terminal", 5_000).unwrap();
        assert_eq!(rank_with("te", &set, config.clone())[0].title(), "Terminal");
        assert_eq!(rank_with("t", &set, config.clone())[0].title(), "Terminal");
        store.reset_all().unwrap();
        assert_eq!(rank_with("t", &set, config)[0].title(), "Teams");
    }

    /// SRCH-02: learned frecency/decay moves the empty-query (recents) order.
    #[test]
    fn learned_frecency_moves_empty_recents() {
        let set = vec![
            SearchItem::new("arc", "Arc", ItemKind::App)
                .frecency(0.5)
                .popularity_prior(0.10),
            SearchItem::new("other", "Other App", ItemKind::App)
                .frecency(0.0)
                .popularity_prior(0.10),
        ];
        let store = Store::open_in_memory().unwrap();
        store.record_pick("", "other", 0).unwrap();
        let ranked = rank_with("", &set, RankConfig::with_store(&store, 0));
        // "Other App" (0 + 0.35 learned) beats Arc (0.175 baseline).
        assert_eq!(ranked[0].title(), "Other App");
        // At day 14 the learned push halves (0.175) and Arc wins again.
        let decayed = rank_with("", &set, RankConfig::with_store(&store, 14 * 86_400));
        assert_eq!(decayed[0].title(), "Arc");
    }

    /// SRCH-03: `"sleep"` never answers scattered letters in High/Medium.
    #[test]
    fn sleep_suppresses_scattered_letters_in_high_and_medium() {
        let set = vec![
            SearchItem::new("sleep", "Sleep", ItemKind::Command).frecency(0.6),
            SearchItem::new(
                "extensions",
                "Show or Hide File Extensions",
                ItemKind::Command,
            )
            .keywords(["extensions".to_owned(), "files".to_owned()]),
        ];
        for sensitivity in [Sensitivity::High, Sensitivity::Medium] {
            let config = RankConfig::with_sensitivity(sensitivity);
            let results = rank_with("sleep", &set, config);
            assert_eq!(results[0].title(), "Sleep", "{sensitivity}");
            assert!(
                !results
                    .iter()
                    .any(|row| row.title() == "Show or Hide File Extensions"),
                "{sensitivity} must suppress scattered-letter match"
            );
        }
    }

    /// SRCH-03: a one-typo query (`"tems"`) matches in Medium/Low but not High.
    #[test]
    fn typo_budget_follows_sensitivity() {
        let set = vec![SearchItem::new("teams", "Microsoft Teams", ItemKind::App)
            .keywords(["teams".to_owned(), "chat".to_owned()])
            .frecency(0.5)];
        for sensitivity in [Sensitivity::Medium, Sensitivity::Low] {
            let results = rank_with("tems", &set, RankConfig::with_sensitivity(sensitivity));
            assert_eq!(results.len(), 1, "{sensitivity} should allow one typo");
            assert_eq!(results[0].title(), "Microsoft Teams");
        }
        let strict = rank_with(
            "tems",
            &set,
            RankConfig::with_sensitivity(Sensitivity::High),
        );
        assert!(
            strict.is_empty(),
            "High (0 typos) must suppress the one-typo match, got {strict:?}"
        );
    }
}
