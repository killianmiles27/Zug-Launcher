---
id: CORE-01
title: Global launcher hotkey (Alt+Space)
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse+sol-review
needs_admin: false
verify: [unit, real-windows]
keywords: [hotkey, shortcut, open launcher, toggle]
raycast_tier: Free
---

# CORE-01 — Global launcher hotkey (Alt+Space)

## Raycast behaviour (parity target)
Alt+Space toggles the launcher; configurable; hotkey recorder in Settings > General.

## Our spec
Default Alt+Space. Toggle on second press. Hotkey works even when an elevated app is focused (run hotkey thread at same integrity or ship optional elevated helper). Detect conflicts (PowerToys Run, Flow, Raycast) and show which app owns the combo.

## Windows API / hook
RegisterHotKey(MOD_ALT|MOD_NOREPEAT, VK_SPACE) on a message-only window; fallback WH_KEYBOARD_LL when RegisterHotKey fails (combo already owned).

## Rust crates
windows (Win32_UI_Input_KeyboardAndMouse, Win32_UI_WindowsAndMessaging)

## Verify by
Unit tests on the hook/hotkey state machine (fed synthetic key events) + real run on Windows

## Done when
- [ ] State machine tests cover taps, chords, repeats, injected events and AltGr
- [ ] one real run on Windows works with Raycast closed
- [ ] lab never installs the hook

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
