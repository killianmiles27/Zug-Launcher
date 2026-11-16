---
id: CALC-05
title: Weather / flights / travel time
area: Calculator
priority: P3
phase: 5
status: not-started
depends_on: [SRCH-01]
crate: zug-calc
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [weather]
raycast_tier: Free
---

# CALC-05 — Weather / flights / travel time

## Raycast behaviour (parity target)
weather in London, flight BA1444, time from Paris to Lyon.

## Our spec
Weather via Open-Meteo (keyless). Flights: skip or user API key.

## Windows API / hook
-

## Rust crates
reqwest

## Verify by
Unit tables + lab scenario

## Done when
- [ ] Every example query in the Raycast column returns the right result in unit tests
- [ ] lab/scenarios/calc-05.toml shows the result card
- [ ] ui-lint clean

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
