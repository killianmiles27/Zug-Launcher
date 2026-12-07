//! Deterministic zero-dependency property tests for historical `zug-search`
//! bugs (BUG-07: PreparedCatalog equivalence, comparator total order, bounded
//! decaying learned signals, Store cache linearizability; BUG-21a: multibyte
//! char-boundary matching).

use std::collections::HashSet;

use zug_search::{
    rank, rank_with, ItemKind, PreparedCatalog, RankConfig, SearchItem, Sensitivity, Store,
    FRECENCY_CAP, QUERY_LEARNING_CAP,
};

struct SplitMix64(u64);

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn usize_range(&mut self, lo: usize, hi: usize) -> usize {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() as usize % (hi - lo + 1))
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next_u64() as usize) % items.len()]
    }
}

fn build_random_catalog(rng: &mut SplitMix64, count: usize) -> Vec<SearchItem> {
    const TITLES: &[&str] = &[
        "Arc",
        "Visual Studio Code",
        "Toggle HDR",
        "Sleep",
        "Application Verifier",
        "Authorization Manager",
        "Launcher Hotkey",
        "Application Hotkey Action",
        "Wi-Fi Settings",
        "Résumé — Draft",
        "名前.txt",
        "🚀 Launch",
        "a",
        "  Leading Space",
    ];
    const KINDS: &[ItemKind] = &[
        ItemKind::App,
        ItemKind::Command,
        ItemKind::Setting,
        ItemKind::File,
        ItemKind::Folder,
    ];
    const KEYWORDS: &[&str] = &["code", "hdr", "net", "wifi", "hotkey", "browser", "edit"];

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let title = (*rng.pick(TITLES)).to_owned();
        let kind = *rng.pick(KINDS);
        let frecency = (rng.next_u64() % 200) as f32 / 100.0;
        let kw_count = rng.usize_range(0, 2);
        let keywords: Vec<String> = (0..kw_count)
            .map(|_| (*rng.pick(KEYWORDS)).to_owned())
            .collect();
        let mut item = SearchItem::new(format!("item-{i}"), title, kind)
            .subtitle(format!("Sub {i}"))
            .keywords(keywords)
            .frecency(frecency);
        if kind == ItemKind::File {
            item = item
                .path(format!(r"C:\Users\me\Docs\file_{i}.rs"))
                .extension("rs");
        }
        out.push(item);
    }
    out
}

/// BUG-07a: `PreparedCatalog::rank_with_config` must be observationally
/// identical (same IDs, tiers, totals, match scores) to `rank_with` + truncate.
#[test]
fn prop_prepared_catalog_equals_reference_top_k() {
    const QUERIES: &[&str] = &[
        "", "a", "vsc", "code", "hdr", "sleep", "hotkey", "wifi", "ext:rs", "2+2", "é", "名前",
        "launch", "a b",
    ];
    const SENSITIVITIES: &[Sensitivity] =
        &[Sensitivity::Low, Sensitivity::Medium, Sensitivity::High];

    let mut rng = SplitMix64::new(0xB007_0007);
    for case in 0..120 {
        let n = rng.usize_range(1, 30);
        let items = build_random_catalog(&mut rng, n);
        let prepared = PreparedCatalog::new(items.clone());
        let query = *rng.pick(QUERIES);
        let sensitivity = *rng.pick(SENSITIVITIES);
        let limit = rng.usize_range(0, n);

        let cfg_ref = RankConfig::with_sensitivity(sensitivity);
        let mut expected = rank_with(query, &items, cfg_ref);
        expected.truncate(limit);

        let cfg_fast = RankConfig::with_sensitivity(sensitivity);
        let actual = prepared.rank_with_config(query, cfg_fast, limit);

        assert_eq!(
            actual.len(),
            expected.len(),
            "case={case} query={query:?} limit={limit}: length mismatch"
        );
        for (idx, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
            assert_eq!(
                a.item.id, e.item.id,
                "case={case} query={query:?} pos={idx}: id mismatch"
            );
            assert_eq!(a.breakdown.tier, e.breakdown.tier);
            assert_eq!(a.breakdown.total.to_bits(), e.breakdown.total.to_bits());
            assert_eq!(
                a.breakdown.match_score.to_bits(),
                e.breakdown.match_score.to_bits()
            );
        }
    }
}

/// BUG-07b: Ranking output IDs must be deterministic across input permutations
/// when titles/IDs are distinct, and re-ranking the output must be idempotent.
#[test]
fn prop_ranking_is_permutation_independent_and_idempotent() {
    let mut rng = SplitMix64::new(0x0DDF_0007);
    for case in 0..80 {
        let n = rng.usize_range(2, 20);
        let mut items = build_random_catalog(&mut rng, n);
        // Make titles distinct so tie-breaking never depends on input index.
        for (i, item) in items.iter_mut().enumerate() {
            item.title = format!("{} #{i}", item.title);
        }
        let query = *rng.pick(&["a", "hdr", "code", "hotkey", "sleep", ""]);
        let baseline: Vec<String> = rank(query, &items).into_iter().map(|r| r.item.id).collect();

        // Fisher-Yates shuffle.
        let mut shuffled = items.clone();
        for i in (1..shuffled.len()).rev() {
            let j = rng.usize_range(0, i);
            shuffled.swap(i, j);
        }
        let permuted: Vec<String> = rank(query, &shuffled)
            .into_iter()
            .map(|r| r.item.id)
            .collect();
        assert_eq!(
            baseline, permuted,
            "case={case} query={query:?}: order depended on input permutation"
        );

        // Idempotence: ranking the ranked items again yields the exact same order.
        let reranked_input: Vec<SearchItem> =
            rank(query, &items).into_iter().map(|r| r.item).collect();
        let reranked: Vec<String> = rank(query, &reranked_input)
            .into_iter()
            .map(|r| r.item.id)
            .collect();
        assert_eq!(baseline, reranked, "case={case}: ranking not idempotent");
    }
}

/// BUG-07c + Store cache linearizability: learned frecency & query learning
/// stay within their caps, decay monotonically, and Store's generation-tracked
/// cache always matches fresh reads after arbitrary mutations.
#[test]
fn prop_store_learned_signals_bounded_and_cache_linearizable() {
    let mut rng = SplitMix64::new(0xCACE_0007);
    let ids = ["arc", "vscode", "hdr", "sleep", "calc"];
    let queries = ["", "a", "ar", "arc", "hd", "vs"];

    for case in 0..40 {
        let store = Store::open_in_memory().unwrap();
        let mut disabled_model: HashSet<String> = HashSet::new();
        let mut now: i64 = 1_700_000_000;

        for _step in 0..25 {
            match rng.usize_range(0, 5) {
                0..=2 => {
                    let id = *rng.pick(&ids);
                    let q = *rng.pick(&queries);
                    now += rng.usize_range(0, 60) as i64;
                    store.record_pick(q, id, now).unwrap();
                }
                3 => {
                    let id = *rng.pick(&ids);
                    let enabled = rng.usize_range(0, 1) == 1;
                    store.set_command_enabled(id, enabled).unwrap();
                    if enabled {
                        disabled_model.remove(id);
                    } else {
                        disabled_model.insert(id.to_owned());
                    }
                }
                4 => {
                    let id = *rng.pick(&ids);
                    store.reset_item(id).unwrap();
                }
                _ => {
                    store.reset_all().unwrap();
                }
            }

            // Read twice at same timestamp to exercise cache hit path.
            let m1 = store.frecency_map(now).unwrap();
            let m2 = store.frecency_map(now).unwrap();
            assert_eq!(m1, m2, "case={case}: cached frecency_map diverged");

            for (id, &val) in &m1 {
                assert!(
                    (0.0..=FRECENCY_CAP + 1e-12).contains(&val) && val.is_finite(),
                    "case={case} id={id}: frecency {val} out of [0, {FRECENCY_CAP}]"
                );
                // Decay monotonicity: 7 days later must be <= now.
                let later = store.frecency_contribution(id, now + 7 * 86_400).unwrap();
                assert!(
                    later <= val + 1e-12,
                    "case={case} id={id}: frecency grew with age ({val} -> {later})"
                );
            }

            for q in &queries {
                let qm = store.query_learning_map(q, now).unwrap();
                for &val in qm.values() {
                    assert!(
                        (0.0..=QUERY_LEARNING_CAP + 1e-12).contains(&val) && val.is_finite(),
                        "case={case} q={q:?}: query learning {val} out of bounds"
                    );
                }
            }

            let mut expected_disabled: Vec<String> = disabled_model.iter().cloned().collect();
            expected_disabled.sort();
            let got_disabled = store.disabled_command_ids().unwrap();
            let got_disabled_cached = store.disabled_command_ids().unwrap();
            assert_eq!(got_disabled, expected_disabled);
            assert_eq!(got_disabled_cached, expected_disabled);
        }
    }
}

/// BUG-21a: Multibyte Unicode titles and queries must never panic in matching
/// or `position_bonus` and must always produce finite scores.
#[test]
fn prop_multibyte_matching_never_panics_and_produces_finite_scores() {
    const FIELDS: &[&str] = &[
        "a",
        "a—b",
        "é’s",
        "🚀🚀",
        " — ",
        "a b c",
        "Café — Résumé",
        "名前—テスト",
        "“quoted”",
    ];
    const QUERIES: &[&str] = &["a", "b", "s", "'", "é", "—", "🚀", "名", "cafe", "test"];

    let items: Vec<SearchItem> = FIELDS
        .iter()
        .enumerate()
        .map(|(i, title)| SearchItem::new(format!("u-{i}"), *title, ItemKind::App))
        .collect();
    let prepared = PreparedCatalog::new(items.clone());

    for &q in QUERIES {
        let r1 = rank(q, &items);
        let r2 = prepared.rank(q, items.len());
        assert_eq!(r1.len(), r2.len());
        for row in &r1 {
            assert!(
                row.breakdown.total.is_finite() && row.breakdown.position_bonus.is_finite(),
                "non-finite score for query={q:?} title={:?}",
                row.item.title
            );
        }
    }
}
