---
id: SRCH-10
title: Action Panel (Ctrl+K)
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [actions]
raycast_tier: Free
---

# SRCH-10 — Action Panel (Ctrl+K)

## Raycast behaviour (parity target)
Contextual actions, filterable by typing, with shortcuts shown; Enter primary, Ctrl+Enter secondary, Ctrl+Shift+Enter tertiary.

## Our spec
Same visual; actions fuzzy-searchable; sub-menus; actions show their shortcut chips.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-10.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
