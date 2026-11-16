---
id: SRCH-03
title: Search sensitivity (High / Medium / Low)
area: Root search
priority: P1
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: hydrogen-design
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [fuzzy, strict]
raycast_tier: Free
---

# SRCH-03 — Search sensitivity (High / Medium / Low)

## Raycast behaviour (parity target)
Settings > Launcher > Root Search Sensitivity.

## Our spec
Same three presets mapping to min-score threshold + max typos. Default stricter than Raycast Low to kill noise like 'Show or Hide File Extensions' for 'sleep'.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-03.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator design (`hydrogen-design`, 2026-11-16):
  - Check existing `Sensitivity` enum in `crates/zug-search/src/score.rs` (`High`, `Medium`, `Low`, default `Medium`) and align presets directly with `docs/spec/fuzzy-search.md`:
    - `High` (strictest): min-score threshold `0.55`, `max_typos = 0`.
    - `Medium` (default): min-score threshold `0.40`, `max_typos = table` (`0` for len<=3, `1` for 4..=7, `2` for 8+).
    - `Low` (lenient): min-score threshold `0.25`, `max_typos = table + 1`.
  - Wire sensitivity preset into `zug-config` / launcher settings state so changing Settings -> Launcher -> Root Search Sensitivity (`High` / `Medium` / `Low`) updates live root search immediately and proves `High`/`Medium` suppress scattered-letter noise (e.g. `"sleep"` -> `"Show or Hide File Extensions"`), with unit tests + `tests/ranking.toml` + `lab/scenarios/srch-03.toml`.
- Worker evidence (2026-11-16, `feat/srch-02-frecency`):
  - `Sensitivity` (`crates/zug-search/src/score.rs`): `min_score` `0.55`/`0.40`/`0.25` (already present, pinned by `sensitivity_presets_match_the_spec_table`) + new `max_typos_for_len` (`0` / table / table+1, `sensitivity_max_typos_match_the_spec_table`) + `as_str`/`from_label`/`FromStr`/`Display` for the Settings UI. `matching::max_typos_for_len` already implemented the same table; both now agree.
  - Tests: `sleep_suppresses_scattered_letters_in_high_and_medium` (`"sleep"` -> `"Sleep"` first, `"Show or Hide File Extensions"` absent in High+Medium), `typo_budget_follows_sensitivity` (`"tems"` matches Medium/Low, empty in High).
  - `cargo test -p zug-search` green (incl. all 14 `tests/ranking.toml` cases). `cargo xtask lab --filter srch-03` (Medium default live): `top="Sleep"`, `not_in_top` n=10 excludes `"Show or Hide File Extensions"`, `lint=clean`, `keystroke_to_results_ms=6.5 < 8`. Contact sheet `target/lab/run-20388/contact-sheet.png` reviewed (sleep-query shows Sleep/Hibernate/Sleep Displays/Change When..., no scattered-letter noise).
  - Deviation: the Settings -> Launcher wiring lives outside `zug-search` (owned paths forbid `zug-config`/`zug-app` edits), so this branch ships the preset API (`RankConfig::with_sensitivity`, `Sensitivity::from_label`) + tests; the coordinator wires the live toggle to `zug-config` in the follow-up. Default stays Medium.
