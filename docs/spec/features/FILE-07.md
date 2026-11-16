---
id: FILE-07
title: Quick Look preview (Ctrl+Y)
area: File search
priority: P1
phase: 2
status: not-started
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [preview, peek]
raycast_tier: Free
---

# FILE-07 — Quick Look preview (Ctrl+Y)

## Raycast behaviour (parity target)
Quick Look preview of files; SVGs preview as images.

## Our spec
Native renderers: images (incl. HEIC via WIC), SVG (resvg), text/code (syntax highlighted), markdown, PDF first pages, video poster. Fallback: hosting system IPreviewHandler.

## Windows API / hook
WIC (IWICImagingFactory); IPreviewHandler; Windows.Data.Pdf

## Rust crates
resvg, syntect, pulldown-cmark

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/file-07.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
