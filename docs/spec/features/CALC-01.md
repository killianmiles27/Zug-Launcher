---
id: CALC-01
title: Inline calculator
area: Calculator
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-calc
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [math, calc]
raycast_tier: Free
---

# CALC-01 — Inline calculator

## Raycast behaviour (parity target)
Math, functions, trig, percentages, fractions, base conversion (≤36), rounding, compound interest; history (3 months); swap units; copy/paste answer.

## Our spec
Same in root search with live result card. Arbitrary precision. Ctrl+Enter pastes, Enter copies.

## Windows API / hook
-

## Rust crates
fend-core (unit-aware) or own parser

## Verify by
Unit tables + lab scenario

## Done when
- [ ] Every example query in the Raycast column returns the right result in unit tests
- [ ] lab/scenarios/calc-01.toml shows the result card
- [ ] ui-lint clean

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
