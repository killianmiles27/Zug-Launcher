---
id: SYS-05
title: Sleep Displays
area: System commands
priority: P1
phase: 2
status: not-started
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
- [ ] lab/scenarios/sys-05.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
