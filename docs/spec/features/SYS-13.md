---
id: SYS-13
title: Toggle Camera Mute
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [webcam]
raycast_tier: Free
---

# SYS-13 — Toggle Camera Mute

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Research: Win11 camera privacy / device disable via SetupAPI (needs admin)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-13.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Implementation (2026-11-16, branch feat/sys-09-audio-ui): `Toggle Camera Mute`
  row; native `toggle_camera_mute_native` toggles HKCU
  `CapabilityAccessManager\ConsentStore\webcam\Value` between `Allow`/`Deny`
  (read-then-write via `RegOpenKeyExW`/`RegQueryValueExW` + `RegCreateKeyW`/
  `RegSetValueExW`). Decision vs the feature's SetupAPI research: SetupAPI
  device disable is admin-gated and device-wide, which clashes with
  `needs_admin: false`; the consent-store value is exactly the surface
  Windows Settings → Privacy → Camera flips (per-user, reversible). Real-run
  box stays unticked.
- Evidence: `exec::tests::dry_run_dispatch_covers_every_sys_command` +
  `dry_run_wrappers_hit_the_same_plans` (dry-run records the `RegSetValueExW
  ... ConsentStore\webcam ... data=toggle(Allow|Deny)` intent; no registry
  write in lab). Scenario `lab/scenarios/sys-13.toml` (id `srch-sys-13`)
  passed in `target/lab/run-6484` (fixture `Camera` app top for `camera`;
  fixture has no camera-mute row — the toggle itself is proven by the
  dry-run tests).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
