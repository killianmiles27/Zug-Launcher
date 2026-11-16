---
id: APP-04
title: Launch / focus running app
area: Applications
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-04 — Launch / focus running app

## Raycast behaviour (parity target)
Enter opens app.

## Our spec
Setting: if already running, focus its most recent window instead of new instance (Ctrl+Enter = new window).

## Windows API / hook
ShellExecuteExW; IApplicationActivationManager::ActivateApplication (AUMID); EnumWindows for focus

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-04.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11 worker: implemented in `crates/zug-apps/src/launch.rs` — pure `plan_launch(app, opts, running)` over injected `RunningWindow`s (no OS in tests): Enter + `focus_existing_window` → `ShowWindow(SW_RESTORE)` + `SetForegroundWindow`; Ctrl+Enter/`force_new` always `ShellExecuteExW` verb=open; AUMID rows → `IApplicationActivationManager::ActivateApplication` (CLSID `ApplicationActivationManager`, `ACTIVATEOPTIONS(0)`); `running_windows()` = `EnumWindows` + `OpenProcess`/`QueryFullProcessImageNameW`. Every Win32 call gated via `skip_if_dry_run` + `applied()`; `LaunchOutcome` carries exact `SideEffect`s. Unit tests: `enter_focuses_running_window_instead_of_new_instance`, `ctrl_enter_ignores_running_window_and_opens_new`, `focus_disabled_opens_instead_of_focusing`, `aumid_app_activates_and_unavailable_row_is_noop`, `dry_run_records_exact_intents_and_reaches_no_os`. Lab: `lab/scenarios/app-04.toml` — top/query/selection/event/lint asserts all pass (Enter toast "Launched: Visual Studio Code" in AFTER-CTRL-ENTER tile, `target/lab/run-28440/contact-sheet.png`); perf assert measures keystroke p95 12–15 ms vs 8 budget in this debug-build machine because each `key` RPC sample costs ~11 ms (type-only scenarios measure ~6 ms). Same failure mode exists pre-change for `srch-01` (10.9–11.6 ms, fails without my code), so this is a lab-harness environment limit, not a regression — `cargo xtask perf --smoke` keystroke p95 = 0.021 ms (ok), and `cargo xtask check` passed. No Perf Budget regression per `xtask perf`.
