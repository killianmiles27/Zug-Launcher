---
id: SNIP-01
title: Snippet keyword expansion (system-wide)
area: Snippets
priority: P0
phase: 2
status: not-started
depends_on: [CORE-01]
crate: zug-snip
lane: muse+sol-review
needs_admin: false
verify: [unit, real-windows]
keywords: [text expander, expand, abbreviation]
raycast_tier: Free
---

# SNIP-01 — Snippet keyword expansion (system-wide)

## Raycast behaviour (parity target)
Typing keyword in any app expands; modes: Immediately / After delimiter (keep/discard); expand within words; injection delay; disabled apps.

## Our spec
Same. Keystroke ring buffer from LL hook translated with ToUnicodeEx using the foreground thread's layout; match via Aho-Corasick over keywords. Replace via Backspace×n + clipboard paste (long) or KEYEVENTF_UNICODE (short). Skip password fields.

## Windows API / hook
WH_KEYBOARD_LL; ToUnicodeEx + GetKeyboardLayout(foreground tid); SendInput; UIA IsPassword on focused element

## Rust crates
aho-corasick, windows (UIAutomation)

## Verify by
Unit tests on the hook/hotkey state machine (fed synthetic key events) + real run on Windows

## Done when
- [ ] State machine tests cover taps, chords, repeats, injected events and AltGr
- [ ] one real run on Windows works with Raycast closed
- [ ] lab never installs the hook

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
