---
id: SYS-14
title: Show Desktop
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [desktop]
raycast_tier: Free
---

# SYS-14 — Show Desktop

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
IShellDispatch4::ToggleDesktop

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-14.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Implementation (2026-11-16, branch feat/sys-09-audio-ui): `Show Desktop` row;
  native `show_desktop_native` activates `Shell.Application`
  (`CLSIDFromProgID` + `CoCreateInstance`) and calls
  `IShellDispatch4::ToggleDesktop`, falling back to minimizing every visible
  window (`EnumWindows` + `ShowWindow(SW_MINIMIZE)`) if COM activation fails.
  Real-run box stays unticked.
- Evidence: `exec::tests::dry_run_dispatch_covers_every_sys_command` +
  `dry_run_wrappers_hit_the_same_plans` (dry-run records the
  `IShellDispatch4::ToggleDesktop progId=Shell.Application` intent; no
  window changes in lab). Scenario `lab/scenarios/sys-14.toml` (id
  `srch-sys-14`) passed in `target/lab/run-6484` (fixture `Show Desktop` top
  for `show desktop`, lint clean).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
