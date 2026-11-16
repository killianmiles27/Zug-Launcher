---
id: SNIP-03
title: Search / create / edit snippets
area: Snippets
priority: P0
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

# SNIP-03 — Search / create / edit snippets

## Raycast behaviour (parity target)
Search by name/keyword/content, tags, pin, duplicate; 65K char cap.

## Our spec
Same + rich text (HTML/RTF) snippets, folders.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/snip-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
