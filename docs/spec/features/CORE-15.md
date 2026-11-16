---
id: CORE-15
title: Game Mode (pause hotkeys in games)
area: Core shell
priority: P1
phase: 2
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: terra
needs_admin: false
verify: [unit, real-windows]
keywords: [game mode, gaming]
raycast_tier: Free
---

# CORE-15 — Game Mode (pause hotkeys in games)

## Raycast behaviour (parity target)
Pauses global hotkeys while a game is foreground; detection via own list, Game Config Store, or fullscreen-exclusive D3D.

## Our spec
Same + per-game override + 'never pause launcher hotkey' option. Cheap detection on foreground change only (no polling).

## Windows API / hook
SetWinEventHook(EVENT_SYSTEM_FOREGROUND); SHQueryUserNotificationState (QUNS_RUNNING_D3D_FULL_SCREEN / QUNS_BUSY); GameConfigStore registry

## Rust crates
windows

## Verify by
Unit tests on the hook/hotkey state machine (fed synthetic key events) + real run on Windows

## Done when
- [ ] State machine tests cover taps, chords, repeats, injected events and AltGr
- [ ] one real run on Windows works with Raycast closed
- [ ] lab never installs the hook

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
