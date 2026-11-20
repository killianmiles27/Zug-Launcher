---
id: WIN-03
title: "Quarters & fourths"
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

# WIN-03 — Quarters & fourths

## Raycast behaviour (parity target)
Top-left/right, bottom-left/right quarter; First–Last Fourth.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-03.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): quarters (`crate::planner::quarter_rect`, 2×2) plus First–Last Fourth vertical slices (`fourth_rect`, 4×1) — the spec file's "First–Last Fourth" is implemented as vertical fourths; rename if the 2×2-fourths reading was intended. Evidence: `planner::tests::quarters_fourths_and_sixths_tile`, `commands::tests::every_command_is_found_by_its_name_and_keywords`. Scenario `lab/scenarios/win-03.toml` is the runnable smoke (shell wiring deferred to `zug-app` integration). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed on the branch.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
