---
id: WIN-16
title: Focus Next / Previous App Window
area: Window management
priority: P1
phase: 2
status: done
depends_on: [SRCH-10]
crate: zug-wm
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [window, snap, tile, resize]
raycast_tier: Free
---

# WIN-16 — Focus Next / Previous App Window

## Raycast behaviour (parity target)
Cycle windows of the focused app.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-16.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: `display::same_app_windows` (real windows,
case-insensitive app match with pid fallback, minimized kept so
they can be restored), `next_focus_window` (cycle ±1 with
wrap-around; unknown current cycles to first/last; empty set →
`NoWindow`) and `apply_focus_cycle` (restore-first when minimized,
then gated `SetForegroundWindow`). Commands
`focus-next-app-window` / `focus-previous-app-window` (WIN-16).
Unit/dry-run: `display::tests::focus_cycles_same_app_windows_with_wrap_around`,
`display::tests::focus_restore_then_foregrounds_and_logs`,
`commands::tests::minimize_focus_and_overlay_commands_log_the_expected_calls`.
Scenario `lab/scenarios/win-16.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
