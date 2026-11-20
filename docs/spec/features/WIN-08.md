---
id: WIN-08
title: Move Up/Down/Left/Right (to edge)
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

# WIN-08 — Move Up/Down/Left/Right (to edge)

## Raycast behaviour (parity target)
Move to screen edge.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-08.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: `planner::move_to_edge_rect` (size preserved,
screen-gap-aware; the other axis is clamped inside the gapped area,
oversized windows shrink to fit); commands `move-window-to-{top,bottom,left,right}-edge`
(WIN-08). Snap plans in `plan_command` are gap-aware via
`planner::apply_gaps` (outer `screen_gap`, inner `window_gap/2`).
Unit/dry-run (zug-wm, 76 tests pass):
`planner::tests::move_to_edge_preserves_size_and_respects_screen_gap`,
`commands::tests::edge_exact_custom_and_demo_plans_are_expected_rects`,
`commands::tests::edge_exact_custom_and_layout_moves_log_setwindowpos`
(compensated `SetWindowPos` in dry-run log), catalogue keyword checks.
Scenario `lab/scenarios/win-08.toml` follows the win-01 smoke pattern
(llint clean + perf); behaviour itself is asserted in unit tests
because window commands surface via `find_commands` until the
zug-app integration lands. Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
