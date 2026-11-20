---
id: SYS-23
title: "Wi-Fi: list / connect / disconnect / toggle"
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [wifi, wi-fi, network]
raycast_tier: Free
---

# SYS-23 — Wi-Fi: list / connect / disconnect / toggle

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
WlanOpenHandle, WlanScan, WlanGetAvailableNetworkList, WlanConnect; radio via Windows.Devices.Radios

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-23.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-23-radio-net-ctrl, muse/muse-ember-1.0:max): `Toggle Wi-Fi` + `List Wi-Fi Networks` + `Connect to Wi-Fi Network` + `Disconnect from Wi-Fi` (all immediate) in `crates/zug-sys/src/catalog.rs` (keywords `wifi`/`wi-fi`/`wireless`/`network` + variants; plans `Radio::SetStateAsync kind=WiFi` / `WlanOpenHandle` + `WlanScan` + `WlanGetAvailableNetworkList` / `WlanConnect` / `WlanDisconnect`), native in `crates/zug-sys/src/wifi.rs` (`Radio::RequestAccessAsync` + `GetRadiosAsync` toggle + native-WiFi handle `WlanOpenHandle`/`WlanEnumInterfaces`/`WlanScan`/`WlanGetAvailableNetworkList`/`WlanConnect`/`WlanDisconnect`, with dry-run gates on every radio/WLAN call). Evidence: `wifi::tests` (WLAN success, strongest-profile selection), `catalog::tests` (64-entry completeness, `wifi`/`wi-fi` finding, `search_items_rank_by_keyword_with_zug_search`, plan seams), `exec::tests` (`dry_run_dispatch_covers_every_sys_command` + `dry_run_wrappers_hit_the_same_plans`: dry-run log equals plan, no radio/WLAN change in lab), `cargo test -p zug-sys` 68 passed, `cargo xtask lab --filter sys-23` passes (id `srch-sys-23`, query `toggle wifi`, top `Toggle Wi-Fi`, 6.089 ms), contact sheet `target/lab/run-1556/contact-sheet.png` reviewed (single `Toggle Wi-Fi / Network` row, `Quick AI Tab` hint and `Zug opened | Actions Ctrl K` footer intact, blue glass intact). Decision: connect picks the strongest profileable network (`select_profile`); open SSIDs (empty profile) are listed but never auto-connected. `cargo xtask check` green with `RUST_TEST_THREADS=1` (parallel run flakes on pre-existing zug-win/zug-app shared-log races outside owned paths; see report). Perf: keystroke_to_results_ms_p95 0.016 ms (budget 8), no regression.
- Spec issue: the Windows API hook names `RadioManager`; windows-rs has no such type — `Radio` statics are the real seam (`RequestAccessAsync`/`GetRadiosAsync`/`SetStateAsync`). Also `WLAN_CONNECTION_PARAMETERS`/`WlanConnect` need `Win32_NetworkManagement_Ndis`, which is not enabled in `zug-sys/Cargo.toml` and (per task) must not be enabled here, so `WlanConnect` is hand-declared via `#[link(name="wlanapi")]` (mode 0 = profile, BSS 1 = infrastructure). Real-Windows run left for the coordinator.
- Oracle audit (zug-oracle FIX) fixed: COM apartment now uses shared `crate::com::ComGuard` RAIDrop that only calls `CoUninitialize` on `S_OK`/`S_FALSE` (never on `RPC_E_CHANGED_MODE`), with `com::tests` covering classification and drop semantics; `cargo test -p zug-sys` 77 passed, `cargo clippy --tests -p zug-sys -D warnings` clean, `RUST_TEST_THREADS=1 cargo xtask check` passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
