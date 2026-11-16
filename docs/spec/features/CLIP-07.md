---
id: CLIP-07
title: Paste sequentially
area: Clipboard history
priority: P2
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

# CLIP-07 — Paste sequentially

## Raycast behaviour (parity target)
Pastes items one by one; timeout 30s/1m/3m; Reset Paste Sequence.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-07.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
