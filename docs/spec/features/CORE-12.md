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

- Implementation remains incomplete: standalone zug-platform needs the windows Win32_System_Ole feature for ITaskService Connect and RegisterTaskDefinition; Cargo.toml is outside this task's owned paths. The General settings UI is also outside the owned paths. The scenario currently captures the launcher only and does not verify the toggle.
- Lab smoke: core-12 passed ui-lint; target/lab/run-17296/contact-sheet.png shows an empty launcher frame and does not verify the settings toggle. Acceptance remains pending.
