---
id: WINT-09
title: "Emoji & Symbols picker"
area: Windows integration
priority: P0
phase: 2
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [emoji, symbol, unicode]
raycast_tier: Free
---

# WINT-09 — Emoji & Symbols picker

## Raycast behaviour (parity target)
Search emoji & symbols; skin tones; recent.

## Our spec
CLDR keywords in many languages; skin-tone memory; symbols (arrows, math, currency, box-drawing, kaomoji). Colored glyphs via DirectWrite color fonts.

## Windows API / hook
DirectWrite (Segoe UI Emoji)

## Rust crates
emojis

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-09.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
