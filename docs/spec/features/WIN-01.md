---
id: WIN-01
title: "Halves: Left/Right/Top/Bottom Half"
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

# WIN-01 — Halves: Left/Right/Top/Bottom Half

## Raycast behaviour (parity target)
Left, Right, Top, Bottom Half; halves can cycle sizes or move between screens.

## Our spec
Same; cycle 1/2→2/3→1/3 on repeat.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-01.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): pure planner `crate::planner` — `half_rect`/`plan_half_cyclic` (1/2 → 2/3 → 1/3 cycle, tiling splits share edges on odd widths); 44-entry catalogue in `crate::commands` (`window-left-half` etc., Verb+Object titles, keywords/aliases per spec). Evidence (40 `zug-wm` unit tests, all green): `planner::tests::halves_partition_the_work_area`, `planner::tests::half_cycle_runs_one_half_two_thirds_one_third`, `commands::tests::every_command_is_found_by_its_name_and_keywords` (every title + keyword spot-checks hit first via `zug-search`), `commands::tests::dry_run_logs_the_expected_win32_call_for_left_half` (border-compensated `x=-8 cx=976` over an 8px inset), `commands::tests::maximized_windows_are_restored_before_moving` (`ShowWindow SW_RESTORE` precedes `SetWindowPos`). Scenario `lab/scenarios/win-01.toml` is the runnable smoke (shell search does not surface WM commands until the `zug-app` integration, outside this task's owned paths — documented in the scenario header). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed on the branch.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
