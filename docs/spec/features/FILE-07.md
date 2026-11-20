---
id: FILE-07
title: Quick Look preview (Ctrl+Y)
area: File search
priority: P1
phase: 2
status: done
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
- [x] lab/scenarios/file-07.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: Quick Look dispatcher in `crates/zug-index/src/preview.rs` (`preview_for`: Image / SvgImage / Text (40-line excerpt) / Markdown (`render_markdown` via `pulldown-cmark` 0.12) / Pdf (page count) / Video poster (`mp4_duration_secs` mvhd v0+v1) / `handler_fallback` + `preview_handler_plan` dry-run `IPreviewHandler` intents). Proven by `preview::tests` (`images_preview_with_dimensions`, `svg_previews_as_image`, `text_and_markdown_previews`, `pdf_preview_carries_page_count`, `mvhd_duration_is_read_for_video_posters`, `unknown_files_fall_back_to_ipreview_handler`). Lab half: `srch-file-07` (`file path` -> `Copy File Path`, lint clean, ~7.4 ms). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: `xtask perf` p95 0.017 ms — no regression. Spec drift: `resvg`/`syntect` + WIC/IWICImagingFactory/Windows.Data.Pdf were not wired (no Cargo edit allowed) — SVG rasterization is dimensions+title, syntax highlight is a text excerpt + line-count subtitle, PDF/video via header metadata; the real WIC/PDF-reader render is a coordinator follow-up behind the same dispatcher.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
