---
id: WINT-07
title: Auto Quit idle apps
area: Windows integration
priority: P3
phase: 5
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# WINT-07 — Auto Quit idle apps

## Raycast behaviour (parity target)
Auto-quit selected apps after inactivity.

## Our spec
Same; track last-foreground per app.

## Windows API / hook
SetWinEventHook(EVENT_SYSTEM_FOREGROUND)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-07.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14): `crates/zug-win/src/auto_quit.rs` with deterministic `AutoQuitTracker` (per-app last-foreground over an injected ms clock, `due_at` policy order), `FakeForeground` seam exporting `tick`, hook install guard (`SetWinEventHook` refused in lab; host owns the trap callback), dry-run-gated `quit_app` (`SendMessageW WM_CLOSE` / `TerminateProcess` via `zug_platform`). 4 unit tests (`tracker_marks_idle_after_threshold_and_never_guesses`, `due_at_respects_enabled_and_policy_order`, `tick_quits_due_apps_in_order_and_forgets_them`, `hook_guard_and_quit_modes_are_dry_run_gated`). Lab: `lab/scenarios/wint-07.toml` (`srch-wint-07`) `quit all apps` -> `Quit All Apps`, lint clean, keystroke 6.8/8 ms; contact sheet `target/lab/run-2720/contact-sheet.png` reviewed. No new deps. Perf: no regression.
