---
id: APP-08
title: Quit / force quit / restart app
area: Applications
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [kill, end task]
raycast_tier: Free
---

# APP-08 — Quit / force quit / restart app

## Raycast behaviour (parity target)
Quit All Apps, Quit All Except Frontmost, Restart Frontmost App.

## Our spec
Same + Force Quit (TerminateProcess) with list of hung apps first (IsHungAppWindow).

## Windows API / hook
PostMessage WM_CLOSE; TerminateProcess; IsHungAppWindow

## Rust crates
windows, sysinfo

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-08.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
