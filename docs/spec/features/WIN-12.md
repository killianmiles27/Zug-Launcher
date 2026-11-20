---
id: WIN-12
title: "Window & screen gaps"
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

# WIN-12 — Window & screen gaps

## Raycast behaviour (parity target)
Window gap + screen gap settings.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-12.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: `WmGaps { screen_gap, window_gap }` in `types`
(clamped `0..=64`, default zero = pre-gap layout) and
`planner::apply_gaps` (monitor-aware: outer sides inset by
`screen_gap`, inner sides by `window_gap/2`, so neighbours share
exactly `window_gap`; `planner::inset_work_area` for the gapped
work area). Snap-family `plan_command` targets are gap-aware
(steps/exact/fullscreen stay verbatim). Command `set-window-gaps`
(8,8) returns the `SetWindowGaps` dry-run record (settings write;
no Win32 call by design — gaps shape the next `SetWindowPos`).
Unit/dry-run: `types::tests::gaps_default_to_zero_and_clamp_into_range`,
`planner::tests::gaps_inset_outer_by_screen_gap_and_inner_by_half_window_gap`,
`commands::tests::edge_exact_custom_and_demo_plans_are_expected_rects`,
`commands::tests::grid_gaps_and_save_return_dry_run_records_without_moving`.
Scenario `lab/scenarios/win-12.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
