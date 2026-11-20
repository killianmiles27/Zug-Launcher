---
id: WIN-02
title: "Thirds & two-thirds"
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

# WIN-02 — Thirds & two-thirds

## Raycast behaviour (parity target)
First/Center/Last Third, First/Last Two Thirds.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-02.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): thirds planner `crate::planner::third_rect` (First/Center/Last Third, First/Last Two Thirds) shares grid split helper with quarters/sixths (exact edge sharing). Evidence: `planner::tests::thirds_and_two_thirds_partition_the_width`, `commands::tests::every_command_is_found_by_its_name_and_keywords` (incl. "two thirds" ranking both wide thirds top-2). Scenario `lab/scenarios/win-02.toml` is the runnable smoke (shell wiring deferred to `zug-app` integration, outside owned paths). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed on the branch.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
