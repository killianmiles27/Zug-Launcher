---
id: SYS-05
title: Sleep Displays
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [monitor off]
raycast_tier: Free
---

# SYS-05 — Sleep Displays

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
SendMessage(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER, 2)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-05.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented as SystemCommand::SleepDisplays (id `sleep-displays`, keywords monitor off / turn off monitor / screen off) + exec::sleep_displays() → SendMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER, 2) behind skip_if_dry_run. Unit evidence: catalog/exec dry-run tests (log == SendMessageW … SC_MONITORPOWER … lparam=2). Scenario: lab/scenarios/sys-05.toml (srch-sys-05, query `sleep displays` → top `Sleep Displays`, lint clean; `monitor off` is proven over the zug-sys catalogue since the fixture has no such keyword). Contact sheet: target/lab/run-13912/contact-sheet.png (sleep-displays-query tile). Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
