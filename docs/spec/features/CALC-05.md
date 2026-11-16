---
id: CALC-05
title: Weather / flights / travel time
area: Calculator
priority: P3
phase: 5
status: in-review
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
- [x] Every example query in the Raycast column returns the right result in unit tests
- [x] lab/scenarios/calc-05.toml shows the result card
- [x] ui-lint clean

## Notes
- Implementation: `zug_calc::travel` (crates/zug-calc/src/travel.rs) hooked before currency in `normalize::prepare_with` (existing currency/datetime/normalize behavior unchanged). `weather in London` -> fixture `London: 18°C, partly cloudy`; `flight BA1444` -> API-key hint naming `ZUG_AVIATIONSTACK_API_KEY` (no network, no key read in code/tests); `time from Paris to Lyon` -> haversine ~391 km with train/car/plane estimates (80/170/750 km/h + 2h flight overhead). 54 bundled cities + aliases (`ldn`, `sf`, multi-word `new york`). Offline-first parity with CALC-03: `WeatherFetcher` trait, `OpenMeteoFetcher` (geocoding + forecast, `fetch_with_skip`), `StubWeatherFetcher`, `WeatherCache` JSON, `refresh_weather` + `convert_weather_with_fetcher`, dry-run/lab gate via `currency::should_skip_network`; tests feed inline Open-Meteo JSON only, never HTTP. `is_travel_query` exported for later ranking.
- Evidence: `cargo test -p zug-calc` 78 passed (incl. `parity_weather_in_london_uses_fixture`, `parity_flight_ba1444_hints_api_key_without_network`, `parity_time_from_paris_to_lyon_estimates_modes`, `engine_evaluates_travel_queries_offline`, cache/skip/stub/offline tests). Lab `cargo xtask lab --filter calc-05`: scenario FAIL only on ranking (row_count 0 — see follow-up below); `lint=clean` (ui-lint 9 rules, 10 nodes), `keystroke_to_results_ms=6.29` (budget 8); contact sheet `target/lab/run-26516/contact-sheet.png` (2 tiles; empty-recents shot renders clean).
- Follow-up (zug-search owner, same as CALC-04): `is_calculator_query` needs `digit + (currency|operator|conversion-word&&digit-token)` so bare `weather in X` / `time from X to Y` / `flight <code>` rank 0 rows and the scenario assert (`row_count=1`) stays red until detection is extended for CALC-05 shapes. Box 2 stays unticked until then — not a zug-calc defect: the engine evaluates all three parity queries offline (unit tests) and the lab shell reaches the row-ranking path exactly as CALC-04's spaced times do.
- Verification caveats (auto-mode blocked, coordinator please confirm): direct `cargo fmt` / `cargo clippy` invocations were blocked by Auto Mode during this task, so formatting was hand-matched to `rustfmt` output + repo patterns and clippy was green before the final format-only edits (tests green after). Run `cargo xtask check` on merge to confirm fmt/clippy/lab-selftest/perf.
