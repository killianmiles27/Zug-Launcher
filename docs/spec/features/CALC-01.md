---
id: CALC-01
title: Inline calculator
area: Calculator
priority: P0
phase: 1
status: in-review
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
- [x] Every example query in the Raycast column returns the right result in unit tests
- [x] lab/scenarios/calc-01.toml shows the result card
- [x] ui-lint clean

## Notes
- Worker evidence (branch `feat/calc-01-units`, model `muse/muse-ember-1.0:max`).
  Crate `crates/zug-calc` implements `Calculator::evaluate` over `fend-core`
  (arbitrary precision) with a Raycast-ergonomic pre-normalizer
  (`crates/zug-calc/src/normalize.rs`), rolling 3-month history with
  injectable epoch time (`FakeClock` adapter included,
  `fake_clock_now_ms`), `Enter`-copy / `Ctrl+Enter`-paste intents
  (`CalcIntent`/`CalcCard`) and conversion to `zug_search::SearchItem`
  (title = answer, subtitle = query, kind Calculator).
- Unit tables (all passing, 47 tests in `zug-calc`): `raycast_arithmetic_and_functions`
  (incl. `2^64` arbitrary precision), `raycast_percentages`
  (`52% of 900` -> 468, `20% of 150` -> 30, `1/8 is what %` -> 12.5%),
  `raycast_fractions` (`1.75 as fraction` -> `1 ¾`, `1.75 as improper` -> 7/4,
  `7/4 as mixed` -> `1 ¾`), `raycast_base_conversion_up_to_36`
  (`0xff in bin` -> 11111111, `255 to hex` -> FF, `30 to base 16` -> 1E,
  `255 to base 7` -> 513, base 37 -> typed `BaseTooLarge`),
  `raycast_rounding` (`round(123.456, -1)` -> 120,
  `... to nearest hundredth` -> 2 dp), `trig_stays_in_radians_by_default`
  (`sin(pi/2)`, `sin(30 deg)` -> 0.5, bare `sin 30` is radians) and
  `degree_mode_rewrites_bare_trig` (switchable Degrees mode). Compound
  interest: `$1000 at 5% for 10 years compounded annually` -> $1,628.89
  (normalize + engine tests). Swap helper: `swap_units_query`
  (`5 km to miles` -> `5 miles to km`). History: newest-first, re-query
  bumps to top, entries > 3 months pruned. `to_search_item`/`to_card`
  copy/paste intents covered by engine + card tests.
- Lab: `lab/scenarios/calc-01.toml` (scenario id `srch-calc-01`, see below)
  types `52% of 900` and asserts the Calculator row first, `row_count=1`,
  `lint=clean`, perf. `cargo xtask lab --filter calc` passes; contact sheet
  at `target/lab/run-26080/contact-sheet.png` (percent-query tile shows the
  Calculator section with `Quick AI  Tab` hint and footer `↵ | Actions Ctrl K`).
  `cargo xtask check` passes (last lines: lab-selftest ok, ui-lint clean).
  Perf: keystroke-to-results 0.017 ms (budget 8); debug-build RAM / cold-start
  smoke warnings are pre-existing and unchanged by this crate.
- Decisions (spec gap notes, not silent deviations): trig defaults to
  radians to match `fend-core` and Raycast Math Functions' documented default
  (Degrees mode is configurable). `as fraction` renders the mixed form
  `1 ¾` (Raycast) while `as improper` renders `7/4` (`fend-core`'s `to fraction`
  already matches the latter). Base-16+ digits are uppercased (`FF`, `1E`)
  to match Raycast. Currency (`100 usd in eur`) needs a rate handler and
  returns typed `ExchangeRatesUnavailable` offline — `Calculator::context_mut`
  exposes the `fend-core` context for a future handler; live FX is a follow-up.
  Date/time (`time in tokyo`, `days until 31 Mar`) and the `Swap Units`
  Action-Panel wiring (helper is ready) are follow-ups, not in this batch.
- Scenario id naming follow-up: lab instances only install the unified
  evaluator when the name starts with `srch-` (`should_install_unified_search`,
  `crates/zug-app/src/lab.rs`, outside owned paths), so the scenario id is
  `srch-calc-01` while the file stays `lab/scenarios/calc-01.toml`.
  Coordinator: generalize that check to `calc-` names and relax the id back
  to `calc-01`. No Zug behaviour diverges from the spec itself.
