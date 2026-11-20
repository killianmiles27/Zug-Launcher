---
id: WIN-07
title: Toggle Fullscreen / Restore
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

# WIN-07 — Toggle Fullscreen / Restore

## Raycast behaviour (parity target)
Fullscreen toggle; Restore previous size & position.

## Our spec
Same; restore stack (multi-level undo).

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-07.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): per-HWND multi-level restore stack (`crate::restore::RestoreStack` — every applied layout pushes the previous rect; Undo pops) plus `FullscreenTracker` (toggle twice restores the exact rect). Evidence: `restore::tests::restore_stack_pops_in_reverse_order_per_window`, `restore::tests::fullscreen_toggle_round_trips`, `commands::tests::undo_and_fullscreen_toggle_round_trip_through_execute` (incl. honest `NothingToUndo` refusal). Scenario `lab/scenarios/win-07.toml` is the runnable smoke (shell wiring deferred). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed on the branch.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
