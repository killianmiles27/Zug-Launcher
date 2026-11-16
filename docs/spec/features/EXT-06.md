---
id: EXT-06
title: Extension store = git repos
area: Extensions
priority: P2
phase: 4
status: not-started
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [store, install extension]
raycast_tier: Free
---

# EXT-06 — Extension store = git repos

## Raycast behaviour (parity target)
Raycast Store (curated).

## Our spec
Install from a git URL or local folder; signed manifest; update by tag; dev mode with hot reload.

## Windows API / hook
-

## Rust crates
gix

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/ext-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
