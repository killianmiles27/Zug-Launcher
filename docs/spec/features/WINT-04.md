---
id: WINT-04
title: Hyper Key (Caps Lock → Ctrl+Alt+Shift+Win)
area: Windows integration
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse+sol-review
needs_admin: false
verify: [unit, real-windows]
keywords: [hyper key, caps lock]
raycast_tier: Free
---

# WINT-04 — Hyper Key (Caps Lock → Ctrl+Alt+Shift+Win)

## Raycast behaviour (parity target)
Caps Lock / modifier / F1–F12 as Hyper; Include Shift; Quick Press: nothing / original key / Escape; diagnostics.

## Our spec
Same. Must also neutralize Windows' Office-key shortcuts (Ctrl+Alt+Shift+Win+W opens Word etc.) via ms-officeapp protocol override, else Hyper+W launches Office.

## Windows API / hook
WH_KEYBOARD_LL suppress VK_CAPITAL; SendInput modifier downs/ups; HKCU\Software\Classes\ms-officeapp\Shell\Open\Command override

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
