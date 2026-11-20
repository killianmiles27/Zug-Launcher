---
id: WIN-15
title: Minimize on This Display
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

# WIN-15 — Minimize on This Display

## Raycast behaviour (parity target)
Per-monitor show desktop.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-15.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: new `display` module — `windows_on_display`
(real, visible, non-minimized, on the monitor; order preserved),
`plan_minimize_on_display` and `minimize_on_display` (one gated
`ShowWindow(SW_MINIMIZE)` per window; empty display is a no-op,
not an error). Command `minimize-windows-on-display` (WIN-15) logs
`count=N ShowWindow SW_MINIMIZE`. Unit/dry-run:
`display::tests::on_display_keeps_only_visible_non_minimized_real_windows`,
`display::tests::minimizing_logs_sw_minimize_once_per_window`,
`commands::tests::minimize_focus_and_overlay_commands_log_the_expected_calls`.
Scenario `lab/scenarios/win-15.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
