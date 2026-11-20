---
id: SYS-24
title: "Bluetooth: toggle / connect / pair"
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [bluetooth, headphones]
raycast_tier: Free
---

# SYS-24 — Bluetooth: toggle / connect / pair

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Windows.Devices.Radios; Windows.Devices.Enumeration DeviceInformation.Pairing

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-24.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-23-radio-net-ctrl, muse/muse-ember-1.0:max): `Toggle Bluetooth` + `Connect Bluetooth Device` + `Pair Bluetooth Device` (all immediate) in `crates/zug-sys/src/catalog.rs` (keywords `bluetooth`/`headphones`/`pair bluetooth` etc.; plans `Radio::SetStateAsync kind=Bluetooth` / `ShellExecuteW ms-settings:bluetooth action=connect|pair`), native in `crates/zug-sys/src/bluetooth.rs` (radio toggle via `Radio::GetRadiosAsync` filter + `SetStateAsync`; connect/pair open Bluetooth settings). Evidence: `bluetooth::tests` (settings URI), `catalog::tests` (finding + ranking incl. `pair bluetooth`), `exec::tests` (dry-run log equals plan, no radio/shell change in lab), `cargo test -p zug-sys` 68 passed, `cargo xtask lab --filter sys-24` passes (id `srch-sys-24`, query `toggle bluetooth`, top `Toggle Bluetooth`, 7.187 ms), contact sheet `target/lab/run-6768/contact-sheet.png` reviewed (single `Toggle Bluetooth / Devices` row, hints/footer intact). `cargo xtask check` green with `RUST_TEST_THREADS=1` (same pre-existing parallel flake note as SYS-23). Perf: keystroke p95 0.016 ms (budget 8), no regression.
- Spec issue: the hook names `Windows.Devices.Enumeration DeviceInformation.Pairing`, which needs the `Devices_Enumeration`/`Win32_NetworkManagement_Ndis`-class pairing surface that is not enabled in `zug-sys/Cargo.toml` (and must not be enabled here), so connect/pair honestly open Bluetooth Settings for the user to complete pairing rather than claiming silent pairing; the toggle uses the real `Radio` seam. Follow-up: enable the enumeration feature and wire silent connect/pair. Real-Windows run left for the coordinator.
- Oracle audit fixed: toggle now uses `crate::com::ComGuard` (S_OK/S_FALSE owned only, RPC_E_CHANGED_MODE never uninitializes the caller); `com::tests` covers it; 77 passed, clippy clean.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
