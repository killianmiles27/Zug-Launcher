//! The ranking pipeline: query parsing, frizbee candidate generation, the
//! blended score assembly, tiers, and the special query modes (calculator,
//! `%ENV%` path mode, `ext:` file filters).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use frizbee::{CaseMatching, Config as FrizbeeConfig, Matcher as FrizbeeMatcher, SortStrategy};

use crate::item::{ItemKind, SearchItem};
use crate::matching::{
    acronym, expand_token, match_acronym, match_token_against_field, max_typos_for_len, normalize,
};
use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};
use crate::store::Store;

/// Ranking configuration. Defaults to Medium sensitivity (spec default).
///
/// The optional [`Store`] adds learned signals (SRCH-02): the ranker reads
/// two bulk maps once per keystroke (`frecency_map_shared` +
/// `query_learning_map_shared` at [`RankConfig::now_epoch_secs`]) and adds
/// them to the blended score. The store caches those maps per generation +
/// 60-second bucket behind an [`Arc`], so a keystroke with no intervening
/// write does zero SQLite queries and zero map clones.
/// With a store it also reads the SRCH-16 disabled-command set (cached the
/// same way) and skips those ids before scoring (disabled commands never
/// rank). Without a store the config is exactly the LAB-07 ranking.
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

/// Shared learned-signal map (`item id -> contribution`).
///
/// The store caches these behind an [`Arc`] per generation + time bucket, so
/// the ranker hands them around by refcount instead of cloning a `HashMap`
/// on every keystroke.
type SignalMap = Arc<HashMap<String, f64>>;

/// Shared set of user-disabled command ids (SRCH-16), cached the same way.
type DisabledSet = Arc<HashSet<String>>;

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
/// blended total. Both maps - and the disabled-command set - come back
/// shared behind an [`Arc`] from the store's generation + bucket cache, so
/// repeated keystrokes only bump refcounts. DB errors degrade to empty
/// signals: the store can never take search down.
pub fn rank_with(query: &str, items: &[SearchItem], config: RankConfig<'_>) -> Vec<ScoredItem> {
    rank_catalog(query, items, None, config, usize::MAX)
}

/// Immutable catalog with normalized search fields prepared once.
#[derive(Clone, Debug)]
pub struct PreparedCatalog {
    items: Vec<SearchItem>,
    fields: CatalogFields,
}

impl PreparedCatalog {
    pub fn new(items: Vec<SearchItem>) -> Self {
        let fields = CatalogFields::new(&items);
        Self { items, fields }
    }

    pub fn items(&self) -> &[SearchItem] {
        &self.items
    }

    /// Ranks at most `limit` rows with default sensitivity.
    pub fn rank(&self, query: &str, limit: usize) -> Vec<ScoredItem> {
        rank_catalog(
            query,
            &self.items,
            Some(&self.fields),
            RankConfig::new(),
            limit,
        )
    }

    /// Ranks at most `limit` rows under `config`, reusing the prepared
    /// fields.
    ///
    /// This is the hot keystroke path: unlike [`rank_with`] it neither
    /// rebuilds [`CatalogFields`] nor scores the whole catalog (the top-k
    /// selection cuts the sort from `n log n` to `n`). Learned signals
    /// (frecency, query picks, disabled commands) come from `config`
    /// exactly as in [`rank_with`].
    pub fn rank_with_config(
        &self,
        query: &str,
        config: RankConfig<'_>,
        limit: usize,
    ) -> Vec<ScoredItem> {
        rank_catalog(query, &self.items, Some(&self.fields), config, limit)
    }

    /// Ranks at most `limit` rows with the persistent learned-signal
    /// [`Store`] read at `now_unix_secs` (desktop/SRCH-02 hot path).
    ///
    /// Equivalent to [`Self::rank_with_config`] with
    /// [`RankConfig::with_store`], but named for the one call the shell
    /// makes per keystroke.
    pub fn rank_with_store(
        &self,
        query: &str,
        limit: usize,
        store: &Store,
        now_unix_secs: i64,
    ) -> Vec<ScoredItem> {
        self.rank_with_config(query, RankConfig::with_store(store, now_unix_secs), limit)
    }
}

fn rank_catalog(
    query: &str,
    items: &[SearchItem],
    prepared: Option<&CatalogFields>,
    config: RankConfig<'_>,
    limit: usize,
) -> Vec<ScoredItem> {
    if limit == 0 {
        return Vec::new();
    }
    let sensitivity = config.sensitivity;
    let parsed = parse_query(query);
    let min_score = sensitivity.min_score();
    if parsed.calculator {
        return vec![calculator_row(&parsed.raw, min_score)];
    }

    let (frecency_map, query_map) = learned_maps(query, &parsed, &config);
    let disabled = disabled_ids(&config);

    if let Some(term) = parsed.path_mode.as_deref() {
        let mut results = rank_path_mode(term, items, min_score, frecency_map.as_ref());
        results.truncate(limit);
        return results;
    }
    if parsed.tokens.is_empty() && parsed.ext_filter.is_none() {
        return rank_empty(
            items,
            min_score,
            frecency_map.as_ref(),
            disabled.as_ref(),
            limit,
        );
    }

    let fields;
    let catalog = match prepared {
        Some(prepared) => prepared,
        None => {
            fields = CatalogFields::new(items);
            &fields
        }
    };
    let tokens: Vec<_> = parsed
        .tokens
        .iter()
        .zip(&parsed.raw_tokens)
        .map(|(token, raw)| {
            let alternatives = expand_token(token);
            let max_typos = max_typos_for_len(token.len(), sensitivity);
            let gate = frizbee_gate(&alternatives, &catalog.texts, max_typos);
            ScoringToken {
                raw,
                alternatives,
                max_typos,
                gate,
            }
        })
        .collect();
    let short = parsed.is_short();
    // Tokens are already normalized by `parse_query`; joining with ASCII space
    // stays normalized without re-running `normalize()`.
    let whole = parsed.tokens.join(" ");
    let mut results = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let is_file = item.kind.is_file_tree();
        if short && is_file {
            continue;
        }
        // SRCH-16: only catalog rows (apps/commands/settings) can be user-
        // disabled. A file-tree id is a path, so hashing it against the
        // disabled set can never hit and is skipped; an empty set (the
        // default: nobody disabled anything) skips the hash entirely.
        if !disabled.is_empty() && !is_file && disabled.contains(&item.id) {
            continue;
        }
        if parsed
            .ext_filter
            .as_deref()
            .is_some_and(|ext| item.kind != ItemKind::File || item.extension != ext)
        {
            continue;
        }
        let learned_frecency = if frecency_map.is_empty() {
            0.0
        } else {
            frecency_map.get(&item.id).copied().unwrap_or(0.0)
        };
        let learned_query = if query_map.is_empty() {
            0.0
        } else {
            query_map.get(&item.id).copied().unwrap_or(0.0)
        };
        if let Some(breakdown) = score_item(
            item,
            &catalog.items[index],
            catalog,
            &tokens,
            &whole,
            short,
            min_score,
            learned_frecency,
            learned_query,
        ) {
            results.push((index, breakdown));
        }
    }
    finish_ranking(results, items, limit)
}

#[derive(Clone, Debug)]
struct FlatField {
    kind: FieldKind,
    text_index: usize,
    raw: String,
}

#[derive(Clone, Debug)]
struct ItemFields {
    range: std::ops::Range<usize>,
    title: String,
    exe_stem: Option<String>,
    aliases: Vec<String>,
    vendor: bool,
}

#[derive(Clone, Debug)]
struct CatalogFields {
    texts: Vec<FieldText>,
    fields: Vec<FlatField>,
    items: Vec<ItemFields>,
}

impl CatalogFields {
    fn new(items: &[SearchItem]) -> Self {
        let mut fields = Vec::with_capacity(items.len().saturating_mul(4));
        let mut text_positions: HashMap<String, usize> =
            HashMap::with_capacity(items.len().saturating_mul(3));
        let mut texts = Vec::with_capacity(items.len().saturating_mul(3));
        let mut prepared = Vec::with_capacity(items.len());
        for item in items {
            let start = fields.len();
            let mut push = |kind, raw: &str, text: String| {
                if !raw.is_empty() {
                    let text_index = if let Some(&index) = text_positions.get(&text) {
                        index
                    } else {
                        let index = texts.len();
                        texts.push(FieldText::new(text.clone()));
                        text_positions.insert(text, index);
                        index
                    };
                    fields.push(FlatField {
                        kind,
                        text_index,
                        raw: raw.to_owned(),
                    });
                }
            };
            let title = normalize(&item.title);
            push(FieldKind::Title, &item.title, title.clone());
            // Exe-stem aliases have the Exe field's weight, but still count
            // as aliases when assigning an exact-match tier.
            let exe_stem = item
                .exe
                .as_deref()
                .map(|exe| normalize(exe.strip_suffix(".exe").unwrap_or(exe)));
            let aliases: Vec<_> = item
                .aliases
                .iter()
                .map(|alias| {
                    let normalized = normalize(alias);
                    if exe_stem.as_deref() != Some(normalized.as_str()) {
                        push(FieldKind::Alias, alias, normalized.clone());
                    }
                    normalized
                })
                .collect();
            let acron = acronym(&item.title);
            push(FieldKind::Acronym, &acron, acron.clone());
            for keyword in &item.keywords {
                push(FieldKind::Keyword, keyword, normalize(keyword));
            }
            if let Some(exe) = &item.exe {
                push(FieldKind::Exe, exe, normalize(exe));
            }
            push(
                FieldKind::Subtitle,
                &item.subtitle,
                normalize(&item.subtitle),
            );
            if let Some(path) = &item.path {
                push(FieldKind::Path, path, normalize(path));
            }
            prepared.push(ItemFields {
                range: start..fields.len(),
                title,
                exe_stem,
                aliases,
                vendor: item.is_under_vendor_dir(),
            });
        }
        Self {
            texts,
            fields,
            items: prepared,
        }
    }
}

#[derive(Clone, Debug)]
struct FieldText {
    normalized: String,
    // ASCII words only. Unicode fields always go through the full gate.
    words: Option<Vec<WordFingerprint>>,
}

impl FieldText {
    fn new(normalized: String) -> Self {
        let words = normalized.is_ascii().then(|| {
            normalized
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .filter(|word| word.len() >= 3)
                .map(WordFingerprint::new)
                .collect()
        });
        Self { normalized, words }
    }
}

#[derive(Clone, Copy, Debug)]
struct WordFingerprint {
    len: usize,
    letters: u128,
}

impl WordFingerprint {
    fn new(word: &str) -> Self {
        debug_assert!(word.is_ascii());
        Self {
            len: word.len(),
            letters: word
                .bytes()
                .fold(0, |letters, byte| letters | (1u128 << byte)),
        }
    }

    fn within(self, token: Self, typos: usize) -> bool {
        self.len.abs_diff(token.len) <= typos
            && (self.letters & !token.letters).count_ones() as usize <= typos
            && (token.letters & !self.letters).count_ones() as usize <= typos
    }
}

struct ScoringToken<'a> {
    raw: &'a str,
    alternatives: Vec<String>,
    max_typos: u16,
    gate: Vec<bool>,
}

/// Reads the SRCH-16 disabled-command set shared from the store's cache, or
/// an empty set without a store. Errors degrade to empty (search must
/// survive a broken DB).
fn disabled_ids(config: &RankConfig<'_>) -> DisabledSet {
    match config.store {
        Some(store) => store
            .disabled_commands_shared()
            .unwrap_or_else(|_| Arc::new(HashSet::new())),
        None => Arc::new(HashSet::new()),
    }
}

/// Reads the two bulk learned maps for `parsed.raw` (shared, never cloned),
/// or empty maps without a store. Errors degrade to empty (search must
/// survive a broken DB).
fn learned_maps(
    query: &str,
    _parsed: &ParsedQuery,
    config: &RankConfig<'_>,
) -> (SignalMap, SignalMap) {
    match config.store {
        Some(store) => {
            let frecency = store
                .frecency_map_shared(config.now_epoch_secs)
                .unwrap_or_else(|_| Arc::new(HashMap::new()));
            let learning = store
                .query_learning_map_shared(query, config.now_epoch_secs)
                .unwrap_or_else(|_| Arc::new(HashMap::new()));
            (frecency, learning)
        }
        None => (Arc::new(HashMap::new()), Arc::new(HashMap::new())),
    }
}

/// Scores one item against the query, or returns `None` when any token has
/// no match (multi-token AND, Pipeline 5).
// Ranking blends distinct item, query, and learned signals.
#[allow(clippy::too_many_arguments)]
fn score_item(
    item: &SearchItem,
    prepared: &ItemFields,
    catalog: &CatalogFields,
    tokens: &[ScoringToken<'_>],
    whole: &str,
    short: bool,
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

    for token in tokens {
        let mut token_best: Option<(FieldKind, crate::matching::TokenMatch, f64)> = None;
        for field_pos in prepared.range.clone() {
            let field = &catalog.fields[field_pos];
            if !token.gate[field.text_index] {
                continue;
            }
            let text = &catalog.texts[field.text_index].normalized;
            for alt in &token.alternatives {
                let matched = if field.kind == FieldKind::Acronym {
                    match_acronym(text, alt)
                } else {
                    match_token_against_field(
                        text,
                        alt,
                        &field.raw,
                        token.raw,
                        token.max_typos,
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

    let n = (tokens.len() as f64).max(1.0);
    let match_score = total_match / n;
    let position_bonus = total_pos / n;
    let typo_penalty = total_typo / n;
    let gap_penalty = total_gap / n;
    let length_penalty = total_len / n;

    let tier = tier_of(prepared, whole);
    let base_frecency = (item.frecency as f64 * 0.35).min(0.35);
    let frecency_contrib = base_frecency + learned_frecency;
    let type_prior = item.kind.type_prior();
    let popularity = item.popularity_prior as f64;
    let vendor_penalty = if prepared.vendor { -0.20 } else { 0.0 };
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
fn tier_of(item: &ItemFields, whole: &str) -> u8 {
    if item.aliases.iter().any(|alias| alias == whole) || item.exe_stem.as_deref() == Some(whole) {
        0
    } else if item.title == whole {
        1
    } else {
        2
    }
}

/// Frizbee candidate gate for one token: flattened field positions matched
/// by any synonym alternative.
fn frizbee_gate(alternatives: &[String], texts: &[FieldText], max_typos: u16) -> Vec<bool> {
    let mut out = vec![false; texts.len()];
    let ascii_query = alternatives.iter().all(|token| token.is_ascii());
    if max_typos == 0 && alternatives.len() == 1 {
        let token = &alternatives[0];
        if matches!(token.len(), 1..=2)
            && token.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && texts.iter().all(|text| text.words.is_some())
        {
            // Short ASCII scoring needs a contiguous match. The zero-typo
            // SIMD matcher accepts every such substring.
            return texts
                .iter()
                .map(|text| text.normalized.contains(token))
                .collect();
        }
    }

    let needles: Vec<_> = alternatives
        .iter()
        .filter(|token| ascii_query && max_typos > 0 && token.len() >= 3)
        .map(|token| WordFingerprint::new(token))
        .collect();
    let mut candidates = Vec::new();
    let mut positions = Vec::new();
    for (index, text) in texts.iter().enumerate() {
        // The scorer only accepts contiguous matches or edits within a
        // single word. Each edit changes length and each side's set of
        // distinct characters by at most one. Keep the union of candidates
        // across alternatives because the SIMD gate itself is also a union.
        let eligible = !ascii_query
            || text.words.as_ref().is_none_or(|words| {
                alternatives
                    .iter()
                    .any(|token| text.normalized.contains(token))
                    || needles.iter().any(|&token| {
                        words
                            .iter()
                            .any(|&word| word.within(token, usize::from(max_typos)))
                    })
            });
        if eligible {
            candidates.push(text.normalized.as_str());
            positions.push(index);
        }
    }
    if candidates.is_empty() {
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
                .casing(CaseMatching::Ignore)
                .sort(SortStrategy::IndexAsc),
        );
        for hit in matcher.match_list(&candidates) {
            out[positions[hit.index as usize]] = true;
        }
    }
    out
}

/// Whether a query is an arithmetic/currency expression that should surface
/// the calculator instead of fuzzy noise.
pub fn is_calculator_query(query: &str) -> bool {
    if !query.bytes().any(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let lower = normalize(query);
    let currencies = [
        "usd", "eur", "gbp", "chf", "cad", "aud", "nzd", "jpy", "cny", "inr", "krw",
    ];
    let has_currency = lower
        .split_whitespace()
        .any(|token| currencies.contains(&token));
    let has_operator = lower.chars().any(|ch| "+*/^%()=<>|".contains(ch));
    let has_conversion_word = lower
        .split_whitespace()
        .any(|token| matches!(token, "in" | "to" | "from"));
    let all_digit_tokens = lower
        .split_whitespace()
        .any(|token| token.bytes().all(|byte| byte.is_ascii_digit()));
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
    limit: usize,
) -> Vec<ScoredItem> {
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if item.kind.is_file_tree() {
            continue;
        }
        if !disabled.is_empty() && disabled.contains(&item.id) {
            continue;
        }
        let base = (item.frecency as f64 * 0.35).min(0.35);
        let learned = if frecency_map.is_empty() {
            0.0
        } else {
            frecency_map.get(&item.id).copied().unwrap_or(0.0)
        };
        let frecency_contrib = base + learned;
        let total = frecency_contrib + item.kind.type_prior() + item.popularity_prior as f64;
        out.push((
            index,
            ScoreBreakdown {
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
        ));
    }
    finish_ranking(out, items, limit)
}

fn finish_ranking(
    mut scores: Vec<(usize, ScoreBreakdown)>,
    items: &[SearchItem],
    limit: usize,
) -> Vec<ScoredItem> {
    let compare = |a: &(usize, ScoreBreakdown), b: &(usize, ScoreBreakdown)| {
        compare_scores(&items[a.0], &a.1, &items[b.0], &b.1).then_with(|| a.0.cmp(&b.0))
    };
    if limit < scores.len() {
        scores.select_nth_unstable_by(limit, compare);
        scores.truncate(limit);
    }
    scores.sort_unstable_by(compare);
    scores
        .into_iter()
        .map(|(index, breakdown)| ScoredItem {
            item: items[index].clone(),
            breakdown,
        })
        .collect()
}

/// Sorts best-first: tier asc, total desc, then match score, then title/id.
fn sort_results(results: &mut [ScoredItem]) {
    results.sort_by(|a, b| compare_scores(&a.item, &a.breakdown, &b.item, &b.breakdown));
}

fn compare_scores(
    a_item: &SearchItem,
    a: &ScoreBreakdown,
    b_item: &SearchItem,
    b: &ScoreBreakdown,
) -> std::cmp::Ordering {
    a.tier
        .cmp(&b.tier)
        .then_with(|| b.total.total_cmp(&a.total))
        .then_with(|| b.match_score.total_cmp(&a.match_score))
        .then_with(|| a_item.title.cmp(&b_item.title))
        .then_with(|| a_item.id.cmp(&b_item.id))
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

    #[test]
    fn prepared_ranking_preserves_top_rows_and_tie_order() {
        let mut catalog = items();
        catalog.extend([
            SearchItem::new("same", "Stra?e", ItemKind::App).subtitle("first"),
            SearchItem::new("same", "Stra?e", ItemKind::App).subtitle("second"),
        ]);
        let prepared = PreparedCatalog::new(catalog.clone());
        for query in [
            "",
            "a",
            "ar",
            "hdr",
            "vsc",
            "shutdown",
            "strasse",
            "ext:pdf",
            "%appdata%",
            "2+2",
        ] {
            let all = rank(query, &catalog);
            for limit in [0, 1, 2, 8, usize::MAX] {
                assert_eq!(
                    prepared.rank(query, limit),
                    all.iter().take(limit).cloned().collect::<Vec<_>>(),
                    "{query:?}, limit {limit}"
                );
            }
        }
    }

    /// SRCH-02 / Track 2: `rank_with_config` + `rank_with_store` reuse the
    /// prepared fields and the top-k budget while producing exactly the
    /// `rank_with` rows truncated to `limit`.
    #[test]
    fn prepared_rank_with_store_matches_rank_with_then_truncate() {
        let catalog = PreparedCatalog::new(items());
        let store = Store::open_in_memory().unwrap();
        store.record_pick("a", "toggle-hdr", 10_000).unwrap();
        let config = RankConfig::with_store(&store, 10_000);
        for query in ["", "a", "hdr", "ext:pdf", "%appdata%", "2+2"] {
            let all = rank_with(query, catalog.items(), config.clone());
            for limit in [0, 1, 2, 8, usize::MAX] {
                let expected: Vec<_> = all.iter().take(limit).cloned().collect();
                assert_eq!(
                    catalog.rank_with_store(query, limit, &store, 10_000),
                    expected,
                    "rank_with_store {query:?}, limit {limit}"
                );
                assert_eq!(
                    catalog.rank_with_config(query, config.clone(), limit),
                    expected,
                    "rank_with_config {query:?}, limit {limit}"
                );
            }
        }
    }

    /// Track 2: the desktop hot path must pass the prepared fields (no
    /// per-keystroke rebuild) *and* see the learned signals, in one call.
    #[test]
    fn rank_with_store_carries_learned_signals_through_prepared_catalog() {
        let set = vec![
            SearchItem::new("arc", "Arc", ItemKind::App)
                .frecency(1.0)
                .popularity_prior(0.10),
            SearchItem::new("av", "Application Verifier (WOW)", ItemKind::App)
                .popularity_prior(-0.15),
        ];
        let catalog = PreparedCatalog::new(set);
        let store = Store::open_in_memory().unwrap();
        assert_eq!(
            catalog.rank_with_store("a", 30, &store, 5_000)[0].title(),
            "Arc"
        );
        store.record_pick("a", "av", 5_000).unwrap();
        let learned = catalog.rank_with_store("a", 30, &store, 5_000);
        assert_eq!(learned[0].title(), "Application Verifier (WOW)");
        assert!((learned[0].breakdown.query_learning - 0.50).abs() < 1e-9);
    }

    /// Track 2 timing probe for the keystroke path (no assertions, ignored
    /// by default so `cargo test` stays fast and deterministic).
    ///
    /// ```text
    /// cargo test -p zug-search --release --lib hot_path_timing -- --ignored --nocapture
    /// ```
    ///
    /// Compares the old desktop call (`rank_with` on the raw slice, limit
    /// `usize::MAX`, then `take`) with the new one
    /// ([`PreparedCatalog::rank_with_store`] with a top-k limit) over a
    /// 5 000-item synthetic catalog, which is the size of a real desktop
    /// catalog (apps + system + window commands + quicklinks + built-ins +
    /// Settings pages).
    #[test]
    #[ignore = "timing probe, run explicitly with --ignored --nocapture"]
    fn hot_path_timing() {
        let catalog: Vec<SearchItem> = (0..5_000)
            .map(|n| {
                let title = format!("Application {n} Tool");
                let mut item = SearchItem::new(format!("item-{n}"), title, ItemKind::App)
                    .keywords([format!("app{n}"), "tool".to_owned()])
                    .frecency((n % 10) as f32 / 10.0);
                item.popularity_prior = 0.02;
                item
            })
            .collect();
        let prepared = PreparedCatalog::new(catalog.clone());
        let store = Store::open_in_memory().unwrap();
        for n in 0..500 {
            store
                .record_pick("app", &format!("item-{n}"), 10_000)
                .unwrap();
        }
        let time = |label: &str, mut run: Box<dyn FnMut() -> usize>| {
            // Warm up, then average over 20 runs of the same keystroke.
            run();
            let start = std::time::Instant::now();
            let mut rows = 0;
            for _ in 0..20 {
                rows = run();
            }
            let per_call = start.elapsed().as_secs_f64() * 1000.0 / 20.0;
            println!("{label:<8} {per_call:>8.3} ms/call  ({rows} rows)");
        };
        time(
            "old",
            Box::new(|| {
                rank_with("app", &catalog, RankConfig::with_store(&store, 10_000))
                    .into_iter()
                    .take(30)
                    .count()
            }),
        );
        time(
            "new",
            Box::new(|| prepared.rank_with_store("app", 30, &store, 10_000).len()),
        );
    }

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
