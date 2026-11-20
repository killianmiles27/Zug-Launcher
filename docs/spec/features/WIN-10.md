---
id: WIN-10
title: Resize / Move to exact values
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

# WIN-10 — Resize / Move to exact values

## Raycast behaviour (parity target)
Resize Window, Move Window (e.g. 100,100).

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-10.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: `planner::move_to_position` (exact x,y, size
preserved, verbatim incl. negatives) and `planner::resize_to`
(exact w,h, origin preserved, clamped to the work area);
`custom::parse_pair` accepts `100,100` / `100 100` / `100x100`.
Commands `move-window-to-position` (100,100) and
`resize-window-to-size` (800,600) (WIN-10). Unit/dry-run:
`planner::tests::exact_move_and_resize_keep_the_other_axis`,
`custom::tests::pairs_parse_all_separator_spellings`,
`commands::tests::edge_exact_custom_and_demo_plans_are_expected_rects`,
`commands::tests::edge_exact_custom_and_layout_moves_log_setwindowpos`.
Scenario `lab/scenarios/win-10.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
