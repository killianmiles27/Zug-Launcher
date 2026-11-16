---
id: CORE-03
title: Pre-warmed hidden window + instant show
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

# CORE-03 — Pre-warmed hidden window + instant show

## Raycast behaviour (parity target)
Window shows on hotkey; v2.8 changelog fixed slowness after idle (WebView2 stack).

## Our spec
Window is created at boot and kept hidden (never destroyed). Hotkey → ShowWindow + SetForegroundWindow in the WM_HOTKEY handler (process holds foreground rights then). GPU swapchain kept alive; first frame already painted with last state. Target: hotkey→visible < 16 ms.

## Windows API / hook
ShowWindow, SetForegroundWindow, DwmFlush; DirectComposition visual retained.

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator (2026-11-16): `CORE-01` implementation + Sol review are merged on `main` (and `CORE-01` is marked `blocked` solely on manual Raycast-closed real-Windows smoke test in `docs/progress/NEEDS-USER.md`), so `depends_on` adjusted to `[LAB-01]` to unblock `CORE-03` and `SRCH-01`.
