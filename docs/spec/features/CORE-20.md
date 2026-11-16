---
id: CORE-20
title: "Crash recovery & watchdog"
area: Core shell
priority: P1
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

# CORE-20 — Crash recovery & watchdog

## Raycast behaviour (parity target)
Recovers when WebView2 process crashes (v2.8).

## Our spec
No WebView in the core path. Extensions/AI run in child processes; host restarts them; hotkey thread never blocks on them.

## Windows API / hook
Job objects (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-20.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker (feat/core-p1-rest, 2026-11): platform `crates/zug-platform/src/watchdog.rs` creates the kill-on-close Job Object behind dry-run (fake handle in lab); app `crates/zug-app/src/watchdog.rs` implements Stopped/Starting/Running/BackingOff/Failed with 500/1000/2000/4000/8000 ms capped backoff and `WatchdogManager`; 8 unit tests prove lifecycle, budget exhaustion and FakeClock restarts. Scenario `lab/scenarios/core-20.toml` passes (top Toggle HDR, lint clean, keystroke 0.03 ms); contact sheet `target/lab/run-16336/contact-sheet.png` reviewed vs tokens. `cargo xtask check` passed; hotkey-thread non-blocking (pure state machine, no waits); no Perf Budget regression.
