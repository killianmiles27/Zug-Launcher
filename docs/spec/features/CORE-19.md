---
id: CORE-19
title: Auto-update
area: Core shell
priority: P1
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [update]
raycast_tier: Free
---

# CORE-19 — Auto-update

## Raycast behaviour (parity target)
Background updates; reopen if install fails.

## Our spec
Delta updates from GitHub Releases; signed; rollback on crash-at-start.

## Windows API / hook
-

## Rust crates
velopack

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-19.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
