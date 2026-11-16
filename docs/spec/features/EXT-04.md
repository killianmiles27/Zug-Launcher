---
id: EXT-04
title: Root search providers from extensions
area: Extensions
priority: P2
phase: 4
status: not-started
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# EXT-04 — Root search providers from extensions

## Raycast behaviour (parity target)
Extensions appear as commands; content mostly inside commands.

## Our spec
Extensions can stream results directly into root search (e.g. GitHub PRs, Notion pages) with their own fuzzy keywords and ranking prior.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/ext-04.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
