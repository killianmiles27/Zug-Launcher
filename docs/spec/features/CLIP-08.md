---
id: CLIP-08
title: Pin / rename / edit / delete entries
area: Clipboard history
priority: P1
phase: 2
status: not-started
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CLIP-08 — Pin / rename / edit / delete entries

## Raycast behaviour (parity target)
Rename, pin, delete, edit before paste, bulk delete last 5/15/30 min or 1/24 h.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-08.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
