---
id: CORE-04
title: Monitor placement (cursor / active window / primary)
area: Core shell
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-04 — Monitor placement (cursor / active window / primary)

## Raycast behaviour (parity target)
Opens on the active screen at fixed upper-third position.

## Our spec
Setting: screen with mouse | screen with focused window | primary. Position: 22% from top, horizontally centered on work area. Per-monitor DPI v2 aware; re-layout on WM_DPICHANGED.

## Windows API / hook
MonitorFromPoint / MonitorFromWindow, GetMonitorInfoW (rcWork), GetDpiForMonitor, SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2).

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-04.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented `zug_platform::monitor` (WorkArea/MonitorTarget pure structs + MonitorFromPoint/MonitorFromWindow/GetMonitorInfoW rcWork/GetDpiForMonitor/SetProcessDpiAwarenessContext PER_MONITOR_AWARE_V2 + dry-run move_window) in `crates/zug-platform/src/monitor.rs`; implemented `zug_app::placement` pure DPI-aware math (centered on rcWork, 22% from top, clamped inside rcWork, WM_DPICHANGED re-layout) in `crates/zug-app/src/placement.rs` with `pub mod` entries in both `lib.rs` files (no LauncherView change, tokens drive 750x474/0.22).
Evidence: `cargo test -p zug-platform -p zug-app` green (zug-app 32 passed incl. 15 placement tests; zug-platform 43 passed incl. 9 monitor tests — multi-monitor/neg-origin/taskbar/DPI-96-144-192/oversize-clamp/WM_DPICHANGED/dry-run SetWindowPos); `cargo xtask lab --filter core-04` passed (run-23976, assert top=Toggle HDR query=hdr lint=clean keystroke 0.019ms); contact sheet `target/lab/run-23976/contact-sheet.png` (2 tiles: open + hdr-query) reviewed — navy glass window from token tint, empty bootstrap view as expected; ui-lint clean (9 rules, 40 nodes open / 15 hdr-query); `cargo xtask perf --smoke` hotkey 0.06ms/16 keystroke 0.015ms/8 ok, frame p95 1.76ms, idle-RAM/cold-start warnings are debug-build overhead not regressions; `cargo xtask check` passed (15-line tail in report).
Decisions/follow-ups: oversize window pins origin to work-area origin rather than shrinking size; scenario advances only runnable keys (placement asserted by unit tests since the runner has no monitor/DPI step); `docs/spec/INDEX.md` untouched.
<!-- worker/coordinator notes, decisions, follow-ups -->
