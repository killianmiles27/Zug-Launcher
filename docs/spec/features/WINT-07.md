---
id: WINT-07
title: Auto Quit idle apps
area: Windows integration
priority: P3
phase: 5
status: not-started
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
- [ ] lab/scenarios/wint-07.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
