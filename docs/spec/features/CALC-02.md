---
id: CALC-02
title: "Units & conversions"
area: Calculator
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-calc
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [convert]
raycast_tier: Free
---

# CALC-02 — Units & conversions

## Raycast behaviour (parity target)
Lengths, data, rem→px, dBm, music notes→Hz, transfer time, etc.

## Our spec
Same via fend's unit database.

## Windows API / hook
-

## Rust crates
fend-core

## Verify by
Unit tables + lab scenario

## Done when
- [ ] Every example query in the Raycast column returns the right result in unit tests
- [ ] lab/scenarios/calc-02.toml shows the result card
- [ ] ui-lint clean

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
