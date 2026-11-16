---
id: WINT-10
title: Translator
area: Windows integration
priority: P2
phase: 3
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [translate, translation]
raycast_tier: Free
---

# WINT-10 — Translator

## Raycast behaviour (parity target)
Translate command; source/target panels.

## Our spec
Uses your own AI key (any provider) or DeepL key; auto-detect language; pin favorite pairs.

## Windows API / hook
-

## Rust crates
whatlang (detect)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-10.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
