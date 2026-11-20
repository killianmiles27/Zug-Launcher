---
id: WIN-04
title: Sixths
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

# WIN-04 — Sixths

## Raycast behaviour (parity target)
Top/Bottom Left/Center/Right Sixth.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-04.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): this spec file covers Sixths (3×2 grid, `crate::planner::sixth_rect`). The task brief's WIN-04 bullets (Center / Almost Maximize 85%/90% configurable / Maximize / Fullscreen / Make Larger / Make Smaller) are also implemented — catalogued as `center-window`, `almost-maximize-window`, `make-window-larger/smaller` (feature WIN-04) plus `maximize-window`/`toggle-fullscreen` — so both readings are covered. Almost Maximize reads `WmConfig::almost_max_percent` (default 90, clamped 50..=100); scaling is about the window center clamped to the work area. Evidence: `planner::tests::quarters_fourths_and_sixths_tile`, `planner::tests::almost_maximize_and_reasonable_size_respect_config`, `planner::tests::fullscreen_uses_the_full_monitor_rect` (fullscreen uses `rcMonitor` via `MonitorWorkArea::full_rect`, maximize uses `rcWork`). Scenario `lab/scenarios/win-04.toml` is the runnable smoke (shell wiring deferred). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
