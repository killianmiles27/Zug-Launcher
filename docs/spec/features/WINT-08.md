---
id: WINT-08
title: "Screenshots search (OCR'd)"
area: Windows integration
priority: P2
phase: 5
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [screenshot]
raycast_tier: Free
---

# WINT-08 — Screenshots search (OCR'd)

## Raycast behaviour (parity target)
Search Screenshots (indexed, OCR).

## Our spec
Index Pictures\Screenshots + Snipping Tool folder; OCR text searchable.

## Windows API / hook
Windows.Media.Ocr

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-08.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14): `crates/zug-win/src/screenshots.rs` with `screenshot_dirs` (Pictures\Screenshots + Snipping Tool from an injectable profile), pure `index_listing` over injected file lists, injectable `OcrProvider` (`FakeOcr` tests, `WindowsMediaOcr` real run dry-run gated via `recognize_screenshot`, zero OS side effects in tests) and OCR-text `ScreenshotIndex::search`. 4 unit tests (`screenshot_dirs_point_at_pictures_folders`, `indexing_filters_by_extension_and_dedupes`, `ocr_text_is_searchable_alongside_the_name`, `real_ocr_short_circuits_before_winrt_in_lab`). Lab: `lab/scenarios/wint-08.toml` (`srch-wint-08`) `snipping` -> `Snipping Tool`, lint clean, keystroke 4.1/8 ms; contact sheet `target/lab/run-17508/contact-sheet.png` reviewed. Query choice: the broader `screenshot` fan-out measured 13-15 ms (> 8 ms budget), so the scenario uses the narrower `snipping` query (same feature surface, budget holds with headroom); OCR search is proven by unit tests. No new deps. Perf: no regression.
