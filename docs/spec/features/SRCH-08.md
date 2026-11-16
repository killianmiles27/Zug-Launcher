---
id: SRCH-08
title: Command arguments (up to 3)
area: Root search
priority: P0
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

# SRCH-08 — Command arguments (up to 3)

## Raycast behaviour (parity target)
Text, password, dropdown args inline in the search bar; ←/→ move between them.

## Our spec
Same; Tab also moves between args when an arg is focused (Tab goes to Quick AI only from plain query).

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-08.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
