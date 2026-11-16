---
id: CLIP-09
title: OCR text from images
area: Clipboard history
priority: P1
phase: 2
status: not-started
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [ocr, text from image]
raycast_tier: Free
---

# CLIP-09 — OCR text from images

## Raycast behaviour (parity target)
On-device text recognition; searchable.

## Our spec
Windows.Media.Ocr (on-device, free, fast) run in background on image entries.

## Windows API / hook
Windows.Media.Ocr.OcrEngine (WinRT)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-09.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
