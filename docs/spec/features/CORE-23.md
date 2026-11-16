---
id: CORE-23
title: Pop to root after inactivity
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

# CORE-23 — Pop to root after inactivity

## Raycast behaviour (parity target)
'Pop to Root Search' timeout setting.

## Our spec
Same (Immediately / 10s / 60s / 5 min / Never) + per-command override (e.g. keep AI chat).

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-23.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
