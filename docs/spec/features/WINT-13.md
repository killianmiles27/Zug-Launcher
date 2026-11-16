---
id: WINT-13
title: Notes (floating markdown notes)
area: Windows integration
priority: P1
phase: 5
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [notes, scratchpad]
raycast_tier: Free
---

# WINT-13 — Notes (floating markdown notes)

## Raycast behaviour (parity target)
Raycast Notes: floating notes window, markdown, todos, images, send to AI.

## Our spec
Notes are plain .md files in a folder you own (sync with OneDrive/git). Floating always-on-top window toggle; Ctrl+J send to AI.

## Windows API / hook
-

## Rust crates
comrak or pulldown-cmark

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-13.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
