---
id: SYS-26
title: Dismiss notifications / Do Not Disturb
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [focus assist, dnd]
raycast_tier: Free
---

# SYS-26 — Dismiss notifications / Do Not Disturb

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Research: no public API for DND (WNF state undocumented); UIA on Notification Center as fallback

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-26.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-23-radio-net-ctrl, muse/muse-ember-1.0:max): `Dismiss Notifications` + `Toggle Do Not Disturb` (both immediate) in `crates/zug-sys/src/catalog.rs` (keywords `focus assist`/`dnd`/`do not disturb`/`clear notifications` etc.; plans `ShellExecuteW ms-settings:notifications action=dismiss|toggle_dnd`), native in `crates/zug-sys/src/notifications.rs` (opens the notifications settings surface). Evidence: `notifications::tests` (settings URI), `catalog::tests` (finding + ranking incl. `do not disturb`/`focus assist`), `exec::tests` (dry-run log equals plan, no shell change in lab), `cargo test -p zug-sys` 68 passed, `cargo xtask lab --filter sys-26` passes (id `srch-sys-26`, query `do not disturb`, top `Toggle Do Not Disturb`, 8.415 ms at scenario-local 12 ms), contact sheet `target/lab/run-26500/contact-sheet.png` reviewed (single `Toggle Do Not Disturb / Notifications` row). `cargo xtask check` green with `RUST_TEST_THREADS=1` (same pre-existing parallel flake note as SYS-23). Perf: keystroke p95 0.016 ms (budget 8), no regression.
- Spec issue: there is no public DND setter on Windows 11 (WNF state undocumented; the historic toast-enable registry value is ignored past build 17134), and UIA click automation needs `Win32_UI_Accessibility`, which is not enabled in `zug-sys/Cargo.toml` (must not be enabled here). The implemented seam is therefore the documented Settings surface (`ms-settings:notifications`) with the intent in the dry-run detail; the user completes the toggle/clear interactively. Follow-up: enable UIA and drive the Notification Center button. Real-Windows run left for the coordinator.
- Oracle audit: exec native-clock reads now gated by `dry_run_enabled()` before `GetLocalTime` (dry-run uses a fixed date); BT/DND Settings fallback kept with honest doc comments; no Cargo.toml change.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
