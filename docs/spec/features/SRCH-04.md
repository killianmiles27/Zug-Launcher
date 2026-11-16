---
id: SRCH-04
title: Favorites section
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [pin, favourite]
raycast_tier: Free
---

# SRCH-04 — Favorites section

## Raycast behaviour (parity target)
Favorites shown at top when search is empty; Ctrl+F add; Ctrl+Shift+↑/↓ reorder.

## Our spec
Same + favorites also appear as icon strip in compact mode.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-04.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
