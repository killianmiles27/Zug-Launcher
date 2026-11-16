---
id: CORE-04
title: Monitor placement (cursor / active window / primary)
area: Core shell
priority: P0
phase: 1
status: not-started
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
- [ ] lab/scenarios/core-04.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
