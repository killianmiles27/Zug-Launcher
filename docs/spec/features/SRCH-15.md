---
id: SRCH-15
title: Recent files when query empty
area: Root search
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: []
raycast_tier: Free
---

# SRCH-15 — Recent files when query empty

## Raycast behaviour (parity target)
Recently used files appear when empty.

## Our spec
Same (from our own open history + Windows Recent folder).

## Windows API / hook
FOLDERID_Recent (.lnk files)

## Rust crates
lnk

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-15.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
