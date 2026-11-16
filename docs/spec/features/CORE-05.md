---
id: CORE-05
title: Hide on focus loss
area: Core shell
priority: P0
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

# CORE-05 — Hide on focus loss

## Raycast behaviour (parity target)
Window hides when it loses focus (compact collapses).

## Our spec
Hide on WA_INACTIVE unless a pinned AI chat/notes window. Optional 'keep open while dragging files out'.

## Windows API / hook
WM_ACTIVATE / WM_ACTIVATEAPP

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-05.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
