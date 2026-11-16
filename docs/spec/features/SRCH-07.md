---
id: SRCH-07
title: Per-command hotkeys
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [unit, real-windows]
keywords: [keyboard shortcut]
raycast_tier: Free
---

# SRCH-07 — Per-command hotkeys

## Raycast behaviour (parity target)
Assign a global hotkey to any command.

## Our spec
Same + 'hold-to-show' hotkeys and double-tap modifier hotkeys (e.g. double Shift). Conflict detection.

## Windows API / hook
RegisterHotKey; WH_KEYBOARD_LL for double-tap/hold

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
