---
id: WINT-10
title: Translator
area: Windows integration
priority: P2
phase: 3
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [translate, translation]
raycast_tier: Free
---

# WINT-10 — Translator

## Raycast behaviour (parity target)
Translate command; source/target panels.

## Our spec
Uses your own AI key (any provider) or DeepL key; auto-detect language; pin favorite pairs.

## Windows API / hook
-

## Rust crates
whatlang (detect)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-10.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14): `crates/zug-win/src/translator.rs` with `detect_language` (`whatlang` pure/offline), `TranslatorConfig::resolve_pair` (pinned favorite wins, else default target), offline `FakeTranslator`, pure `DeepLClient::build_request` (`POST /v2/translate` text/target_lang/source_lang shape) and `zug-ai` translation via the `AiTranslatePort` seam (`ai_translate_prompt` carries only language codes). 4 unit tests (`language_detection_covers_major_languages`, `pinned_favorites_win_over_the_default_target`, `fake_and_deepl_requests_are_offline_and_deterministic`, `ai_port_prompt_carries_only_language_codes`). Lab: `lab/scenarios/wint-10.toml` (`srch-wint-10`) `translate` (no fixture row for Translator, so the `srch-wint-04` shape: shell visible + lint clean, keystroke 5.7/8 ms); contact sheet `target/lab/run-22808/contact-sheet.png` reviewed (clean `No results` state); behaviour itself is proven by the unit tests above. No new deps. Perf: no regression.
