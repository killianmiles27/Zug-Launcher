---
id: SRCH-03
title: Search sensitivity (High / Medium / Low)
area: Root search
priority: P1
phase: 1
status: not-started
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
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-03.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator design (`hydrogen-design`, 2026-11-16):
  - Check existing `Sensitivity` enum in `crates/zug-search/src/score.rs` (`High`, `Medium`, `Low`, default `Medium`) and align presets directly with `docs/spec/fuzzy-search.md`:
    - `High` (strictest): min-score threshold `0.55`, `max_typos = 0`.
    - `Medium` (default): min-score threshold `0.40`, `max_typos = table` (`0` for len<=3, `1` for 4..=7, `2` for 8+).
    - `Low` (lenient): min-score threshold `0.25`, `max_typos = table + 1`.
  - Wire sensitivity preset into `zug-config` / launcher settings state so changing Settings -> Launcher -> Root Search Sensitivity (`High` / `Medium` / `Low`) updates live root search immediately and proves `High`/`Medium` suppress scattered-letter noise (e.g. `"sleep"` -> `"Show or Hide File Extensions"`), with unit tests + `tests/ranking.toml` + `lab/scenarios/srch-03.toml`.
