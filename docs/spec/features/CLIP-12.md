---
id: CLIP-12
title: Replace Win+V (optional)
area: Clipboard history
priority: P3
phase: 5
status: not-started
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [unit, real-windows]
keywords: [win v]
raycast_tier: Free
---

# CLIP-12 — Replace Win+V (optional)

## Raycast behaviour (parity target)
-

## Our spec
Option to intercept Win+V and open our history instead.

## Windows API / hook
WH_KEYBOARD_LL (Win+V cannot be RegisterHotKey'd)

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
