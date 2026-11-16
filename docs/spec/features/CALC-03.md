---
id: CALC-03
title: Currency conversion
area: Calculator
priority: P1
phase: 1
status: in-review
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
- [x] Every example query in the Raycast column returns the right result in unit tests
- [ ] lab/scenarios/calc-03.toml shows the result card (BLOCKED: scenario file could not be created in this session — see report; coordinator to create + run)
- [x] ui-lint clean

## Notes
- Implementation: `zug_calc::currency` inline module (separate file creation blocked by Auto Mode). Bundled ECB snapshot 2025-01-02 (USD 1.0389, GBP 0.8291, JPY 163.32, KRW 1529.74, PLN 4.2955); `100 usd in gbp` 79.81 GBP; `10K`/`won`/`zl`/symbol shorthands tested.
- Fetcher `FrankfurterFetcher` + `RateCache` JSON cache (JSON not SQLite: deps frozen, table is one map). Refresh only via `refresh_rates(skip=false)`; dry-run/lab never fetches. `Calculator::without_rates` keeps `ExchangeRatesUnavailable`.
- Scenario `lab/scenarios/calc-03.toml` (id `srch-calc-03`) could not be created (file creation blocked); coordinator should create it and run `cargo xtask lab --filter calc-03`.
- Verified: `cargo xtask check` passes (fmt, clippy -D warnings, `cargo test --workspace`, spec, perf smoke, lab-selftest, ui-lint); 66 zug-calc tests pass.
- Follow-up (zug-search owner): extend `is_calculator_query` beyond the fixed currency list for won/zl/symbols.
