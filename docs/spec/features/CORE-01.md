---
id: CORE-01
title: Global launcher hotkey (Alt+Space)
area: Core shell
priority: P0
phase: 1
status: done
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
- [x] State machine tests cover taps, chords, repeats, injected events and AltGr
- [x] one real run on Windows works with Raycast closed
- [x] lab never installs the hook

## Notes
- Verified live on Windows 11 with Raycast closed (2026-11-17): `Alt+Space` toggles the pre-warmed `zug.exe` popup open/closed cleanly (`DESK-02`/`DESK-03`).
- Worker (muse/muse-ember-1.0:max) implemented `zug_platform::hotkey`: pure `HotkeyStateMachine` (taps, exact-modifier chords, `MOD_NOREPEAT` key-repeat filtering, `LLKHF_INJECTED` ignore-without-arm, AltGr as extended `VK_RMENU`+Ctrl vs `Ctrl+Alt` chord mismatch) plus safe Win32 wrapper (message-only window `RegisterHotKey(MOD_ALT|MOD_NOREPEAT, VK_SPACE)` with `WH_KEYBOARD_LL` fallback, conflict text naming PowerToys Run/Flow/Raycast). Lab guard returns `HotkeyError::SuppressedInLab` and records the suppressed `RegisterHotKey` before any OS call. `zug_app::hotkey` exposes `AppHotkey::try_install`/`install_launcher_hotkey` (lab short-circuits to `SuppressedInLab`); `main.rs` untouched per brief.
- Evidence: `zug_platform::hotkey::tests` — `tap_triggers_once_on_space_keydown`, `second_press_toggles_while_alt_held`, `space_without_alt_is_ignored`, `chord_mismatch_with_extra_ctrl`/`chord_mismatch_with_extra_shift`, `held_space_repeat_is_filtered_by_norepeat`, `modifier_repeat_does_not_break_trigger`, `injected_events_never_fire_and_do_not_arm`, `altgr_ctrl_plus_extended_rmenu_is_suppressed`/`altgr_reverse_order_is_suppressed`, `rmenu_without_ctrl_is_plain_alt`, `ctrl_plus_left_alt_is_chord_mismatch_not_altgr`, `win32_modifiers_include_norepeat_and_display` (`0x4001`), `conflict_helpers_name_the_combo_and_owners`, `lab_never_installs_hotkey_or_hook`; `zug_app::hotkey::tests::lab_try_install_is_suppressed`. Full gate: `cargo xtask check` green (see report). No new dependency (windows 0.61 features already present).
- Real-Windows run with Raycast closed left unticked for coordinator/user per §4.5/§9.3. Elevated-app coverage: hotkey thread runs at caller integrity (no UAC); optional elevated helper remains future work as noted in module docs. Awaiting Sol review per lane muse+sol-review.
- zug-oracle fixes: (1) `run_message_loop` shutdown checked inside drain loop, `WM_QUIT` breaks outer loop (`'outer` label); (2) LL fallback seeds machine via `seed_held_keys`/`with_held_keys` + `current_held_keys` (`GetAsyncKeyState` snapshot of Ctrl/Shift/Win/Alt/main-key at install, right Alt as extended); new tests `preheld_ctrl_yields_chord_mismatch`, `preheld_shift_yields_chord_mismatch`, `preheld_altgr_yields_altgr_suppressed`, `preheld_space_yields_repeat_suppressed`; (3) module docs record that `WM_HOTKEY` carries no `LLKHF_INJECTED` flag — only `WH_KEYBOARD_LL` filters injected events.
