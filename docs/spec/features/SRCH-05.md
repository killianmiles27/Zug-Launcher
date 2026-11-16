---
id: SRCH-05
title: Suggestions section (empty query)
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

# SRCH-05 — Suggestions section (empty query)

## Raycast behaviour (parity target)
Shows suggested apps (e.g. PowerPoint, Teams, Excel) under Favorites.

## Our spec
Suggestions = top frecency for current hour-of-day/weekday + running-app awareness. Max 5.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-05.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
