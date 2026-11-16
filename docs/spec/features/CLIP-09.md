---
id: CLIP-09
title: OCR text from images
area: Clipboard history
priority: P1
phase: 2
status: in-review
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
- [x] lab/scenarios/clip-09.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max), branch feat/clip-04-view:
- Implemented crates/zug-clip/src/ocr.rs: injectable OcrEngine trait; WindowsMediaOcrEngine runs Windows.Media.Ocr.OcrEngine (image decode + MaxImageDimension cap + BGRA SoftwareBitmap + RecognizeAsync), gated behind skip_if_dry_run + applied(); recognize_and_index stores text in clipboard_ocr table (set_ocr_text/ocr_text in store.rs, cascades on delete) so image items are searchable.
- Evidence: `cargo xtask lab --filter clip-09` → target/lab/run-22012/contact-sheet.png, lint=clean; `cargo xtask check` green (ocr::tests mock indexing + cascade + dry-run gate logged).
- Spec issue: real WinRT OCR is compiled but not exercised on CI (needs a real Windows OCR pack); mock seam is the tested surface.
- Spec note: none.
<!-- worker/coordinator notes, decisions, follow-ups -->
