---
id: CORE-07
title: Compact mode vs Expanded window mode
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [compact, expanded, window mode]
raycast_tier: Free
---

# CORE-07 — Compact mode vs Expanded window mode

## Raycast behaviour (parity target)
Settings > General > Window Mode: Compact (bar only until you type) or Expanded. 'Show Favorites in Compact Mode' shows favorite icons in the bar.

## Our spec
Same. Height animates bar→list with spring (180 ms) — no flash. Favorites as icon strip in compact bar, Ctrl+1..9 to launch.

## Windows API / hook
SetWindowPos inside DirectComposition-animated resize; or fixed-size transparent window and animate content only (no OS resize = no flicker).

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-07.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
