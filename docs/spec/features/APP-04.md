---
id: APP-04
title: Launch / focus running app
area: Applications
priority: P0
phase: 1
status: not-started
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
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
