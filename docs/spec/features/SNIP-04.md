---
id: SNIP-04
title: Import / export snippets
area: Snippets
priority: P1
phase: 2
status: not-started
depends_on: [SNIP-01]
crate: zug-snip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# SNIP-04 — Import / export snippets

## Raycast behaviour (parity target)
JSON import/export; imports TextExpander, aText, Espanso, PhraseExpress.

## Our spec
Same + import Raycast export JSON.

## Windows API / hook
-

## Rust crates
serde_json, serde_yaml (Espanso)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/snip-04.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
