---
id: CLIP-10
title: QR code extraction
area: Clipboard history
priority: P2
phase: 2
status: not-started
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [qr]
raycast_tier: Free
---

# CLIP-10 — QR code extraction

## Raycast behaviour (parity target)
Extract text/links from QR codes.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
rqrr

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-10.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
