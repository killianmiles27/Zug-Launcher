---
id: SRCH-12
title: "Quick-select by number (Ctrl+1..9, numpad)"
area: Root search
priority: P1
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: []
raycast_tier: Free
---

# SRCH-12 — Quick-select by number (Ctrl+1..9, numpad)

## Raycast behaviour (parity target)
Number hotkeys incl. numpad.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-12.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
