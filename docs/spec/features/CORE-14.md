---
id: CORE-14
title: Automatically show taskbar while open
area: Core shell
priority: P2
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

# CORE-14 — Automatically show taskbar while open

## Raycast behaviour (parity target)
Setting: auto-hidden taskbar reveals itself while Raycast is open (v2.2).

## Our spec
Same.

## Windows API / hook
SHAppBarMessage(ABM_GETSTATE) + show taskbar window (Shell_TrayWnd)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-14.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
