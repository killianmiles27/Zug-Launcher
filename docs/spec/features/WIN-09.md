---
id: WIN-09
title: Move to Next / Previous Display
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

# WIN-09 — Move to Next / Previous Display

## Raycast behaviour (parity target)
Same.

## Our spec
Keep relative size/position across DPI.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-09.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence (no duplicate commands by design): the existing
WIN-05 commands `window-next-display` / `window-previous-display`
are now DPI-aware — `planner::step_display` maps via
`planner::map_rect_with_dpi` (proportional + `dst.dpi/src.dpi`
scaling). Equal-DPI setups plan exactly the old proportional rect,
so WIN-05 behaviour is unchanged; commands are shared with WIN-05
(no second Next/Previous pair to keep in sync). Unit/dry-run:
`planner::tests::next_display_scales_for_dpi_across_monitors`
(192→96 DPI: 960×1040 → 480×520 re-centred),
`commands::tests::next_display_scales_for_dpi_across_monitors`,
`commands::tests::next_display_plans_the_proportional_rect` (regression).
Scenario `lab/scenarios/win-09.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
