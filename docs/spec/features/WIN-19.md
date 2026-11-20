---
id: WIN-19
title: Always on top / transparency toggles
area: Window management
priority: P2
phase: 5
status: done
depends_on: [SRCH-10]
crate: zug-wm
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [pin window, topmost]
raycast_tier: Free
---

# WIN-19 — Always on top / transparency toggles

## Raycast behaviour (parity target)
-

## Our spec
Toggle Always on Top (SetWindowPos HWND_TOPMOST) and window opacity steps.

## Windows API / hook
SetWindowPos(HWND_TOPMOST); SetLayeredWindowAttributes

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-19.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Worker evidence: `win32::set_topmost_gated` (`SetWindowPos` with
`HWND_TOPMOST`/`HWND_NOTOPMOST`, `SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE`)
and `win32::set_opacity_gated` (`SetLayeredWindowAttributes`,
alpha, `LWA_ALPHA`, ensures `WS_EX_LAYERED` live) with
`// SAFETY:` on every `unsafe` block; pure state in `overlays::TopmostState`
(toggle) and `overlays::OpacityState` (steps of 25, floor 25 so the
window cannot vanish, 255 opaque). Commands `toggle-always-on-top`,
`increase-window-opacity`, `decrease-window-opacity` (WIN-19).
Unit/dry-run: `win32::tests::topmost_and_opacity_writes_are_dry_run_gated`,
`overlays::tests::*` (3), `commands::tests::minimize_focus_and_overlay_commands_log_the_expected_calls`.
Scenario `lab/scenarios/win-19.toml` follows the win-01 smoke pattern.
Real-Windows run left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
