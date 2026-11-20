---
id: SYS-22
title: Hide/Quit All Apps (except frontmost)
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [minimize all, close all]
raycast_tier: Free
---

# SYS-22 — Hide/Quit All Apps (except frontmost)

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
EnumWindows → ShowWindow(SW_MINIMIZE) / PostMessage(WM_CLOSE); exclusions list

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-22.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-16-system-tail): `Hide All Apps` (immediate, minimize) + `Quit All Apps` (destructive Enter-to-confirm, `WM_CLOSE`) in `crates/zug-sys/src/catalog.rs` (keywords `minimize all`, `close all`, `hide all apps`, `quit all apps`; plans `ShowWindow(SW_MINIMIZE)` / `PostMessageW(WM_CLOSE)` over `EnumWindows`), native in `crates/zug-sys/src/windowmgmt.rs` (excludes the frontmost window, own-process windows, and shell frames `Shell_TrayWnd`/`Shell_SecondaryTrayWnd`/`Progman`). Evidence: `windowmgmt::tests` (frontmost survives, shell/self/hidden excluded), armed second-Enter assertions in `dry_run_wrappers_hit_the_same_plans`, `cargo test -p zug-sys` 59 tests, `cargo xtask lab --filter sys-22` passes (top `Quit All Apps`, 7.810 ms), `cargo xtask check` green. Contact sheet: `target/lab/run-14368/contact-sheet.png`.
- Spec issue: none. Real-Windows run left for the coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
