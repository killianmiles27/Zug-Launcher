---
id: WIN-17
title: Switch Windows (fuzzy window switcher)
area: Window management
priority: P0
phase: 2
status: not-started
depends_on: [SRCH-10]
crate: zug-wm
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [alt tab, switch window, window switcher]
raycast_tier: Free
---

# WIN-17 — Switch Windows (fuzzy window switcher)

## Raycast behaviour (parity target)
Lists all open windows; search title/app; actions minimize/close/fullscreen/minimize-to-tray.

## Our spec
Same + live thumbnails in detail pane + group by virtual desktop + MRU order. Filter real windows: visible, not cloaked, no WS_EX_TOOLWINDOW, owner==NULL.

## Windows API / hook
EnumWindows; DwmGetWindowAttribute(DWMWA_CLOAKED); DwmRegisterThumbnail (live preview)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [ ] lab/scenarios/win-17.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
