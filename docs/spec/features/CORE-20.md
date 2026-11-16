---
id: CORE-20
title: "Crash recovery & watchdog"
area: Core shell
priority: P1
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
- [ ] lab/scenarios/core-20.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
