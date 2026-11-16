---
id: APP-05
title: Run as administrator
area: Applications
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [admin, elevated]
raycast_tier: Free
---

# APP-05 — Run as administrator

## Raycast behaviour (parity target)
Action available.

## Our spec
Ctrl+Shift+Enter = run as admin.

## Windows API / hook
ShellExecuteExW verb 'runas'

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-05.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
