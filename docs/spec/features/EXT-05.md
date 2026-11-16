---
id: EXT-05
title: Extension events/hooks
area: Extensions
priority: P3
phase: 4
status: in-review
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [automation]
raycast_tier: Free
---

# EXT-05 — Extension events/hooks

## Raycast behaviour (parity target)
Background refresh intervals.

## Our spec
Subscribe to: clipboard change, foreground app change, file changes in scope, schedule (cron), hotkey, deeplink.

## Windows API / hook
-

## Rust crates
cron

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/ext-05.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max): `crates/zug-ext/src/events.rs`
shipped. `ExtensionEvent` (ClipboardChanged, ForegroundAppChanged,
FileScopeChanged, CronDue, HotkeyPressed, DeepLink) fans out through
`EventBus` by kind with `extensions_for` deduping. Hotkeys parse and
display round-trip (`parse_hotkey`, modifiers sorted/deduped, `super`
→ `win`). Deeplinks strictly parse `zug://ext/<ext>/<action>[?query]`.
Cron: expressions are parsed by `cron::Schedule` and next-fire derives
from its `TimeUnitSpec` ordinal sets with pure integer civil-date
math — `chrono` is named nowhere because it is not a direct
dependency of `crates/zug-ext` (module doc states this seam
explicitly). `fake_now_epoch` maps `FakeClock` elapsed time onto the
trigger's epoch base, so polls are deterministic with no wall clock.
Evidence: `cron_parses_and_rejects_invalid_expressions`,
`civil_math_roundtrips_known_epochs`,
`next_fire_after_finds_the_next_daily_morning`, `matches_checks_every_field`,
`weekday_filter_rolls_to_the_next_monday`,
`poll_fires_when_the_fake_clock_passes_the_schedule`,
`fire_times_between_reports_every_fire_in_window`,
`deeplinks_parse_and_reject_bad_shapes`,
`hotkeys_parse_normalize_and_display`,
`bus_routes_by_kind_and_dedupes_extensions`, `event_kind_covers_every_variant`.
Scenario `lab/scenarios/ext-05.toml` (id `srch-ext-05`, `srch-`-prefix
workaround as in EXT-01) passes live: `top=Sleep` ("sleep"), lint
clean, 6.5 ms. Contact sheet: `target/lab/run-19212/contact-sheet.png`.
`cargo xtask check` green; no new dependencies.
