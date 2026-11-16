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
