---
id: SRCH-02
title: Ranking with learned frecency per query
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: hydrogen-design
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: []
raycast_tier: Free
---

# SRCH-02 — Ranking with learned frecency per query

## Raycast behaviour (parity target)
Order: exact alias > alias prefix > title fuzzy score > subtitle/keyword > frecency. Learns per query/prefix; 'Reset Ranking' action.

## Our spec
One blended score (match quality × field weight + frecency + query-learning), but hard tiers for exact alias / exact title. Single-char queries rank mostly by frecency + popularity prior (fixes Raycast showing 'Application Verifier (WOW)' for 'a').

## Windows API / hook
-

## Rust crates
rusqlite

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-02.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator design (`hydrogen-design`, 2026-11-16):
  - Persist per-item frecency (`0.5^(age_days/7)`, 7-day half-life, capped at `0.35`) and `(query_prefix -> item_id)` pick counts (up to `0.50`, 30-day half-life decay) in SQLite WAL (`rusqlite` bundled per `docs/spec/stack.md`) inside `zug-search::store` (isolated to `%LOCALAPPDATA%\ZugLab\<name>` in lab mode; in-memory `Connection::open_in_memory()` supported for unit tests).
  - Record launches for every non-empty prefix up to the full typed query (`"t"`, `"te"`, etc. when picking `X` on `"te"`), expose `'Reset Ranking'` per-item & global reset, and inject current `now_epoch_secs` (`FakeClock` in lab, never wall time in tests).
  - Keep hard rerank tiers intact (`Tier 0` exact alias > `Tier 1` exact title / alias prefix > `Tier 2` blended score), ensure single-char queries rank mostly by frecency + query learning + popularity prior (keeping obscure tools like `Application Verifier (WOW)` below `Arc` for `"a"`), and keep all 14 `tests/ranking.toml` cases green.
- Worker evidence (2026-11-16, `feat/srch-02-frecency`):
  - `zug_search::store::Store` (`crates/zug-search/src/store.rs`): `open_in_memory()` + `open_on_disk()` (WAL, `PRAGMA journal_mode=WAL`), tables `frecency_uses` + `query_picks`, `record_pick(query, item_id, now_epoch_secs)` expanding every non-empty prefix, contributions `frecency_contribution` (cap `0.35`, 7-day half-life) + `query_learning_contribution` (cap `0.50`, 30-day half-life), bulk `frecency_map`/`query_learning_map` (one scan per keystroke), `reset_item`/`reset_all`. Unit tests: `single_recent_pick_saturates_frecency_cap`, `frecency_half_life_is_seven_days`, `record_pick_propagates_every_prefix`, `query_learning_half_life_is_thirty_days`, `empty_query_records_frecency_only`, `reset_item_and_reset_all_clear_signals`, `bulk_maps_match_scalar_lookups`, `on_disk_store_persists_across_reopen`, `empty_item_id_is_rejected`.
  - Wired into `RankConfig`/`rank_with` (`crates/zug-search/src/rank.rs`): `RankConfig<'a> { sensitivity, store: Option<&Store>, now_epoch_secs }` + `with_store`/`with_store_and_sensitivity`; learned maps added to Tier 2 + empty-query totals (path mode gets learned frecency); DB errors degrade to empty signals. Tests: `learned_pick_flips_single_char_winner_and_reset_restores_it` (Arc -> Application Verifier (WOW) after one `"a"` pick, `query_learning=0.50`/`frecency=0.35`, reset restores Arc), `pick_on_te_boosts_both_te_and_t`, `learned_frecency_moves_empty_recents`.
  - `cargo test -p zug-search`: 32 lib + 3 ranking (`ranking_toml_cases_pass` covers all 14 cases) green. `cargo xtask lab --filter srch-02`: `top="Arc"`, `not_in_top` obscure tools excluded, `lint=clean`, `keystroke_to_results_ms=7.1 < 8`. Contact sheet `target/lab/run-19264/contact-sheet.png` reviewed vs `docs/reference/raycast-01.png` + `design-tokens.toml` (navy-black/blue, 56/40px rhythm, Quick AI hint).
  - Decision: learned contributions add to the fixture baseline (each capped individually `0.35`/`0.50`); production baseline is `0` so the total stays capped. Deviation: `open_on_disk` requires the parent dir to exist (lab caller creates `%LOCALAPPDATA%\ZugLab\<name>`); no dir creation inside `zug-search`.
