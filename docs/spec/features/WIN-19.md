---
id: WIN-19
title: Always on top / transparency toggles
area: Window management
priority: P2
phase: 5
status: not-started
depends_on: [SRCH-10]
crate: zug-wm
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [pin window, topmost]
raycast_tier: Free
---

# WIN-19 — Always on top / transparency toggles

## Raycast behaviour (parity target)
-

## Our spec
Toggle Always on Top (SetWindowPos HWND_TOPMOST) and window opacity steps.

## Windows API / hook
SetWindowPos(HWND_TOPMOST); SetLayeredWindowAttributes

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [ ] lab/scenarios/win-19.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
