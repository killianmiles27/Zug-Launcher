---
id: DATA-04
title: "Themes & theme editor (free)"
area: "Data & sync"
priority: P2
phase: 5
status: not-started
depends_on: [CORE-22]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [theme, colors]
raycast_tier: Pro
---

# DATA-04 — Themes & theme editor (free)

## Raycast behaviour (parity target)
Theme Studio is Pro.

## Our spec
Theme = TOML of design tokens (see docs/spec/design-tokens.toml); live preview editor; ship 'Zug Night' (default), 'Glacier', 'Black Ice', light 'Firn'.

## Windows API / hook
-

## Rust crates
toml

## Verify by
Unit + lab scenario

## Done when
- [ ] lab/scenarios/data-04.toml passes and behaviour matches 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
