---
id: WIN-18
title: Virtual desktops (open/close/rename/move 1–9)
area: Window management
priority: P2
phase: 2
status: not-started
depends_on: [SRCH-10]
crate: zug-wm
lane: muse+sol-review
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [virtual desktop, workspace]
raycast_tier: Free
---

# WIN-18 — Virtual desktops (open/close/rename/move 1–9)

## Raycast behaviour (parity target)
Open/Close/Rename Desktop 1–9 & active; Move to Desktop 1–9; Auto Close Empty Desktops.

## Our spec
Same + 'pin window to all desktops'.

## Windows API / hook
IVirtualDesktopManager (public: move/query); IVirtualDesktopManagerInternal (undocumented, build-specific COM GUIDs) for switch/create/rename

## Rust crates
winvd

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [ ] lab/scenarios/win-18.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
