---
id: SYS-15
title: Toggle System Appearance (dark/light) + Auto Dark Mode
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [dark mode, light mode, theme]
raycast_tier: Free
---

# SYS-15 — Toggle System Appearance (dark/light) + Auto Dark Mode

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Registry AppsUseLightTheme/SystemUsesLightTheme + broadcast WM_SETTINGCHANGE 'ImmersiveColorSet'; sunrise calc locally

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-15.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Implementation (2026-11-16, branch feat/sys-09-audio-ui): `Toggle System Appearance`,
  `Set Dark Mode`, `Set Light Mode`, `Enable Auto Dark Mode` rows. Native
  `set_appearance` writes `AppsUseLightTheme`+`SystemUsesLightTheme`
  (`Personalize`) and broadcasts `WM_SETTINGCHANGE ImmersiveColorSet`;
  `toggle_appearance_native` reads-then-flips. Auto Dark Mode uses the pure
  NOAA solar clock in `sun.rs` (`solar_times`, day-length wrap math); the
  catalog command takes location from `ZUG_LAT`/`ZUG_LON` (default
  47.6062,-122.3321) and the UTC offset from `GetLocalTime`/`GetSystemTime`
  (hand-declared `SystemTimeRaw` + kernel32 externs: the
  `Win32_System_SystemInformation` feature is not enabled for this crate,
  same precedent as appearance.rs). Solar clock is deterministic — no clock
  reads inside. Real-run box stays unticked.
- Evidence: `sun::tests` (equator equinox, NYC summer wrap, Sydney winter,
  polar day/night, local-offset shift, clamped invalid coordinates — the
  daylight-interval formulation was fixed after two tests caught a wrap-logic
  bug) + `exec::tests::dry_run_mixer_device_and_solar_wrappers_record_intents_only`
  (solar decision + registry + broadcast intents recorded, no writes in lab).
  Scenario `lab/scenarios/sys-15.toml` (id `srch-sys-15`) passed in
  `target/lab/run-6484` (fixture `Toggle System Appearance` top for
  `system appearance`, lint clean).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
