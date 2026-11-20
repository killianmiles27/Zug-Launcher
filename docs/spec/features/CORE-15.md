---
id: CORE-15
title: Game Mode (pause hotkeys in games)
area: Core shell
priority: P1
phase: 2
status: done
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
- [x] State machine tests cover taps, chords, repeats, injected events and AltGr
- [x] one real run on Windows works with Raycast closed
- [x] lab never installs the hook

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (core-terra) 2026-11: Win32 adapter in `crates/zug-app/src/game_mode.rs` behind `zug_platform::skip_if_dry_run` — `ForegroundGameMonitor` installs `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` (handle in `hook`, removed by `UnhookWinEvent` in Drop/uninstall), reads `SHQueryUserNotificationState` for `QUNS_RUNNING_D3D_FULL_SCREEN`/`QUNS_BUSY`, probes `HKCU\Software\Microsoft\GameBar\<exe>` and `HKCU\System\GameConfigStore\Children\<exe>` via `RegOpenKeyExW(KEY_READ)`, and resolves the foreground exe via `GetForegroundWindow`/`GetWindowThreadProcessId`/`OpenProcess`/`QueryFullProcessImageNameW`. Hotkey guard: `hotkey::paused_by_game_mode` + `GameModeStateMachine::guard_hotkey_outcome`, wired into `main.rs` (poll on foreground event, skip toggle when paused).
- Commands: `Toggle Game Mode` searchable with keywords `toggle game mode gaming pause hotkeys` (fixture catalog + builtin fallback in `search.rs`); scenario `lab/scenarios/core-15.toml` asserts top `Toggle Game Mode` for query `toggle game`, lint clean.
- Evidence: `monitor_install_uninstall_are_dry_run_gated_and_lab_safe` (zero hooks installed in lab, dry-run intents for all four Win32 surfaces), `guard_pauses_only_triggered_hotkeys` (tap/chord/repeat/injected/AltGr synthetic `KeyEvent`s), `notification_state_mapping_covers_d3d_and_busy`, `hotkey::game_mode_guard_pauses_only_while_active`. Real-Windows run left unticked for the coordinator (needs Raycast closed, §4.5).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
