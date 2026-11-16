---
id: SRCH-06
title: Aliases
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [alias, nickname]
raycast_tier: Free
---

# SRCH-06 — Aliases

## Raycast behaviour (parity target)
Assign alias; exact alias wins; alias shown as tag; alias+space focuses first argument.

## Our spec
Same; multiple aliases per item; aliases also usable inside extensions' lists.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-06.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
