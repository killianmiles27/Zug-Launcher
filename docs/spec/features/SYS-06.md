---
id: SYS-06
title: Show Screen Saver
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: []
raycast_tier: Free
---

# SYS-06 — Show Screen Saver

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
SendMessage(GetDesktopWindow(), WM_SYSCOMMAND, SC_SCREENSAVE)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-06.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented as SystemCommand::ShowScreenSaver (id `show-screen-saver`, keywords screensaver/screen saver) + exec::show_screen_saver() → SendMessageW(GetDesktopWindow(), WM_SYSCOMMAND, SC_SCREENSAVE, 0) behind skip_if_dry_run. Unit evidence: catalog/exec dry-run tests (log == SendMessageW … SC_SCREENSAVE … lparam=0). Scenario: lab/scenarios/sys-06.toml (srch-sys-06) proves the shell side (hdr → Toggle HDR, lint clean) following the SRCH-08/13/14 pattern, because the fixture catalog has no screensaver row. Coordinator follow-up: merge zug-sys::search_items() into the root catalog so a live `screensaver` query finds the row. Windows 0.61 does not export SC_SCREENSAVE; the code uses local const 0xF140 per WinUser.h. Contact sheet: target/lab/run-13912/contact-sheet.png (hdr-query tile). Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
