---
id: WIN-05
title: Maximize / Maximize Height / Maximize Width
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

# WIN-05 — Maximize / Maximize Height / Maximize Width

## Raycast behaviour (parity target)
Same commands.

## Our spec
Same; 'Almost Maximize' (90%).

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-05.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): Maximize / Maximize Width / Maximize Height plus the task brief's Next/Previous Display (`map_to_monitor` proportional map, `map_rect_with_dpi` for explicit DPI scaling, wrap-around `next_display`/`prev_display`). Decision: the proportional map already scales with the monitor-size ratio, so DPI scaling is opt-in via `map_rect_with_dpi` rather than double-applied by default — recorded here so the coordinator can flip it if the taste guide disagrees. Evidence: `planner::tests::center_maximize_and_width_height_variants`, `planner::tests::proportional_monitor_map_preserves_relative_rect`, `planner::tests::next_and_prev_display_wrap_around`, `commands::tests::next_display_plans_the_proportional_rect`. Scenario `lab/scenarios/win-05.toml` is the runnable smoke (shell wiring deferred). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
