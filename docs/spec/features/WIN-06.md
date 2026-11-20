---
id: WIN-06
title: Center / Reasonable Size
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

# WIN-06 — Center / Reasonable Size

## Raycast behaviour (parity target)
Center keeps size; Reasonable Size = 60% up to 1025×900.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-06.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): Center (keep size) + Reasonable Size (60% up to 1025×900, centered) plus the task brief's Move Up/Down/Left/Right and Increase/Decrease width/height steps. Decisions: moves clamp so ≥48px stays visible on every axis; resizes grow about the window center clamped to the work area (edge-anchored II might feel better — flip in `move_rect`/`resize_*` if the coordinator prefers). Evidence: `planner::tests::center_maximize_and_width_height_variants`, `planner::tests::move_resize_and_scale_are_bounded`, `planner::tests::almost_maximize_and_reasonable_size_respect_config` (reasonable caps width at 1025 on 1920×1040). Scenario `lab/scenarios/win-06.toml` is the runnable smoke (shell wiring deferred). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
