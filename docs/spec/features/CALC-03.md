---
id: CALC-03
title: Currency conversion
area: Calculator
priority: P1
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-calc
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [exchange rate]
raycast_tier: Free
---

# CALC-03 — Currency conversion

## Raycast behaviour (parity target)
100 usd in gbp, shorthands (10K, won, zl).

## Our spec
Daily rates from a free API (e.g. ECB via frankfurter); cached offline.

## Windows API / hook
-

## Rust crates
reqwest

## Verify by
Unit tables + lab scenario

## Done when
- [ ] Every example query in the Raycast column returns the right result in unit tests
- [ ] lab/scenarios/calc-03.toml shows the result card
- [ ] ui-lint clean

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
