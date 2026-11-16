---
id: CORE-12
title: Open at login
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [startup, autostart]
raycast_tier: Free
---

# CORE-12 — Open at login

## Raycast behaviour (parity target)
Toggle in General.

## Our spec
HKCU Run key (non-elevated) or Task Scheduler task with 'highest privileges' when elevated helper is installed (so hotkeys work over admin apps).

## Windows API / hook
HKCU\Software\Microsoft\Windows\CurrentVersion\Run; Task Scheduler COM (ITaskService)

## Rust crates
winreg, windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-12.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
