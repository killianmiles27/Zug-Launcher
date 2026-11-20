---
id: WIN-11
title: Toggle Grid Overlay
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

# WIN-11 — Toggle Grid Overlay

## Raycast behaviour (parity target)
Pick region on grid; respects gaps.

## Our spec
Same, keyboard-driven (type cell letters).

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-11.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: new `grid` module — `GridSpec` (default 3×3,
letters a–i), `GridState` (overlay `visible` + pending first cell;
first keypress stores, second yields the (first, second) pair),
`parse_grid_cell` (letter + `col,row` forms), gap-aware
`cell_rect`/`range_rect` via `planner::grid_cell_rect` /
`grid_range_rect`, and `apply_grid_rect` (restore-stack push,
`SW_RESTORE` first when maximized, compensated `SetWindowPos`).
Command `toggle-grid-overlay` (WIN-11) returns the dry-run
`ToggleGridOverlay` record; placement itself logs `SetWindowPos`.
Unit/dry-run: five `grid::tests::*` (toggle/pending, pair reset,
letter map, gap-aware rects, compensated log).
Scenario `lab/scenarios/win-11.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
