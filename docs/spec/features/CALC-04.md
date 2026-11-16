---
id: CALC-04
title: "Time zones & dates"
area: Calculator
priority: P1
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-calc
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [timezone, date math]
raycast_tier: Free
---

# CALC-04 — Time zones & dates

## Raycast behaviour (parity target)
5pm ldn in sf, time in tokyo, days until, durations, workdays.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
chrono, chrono-tz

## Verify by
Unit tables + lab scenario

## Done when
- [ ] Every example query in the Raycast column returns the right result in unit tests
- [ ] lab/scenarios/calc-04.toml shows the result card
- [ ] ui-lint clean

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
