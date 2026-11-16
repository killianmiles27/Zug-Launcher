---
id: CORE-11
title: Interface size (S / M / L)
area: Core shell
priority: P1
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [font size, zoom]
raycast_tier: Free
---

# CORE-11 — Interface size (S / M / L)

## Raycast behaviour (parity target)
Three interface sizes.

## Our spec
Three sizes plus free scale slider 90–130%. All metrics derive from one scale token.

## Windows API / hook
-

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-11.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
