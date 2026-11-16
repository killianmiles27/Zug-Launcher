---
id: WINT-03
title: Games launcher
area: Windows integration
priority: P2
phase: 5
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [games, steam]
raycast_tier: Free
---

# WINT-03 — Games launcher

## Raycast behaviour (parity target)
Finds games from Steam, Epic, GOG, Battle.net, Ubisoft, EA, itch, Xbox, GeForce NOW, Riot, Rockstar, Battlestate, Roblox + Game Config Store.

## Our spec
Same; parse Steam libraryfolders.vdf + appmanifest_*.acf, Epic manifests, GOG registry, Xbox via MSIX.

## Windows API / hook
Registry + launcher manifest files

## Rust crates
keyvalues-parser (VDF), serde_json

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
