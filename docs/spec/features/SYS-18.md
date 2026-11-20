---
id: SYS-18
title: Brightness up/down/set
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [brightness]
raycast_tier: Free
---

# SYS-18 — Brightness up/down/set

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Laptop: WMI WmiMonitorBrightnessMethods; external: DDC/CI SetVCPFeature(0x10)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-18.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-16-system-tail): `Raise/Lower Brightness` + `Set Brightness 0/25/50/75/100%` in `crates/zug-sys/src/catalog.rs` (keywords `brighter`, `dimmer`, `brightness 50`, `max brightness`; plans `SetVCPFeature vcpCode=0x10 ... fallback=WmiMonitorBrightnessMethods`), native in `crates/zug-sys/src/brightness.rs` (hand-declared dxva2 DDC/CI: `EnumDisplayMonitors` + `GetPhysicalMonitorsFromHMONITOR` + `SetVCPFeature(0x10)`; open failures return a clear error naming the WMI path). Evidence: `brightness::tests` (presets pin 0/25/50/75/100, step/clamp, VCP 0x10, monitor-scale normalization), `cargo test -p zug-sys` 59 tests, `cargo xtask lab --filter sys-18` passes (top `Toggle HDR` — the fixture carries the `brightness` keyword, same pattern as sys-13; 6.029 ms), `cargo xtask check` green. Contact sheet: `target/lab/run-12404/contact-sheet.png`.
- Spec gap: internal laptop panels need WMI `WmiMonitorBrightnessMethods`, unreachable without the WMI COM chain (not in `crates/zug-sys/Cargo.toml`, outside owned paths). External DDC/CI monitors work; laptop built-in panels need a follow-up feature to enable WMI.
- Spec issue: none beyond the WMI follow-up. Real-Windows run left for the coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
