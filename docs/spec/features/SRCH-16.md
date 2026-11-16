---
id: SRCH-16
title: "Command management (disable, reset ranking, copy deeplink)"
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

# SRCH-16 — Command management (disable, reset ranking, copy deeplink)

## Raycast behaviour (parity target)
Actions: Disable Command, Reset Ranking, Copy Deeplink, Assign Hotkey/Alias.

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
- [ ] lab/scenarios/srch-16.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
