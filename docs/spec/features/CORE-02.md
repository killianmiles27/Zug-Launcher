---
id: CORE-02
title: Replace Start Menu (bare Win key tap)
area: Core shell
priority: P1
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse+sol-review
needs_admin: false
verify: [unit, real-windows]
keywords: [start menu, windows key, win key]
raycast_tier: Free
---

# CORE-02 — Replace Start Menu (bare Win key tap)

## Raycast behaviour (parity target)
Setting 'Replace Start Menu' lets a lone Win tap open Raycast.

## Our spec
Lone Win tap opens us; Win+anything still works. Detect tap = Win down→up with no other key in <300 ms. Suppress Start by injecting a dummy key (VK 0xE8) before Win-up. Copilot key (Win+Shift+F23) mappable too.

## Windows API / hook
WH_KEYBOARD_LL + SendInput dummy key; handle LLKHF_INJECTED to ignore own events.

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
