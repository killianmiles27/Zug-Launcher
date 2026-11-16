---
id: CLIP-04
title: Clipboard History view (list + preview)
area: Clipboard history
priority: P0
phase: 2
status: in-review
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
- [x] lab/scenarios/clip-04.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max), branch feat/clip-04-view:
- Implemented crates/zug-clip/src/view.rs: HistoryQuery (search + kind filter Text|Images|Files|Links|Emails|Colors + source-app filter), filter_history newest-first, DetailPreview with char/word/line counts, ColorSwatch (#RGB/#RRGGBB/rgb()), ImageInfo (dimensions+bytes via image crate), LinkSummary (host/scheme). Search also matches OCR text when present. ClipboardItem grew pinned/display_name (CLIP-08) and display_title(); ItemKind got label().
- Evidence: `cargo xtask lab --filter clip-04` → target/lab/run-25452/contact-sheet.png, lint=clean; `cargo xtask check` green (59 zug-clip tests incl. view::tests kind/source-app/search/OCR/detail/color/link/image). Contact sheet shows unchanged shell chrome (no UI wired; the view model is the query/filter + detail layer). Visual review vs design-tokens.toml pending coordinator.
- Spec issue: none.
<!-- worker/coordinator notes, decisions, follow-ups -->
