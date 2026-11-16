---
id: DATA-03
title: Import from Raycast
area: "Data & sync"
priority: P2
phase: 5
status: not-started
depends_on: [CORE-22]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [migrate]
raycast_tier: Free
---

# DATA-03 — Import from Raycast

## Raycast behaviour (parity target)
Import & Export (.rayconfig).

## Our spec
Import snippets/quicklinks JSON exports and providers.yaml directly; investigate .rayconfig format (believed encrypted).

## Windows API / hook
-

## Rust crates
serde_json

## Verify by
Unit + lab scenario

## Done when
- [ ] lab/scenarios/data-03.toml passes and behaviour matches 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
