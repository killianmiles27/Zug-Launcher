---
id: SYS-16
title: Toggle HDR (+ Auto HDR for games)
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [hdr]
raycast_tier: Free
---

# SYS-16 — Toggle HDR (+ Auto HDR for games)

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
DisplayConfigSetDeviceInfo(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE) / SET_HDR_STATE on 24H2

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-16.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-16-system-tail): `Toggle HDR` + `Toggle Auto HDR` in `crates/zug-sys/src/catalog.rs` (keywords `hdr`, `auto hdr`, `high dynamic range`; plans `DisplayConfigSetDeviceInfo` with `SET_ADVANCED_COLOR_STATE` / 24H2 `SET_HDR_STATE`), native in `crates/zug-sys/src/display.rs` (`QueryDisplayConfig` targets, read current advanced color via `GET_ADVANCED_COLOR_INFO`, invert with `SET_ADVANCED_COLOR_STATE`). Evidence: `cargo test -p zug-sys` (59 tests: `dry_run_dispatch_covers_every_sys_command`, `dry_run_wrappers_hit_the_same_plans` record the DisplayConfig intents, no OS change), `cargo xtask lab --filter sys-16` passes (top `Toggle HDR`, 6.409 ms vs 8 ms budget), `cargo xtask check` green (clippy + unit + ranking + ui-lint). Contact sheet: `target/lab/run-25304/contact-sheet.png`.
- Auto HDR native is an explicit Unsupported error: windows-rs 0.61 does not expose the 24H2 `DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE` packet and its type constant must not be guessed; dry-run still logs the intent. Needs a bindings bump to drive games Auto HDR for real.
- Spec issue: none. Real-Windows run left for the coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
