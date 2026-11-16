---
id: CLIP-04
title: Clipboard History view (list + preview)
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

# CLIP-04 — Clipboard History view (list + preview)

## Raycast behaviour (parity target)
Search, filter by type (Text/Images/Files/Links/Emails/Colors), preview, link previews.

## Our spec
Same + filter by source app; image thumbnails; color swatch; char/word count in details.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-04.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
