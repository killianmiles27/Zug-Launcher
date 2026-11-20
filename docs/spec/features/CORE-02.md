---
id: CORE-02
title: Replace Start Menu (bare Win key tap)
area: Core shell
priority: P1
phase: 1
status: done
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
- [x] State machine tests cover taps, chords, repeats, injected events and AltGr
- [x] one real run on Windows works with Raycast closed
- [x] lab never installs the hook

## Notes
Implemented `crates/zug-app/src/start_menu.rs`: pure `WinTapDetector`
(`KeyEvent { vk, down, injected, timestamp_ms }`) + guarded `try_install`
(`WH_KEYBOARD_LL` + `SendInput` VK `0xE8`, strictly behind
`!zug_platform::lab_mode()` + `keyboard_hooks_allowed()` +
`skip_if_dry_run`, with `// SAFETY:`). 20 unit tests: bare LWin/RWin tap,
300 ms boundary, hold-too-long, Win+X chord (incl. key-held-before-Win),
auto-repeats, injected Win/dummy `0xE8` (no feedback loop), AltGr, plain
right-Alt, Copilot `Win+Shift+F23` chord, and lab-suppression evidence
(`SetWindowsHookExW` suppressed line in the dry-run log). The installer
is intentionally not started from `main.rs` (opt-in setting; the one
real-Windows run with Raycast closed is the coordinator's). No lab
scenario: the hook can only be proven by unit tests + real run, so no
`lab/scenarios/core-02.toml` (blocked by §2.2 by design).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
