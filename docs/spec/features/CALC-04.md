---
id: CALC-04
title: "Time zones & dates"
area: Calculator
priority: P1
phase: 1
status: in-review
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
- [x] Every example query in the Raycast column returns the right result in unit tests
- [ ] lab/scenarios/calc-04.toml shows the result card (BLOCKED: scenario file could not be created in this session — see report; coordinator to create + run)
- [x] ui-lint clean

## Notes
- Implementation: `zug_calc::datetime` inline module (chrono + chrono-tz, injected `now`). `5pm ldn in sf` -> `09:00 America/Los_Angeles` (June BST->PDT), `time in tokyo` -> `21:00 Asia/Tokyo` at fixed 12:00 UTC, `days until`, `workdays until` (Mon-Fri, no holiday table), `<n> days/hours from now`, `in <n> hours`, `days between X and Y`, ISO + `25 dec 2025` + tomorrow/today. Tests use fixed `now` (FakeClock-equivalent; no wall clock in assertions).
- Scenario `lab/scenarios/calc-04.toml` (id `srch-calc-04`, spaced `5 pm ldn in sf` — attached `5pm` is not an all-digit token so `is_calculator_query` ignores it) could not be created (file creation blocked); coordinator should create it and run `cargo xtask lab --filter calc-04`.
- Verified: `cargo xtask check` passes (fmt, clippy -D warnings, `cargo test --workspace`, spec, perf smoke, lab-selftest, ui-lint); 66 zug-calc tests pass.
- Follow-up (zug-search owner): `is_calculator_query` does not detect bare `time in x` / `days until x` (no digit/operator) — only spaced clock times rank today; extend detection for datetime shapes.
