---
id: WIN-14
title: "Layouts (multi-window, launch apps)"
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

# WIN-14 — Layouts (multi-window, launch apps)

## Raycast behaviour (parity target)
Up to 8 windows/display, can launch apps/quicklinks; other windows leave/minimize/close; Save Current Layout; layout forms native snap group.

## Our spec
Same; layouts per monitor-setup (auto-apply when docking).

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-14.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: new `layouts` module — `MAX_LAYOUT_WINDOWS = 8`,
`LayoutTile { app, quicklink, left/top/width/height_frac }`,
`MonitorSetup` (count + sizes + DPI fingerprint; `matches` gates
auto-apply on docking), `save_current_layout` (work-area fractions,
capped at 8), `plan_layout` (app-preferred matching, order
fallback) and `apply_layout_multi` (compensated moves with
restore-first + Undo push; unmatched windows per
`OthersAction` leave/minimize/close). Quicklink spawning stays with
the shell surface (documented in `layouts.rs`). Commands
`save-current-layout` (dry-run `SaveLayout` record) and
`apply-two-column-layout` (left tile via `apply_layout`, logs
`SetWindowPos`) (WIN-14). Unit/dry-run: six `layouts::tests::*`.
Scenario `lab/scenarios/win-14.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
