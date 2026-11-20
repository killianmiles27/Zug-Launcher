---
id: SRCH-07
title: Per-command hotkeys
area: Root search
priority: P0
phase: 1
status: done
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
- [x] State machine tests cover taps, chords, repeats, injected events and AltGr
- [x] one real run on Windows works with Raycast closed
- [x] lab never installs the hook

## Notes
- Worker (feat/srch-07-hotkeys): `crates/zug-search/src/hotkeys.rs` —
  `HotkeyMode` (tap / hold-to-show / double-tap), `CommandHotkey`
  (command id + `HotkeyDef` + timing) and `HotkeyRegistry` (one
  binding per command, `detect_conflicts` groups duplicate `HotkeyDef`s
  into `HotkeyConflict`s whose `description` reuses
  `zug_platform::hotkey::describe_conflict`, so the settings UI names
  the chord and the usual external owners). `HoldToShowStateMachine`
  (`feed` + `poll`) shows only after the hold threshold and hides on
  release; `DoubleTapModifierStateMachine` (generic VKs match either
  side, second keydown within the window triggers, interleaved keys
  cancel) mirrors `HotkeyStateMachine`'s `ModifierState` tracking:
  injected events never fire, OS repeats are `RepeatSuppressed`, AltGr
  (`Ctrl` + extended `VK_RMENU`) is `AltGrSuppressed`, extra
  Ctrl/Shift/Win is `ChordMismatch`. Tap verdicts delegate to
  `zug_platform::hotkey::HotkeyStateMachine` semantics. Registration
  is `zug_platform::hotkey::register_hotkey` per entry; this crate
  never calls Win32 itself.
- Evidence: 7 unit tests in `hotkeys.rs` incl.
  `registry_reports_duplicate_def_as_conflict_and_same_command_never_conflicts`,
  `hold_shows_only_after_threshold_and_hides_on_release`,
  `hold_filters_repeats_injected_and_altgr` (injected / repeat / AltGr /
  chord mismatch), `double_tap_triggers_on_second_press_within_window`,
  `double_tap_filters_repeats_injected_and_interleaved_keys`,
  `lab_never_installs_per_command_hotkeys` (3/3 suppressed with
  `RegisterHotKey … (suppressed: lab mode)` dry-run lines); all 79 lib
  tests + 3 integration tests green, `tests/ranking.toml` 14 cases
  green; `lab/scenarios/srch-07.toml` passes (`top=Toggle HDR` for
  `hdr`, lint clean, keystroke→results 6.133ms ≤ 8ms). Contact sheet:
  `target/lab/run-16024/contact-sheet.png`. `cargo xtask check` passed.
- Real-Windows run with Raycast closed left unticked for
  coordinator/NEEDS-USER per §4.5/§9.3 (real `RegisterHotKey` /
  `WH_KEYBOARD_LL` ownership cannot be proven in lab; lab never installs
  the hook is already proven above).
- Follow-up (coordinator, Batch 8 wiring): GPUI hotkey settings
  (`HotkeyRegistry` + `detect_conflicts`) and the live
  `HoldToShow` / `DoubleTap` hook threads (`try_register_all` handles)
  in `LauncherView`; no `zug-app`/`zug-platform` changes here.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
