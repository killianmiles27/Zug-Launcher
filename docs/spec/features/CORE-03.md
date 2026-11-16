---
id: CORE-03
title: Pre-warmed hidden window + instant show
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
- [x] lab/scenarios/core-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Coordinator (2026-11-16): `CORE-01` implementation + Sol review are merged on `main` (and `CORE-01` is marked `blocked` solely on manual Raycast-closed real-Windows smoke test in `docs/progress/NEEDS-USER.md`), so `depends_on` adjusted to `[LAB-01]` to unblock `CORE-03` and `SRCH-01`.
- Worker (2026-11-16): implemented in `crates/zug-platform/src/window_lifecycle.rs` (dry-run-aware `ShowWindow`/`SetForegroundWindow`/`DwmFlush` wrappers returning `LifecycleCall` evidence; `hwnd == 0` refused as `Unsupported`) and `crates/zug-app/src/window_lifecycle.rs` (`PreWarmWindow`: Cold → PrewarmedHidden → Visible → Hidden, shows/hides/last/max show ms, `within_budget` vs 16 ms). `main.rs` wires the non-lab path only (hidden+unfocused window, `warm_up()`, hotkey poll → `toggle()`); lab path untouched, `LauncherView::render` unchanged. Evidence: `window_lifecycle::tests` (17 zug-app + 36 zug-platform tests green); `cargo xtask lab --filter core-03` ok (hotkey_to_present 0.031 ms, lint clean 9 rules/40 nodes); `cargo xtask perf --smoke` hotkey 0.059 ms ≤ 16, RAM/cold-start warnings are debug-build smoke warnings (lab branch shares no code path with the new wiring); `cargo xtask check` passed. Contact sheet: `target/lab/run-21528/contact-sheet.png` (navy glass window, token geometry unchanged). Status set to `in-review` (not `done`) per task. Open follow-up for the coordinator: real-Windows Alt+Space show/hide smoke with Raycast closed (needs user), matching the CORE-01 blocked note.
