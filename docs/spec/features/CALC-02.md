---
id: CALC-02
title: "Units & conversions"
area: Calculator
priority: P0
phase: 1
status: in-review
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
- [x] Every example query in the Raycast column returns the right result in unit tests
- [x] lab/scenarios/calc-02.toml shows the result card
- [x] ui-lint clean

## Notes
- Worker evidence (branch `feat/calc-01-units`, model `muse/muse-ember-1.0:max`).
  Lengths and data go through `fend-core`'s unit database; the four paths it
  lacks are custom pure functions in `crates/zug-calc/src/conversions.rs`
  behind normalizer matchers in `crates/zug-calc/src/normalize.rs`.
- Unit tables (all passing): `lengths_and_data_convert_via_fend`
  (`5 km to miles` -> 3.106... miles, `10 GiB to MB` -> 10737.41824 MB,
  `10 GiB to MiB` -> 10240, `1 GB to MB` -> 1000, `1 GB to GiB` -> 0.931...),
  `heights_and_combined_units` (`10ft in m` -> 3.048, `5 N in kg*m/s^2`,
  `6'2" to m` from Unicode primes `6'2"`, plus the inch-`in` collision
  `100 cm to in` -> inches), `css_rem_and_ppi_lengths`
  (`2 rem to px` -> 32 px at the default 16px base, `1.5 rem to px at 14px base`
  -> 21 px, `32 px to rem` -> 2, `2 inches in px at 72 ppi` -> 144 px),
  `dbm_and_music_notes` (`30 dBm in watts` -> 1 W, `10 dBm to mW` -> 10 mW,
  `c4 to hz` -> 261.63 Hz, `A4 to Hz` -> 440 Hz, `440 Hz to A4` -> A4;
  pure `dbm_*`/`note_to_hz` anchor tests in `conversions.rs`),
  `transfer_time_divides_bytes_by_rate` (`10 GB at 100 Mbps` -> 800 seconds).
- Lab: `lab/scenarios/calc-02.toml` (scenario id `srch-calc-02`, see CALC-01
  Notes for the `srch-` naming reason) types `5 km to miles` and asserts the
  Calculator row first, `row_count=1`, `lint=clean`, perf.
  `cargo xtask lab --filter calc` passes; contact sheet at
  `target/lab/run-26080/contact-sheet.png` (length-conversion + actions-view
  tiles). `cargo xtask check` passes. Perf: keystroke-to-results 0.017 ms
  (budget 8, no regression). No new dependency: only `fend-core = "1.5"`
  (already wired), plus the existing `serde` / `zug-search` / `zug-lab`.
- Decisions: CSS `rem` is intercepted for `px` targets (and bare `rem`)
  because `fend-core`'s `rem` is a radiation dose (1/100 Sv) — queries headed
  to `Sv`/`mrem` still go to `fend-core`; the 16px root base is configurable
  (`CalculatorConfig::rem_base_px`, overridable inline). `dBm` uses the exact
  `10 log10(P/1mW)` definition both directions (bare `10 dBm` shows 10 mW).
  Notes use A4 = 440 Hz equal temperament, sharps display, nearest note for
  Hz input with cents on detune. Transfer time rewrites `A GB at B Mbps` to
  `(A GB)/(B Mbps)`, displayed as fend's seconds (`800 seconds`).
- Spec/gap follow-ups: bare `A4` and `A4 to Hz` do not yet trip
  `is_calculator_query` in `zug-search` (no all-digit token), so the note
  surface needs a one-line detector extension there (outside owned paths);
  the engine itself covers it. Live currency rates remain open (see CALC-01).
  Same for date/time queries (`time in tokyo`).
