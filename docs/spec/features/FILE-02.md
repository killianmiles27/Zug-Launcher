---
id: FILE-02
title: Search Files command (wide view + details)
area: File search
priority: P0
phase: 2
status: done
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-02 — Search Files command (wide view + details)

## Raycast behaviour (parity target)
List + details panel with metadata; recently used when empty.

## Our spec
Same; details: size, dates, dimensions for images, page count PDFs, git status if in repo.

## Windows API / hook
-

## Rust crates
image, lopdf (light)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/file-02.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: Search Files view-model + metadata extractor in `crates/zug-index/src/metadata.rs` (`FileDetails`: size/dates via `format_bytes`/`format_relative_time`, image dimensions from headers — PNG via `image` + manual IHDR, JPEG/GIF/BMP/WebP/SVG from headers so the `png`-only workspace `image` feature never blocks dimensions; light PDF page count via `/Type /Page` scan; `parse_git_porcelain`/`parse_git_xy` for git status) + `search.rs` (wide rows via `FileRowViewModel::from_details`, recently-used for empty query) + `entry.rs` (`to_search_item` projection). Proven by `metadata::tests` (`png_dimensions_come_from_ihdr`, `jpeg_gif_bmp_headers_are_parsed`, `pdf_page_count_is_light_and_exact`, `git_porcelain_codes_map_to_statuses`, `search_files_details_carry_every_panel_field`, `recently_used_sorts_newest_first_and_caps`) + `search::tests` (`empty_query_returns_recent_files_first`, `invoice_query_ranks_the_invoice_pdf_first`). Lab half: `srch-file-02` (`search files` -> `Search Files`, lint clean, keystroke ~7.5 ms). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: `cargo xtask perf --smoke` keystroke p95 0.017 ms (budget 8) — no regression. Spec drift: `lopdf` was not added (no Cargo edit allowed); the light `/Type /Page` scan covers the details panel; `resvg`/`syntect` ditto for FILE-07.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
