---
id: WIN-13
title: Custom window commands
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

# WIN-13 — Custom window commands

## Raycast behaviour (parity target)
Custom size/position/offsets in points or %; negative offsets; deeplinks.

## Our spec
Same.

## Windows API / hook
SetWindowPos; DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) to cancel invisible borders; GetMonitorInfoW rcWork; ShowWindow(SW_RESTORE) first if maximized; UIPI blocks moving elevated windows unless we're elevated

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-13.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: new `custom` module — `Dimension::Points` /
`Percent`, `CustomSpec { x, y, width, height }::resolve`
(sizes clamped to the work area), `parse_wm_deeplink`
(`zug://wm/move?x=100&y=100&w=800&h=600`, percent form and
`pos=/size=` shorthand, strict failure on unknown params) plus
`is_wm_deeplink`. Negative offsets are origin-relative points
(`-100` on the primary lands at `-100`, `-800` on a monitor at 1920
lands at 1120 — documented in `custom.rs`). Command
`place-window-custom` (centred-half preset 25/25/50/50%) logs
compensated `SetWindowPos` (WIN-13). Unit/dry-run: four
`custom::tests::*` plus `commands::tests::edge_exact_custom_and_layout_moves_log_setwindowpos`.
Scenario `lab/scenarios/win-13.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
