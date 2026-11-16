---
id: CLIP-06
title: Paste as plain text
area: Clipboard history
priority: P0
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

# CLIP-06 — Paste as plain text

## Raycast behaviour (parity target)
Action + 'Prefer pasting as plain text' setting.

## Our spec
Same; also global 'Paste as plain text' hotkey (Ctrl+Shift+Alt+V) independent of history.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
