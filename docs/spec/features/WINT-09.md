---
id: WINT-09
title: "Emoji & Symbols picker"
area: Windows integration
priority: P0
phase: 2
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [emoji, symbol, unicode]
raycast_tier: Free
---

# WINT-09 — Emoji & Symbols picker

## Raycast behaviour (parity target)
Search emoji & symbols; skin tones; recent.

## Our spec
CLDR keywords in many languages; skin-tone memory; symbols (arrows, math, currency, box-drawing, kaomoji). Colored glyphs via DirectWrite color fonts.

## Windows API / hook
DirectWrite (Segoe UI Emoji)

## Rust crates
emojis

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-09.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented `crates/zug-win/src/emoji.rs`: searchable `SearchItem` export
from the `emojis` 0.6.4 crate (every default-skin CLDR emoji, name +
shortcode as match terms) plus a 134-row curated table (`SYMBOLS`) of
arrows, mathematical, currency, box-drawing, Greek and kaomoji symbols.
`EmojiPicker` owns skin-tone preference memory (`SkinTone`, applied to
toned emoji via `emojis::get().with_skin_tone()` at record time) and
the most-recent-first pick list (deduped, capped at 24) with JSON
string round-trip; `search_with_recents` floats recent picks first.
Colored glyphs render through DirectWrite color fonts on Windows
(Segoe UI Emoji); this crate supplies the text. The picker's `search`
is a tiered substring matcher over name/keywords (exact alias > exact
title > title prefix > title contains > keyword prefix > keyword
contains) instead of routing through `zug-search::rank`.

Evidence (branch `feat/win-core`): 7 unit tests in
`crates/zug-win/src/emoji.rs` (`picker_catalog_covers_emoji_and_symbols`,
`search_finds_emoji_by_name_and_shortcode`,
`search_finds_arrows_currency_and_kaomoji`,
`skin_tone_memory_applies_and_parses`, `recent_picks_dedupe_and_cap`,
`search_with_recents_floats_picks_first`,
`picker_state_round_trips_through_json`) + lab scenario
`lab/scenarios/wint-09.toml` (id `srch-wint-09`) passing on a live
instance (`target/lab/run-14668`, top `Open Emoji Panel`, 5.7 ms).
Contact sheet `target/lab/run-14668/contact-sheet.png` reviewed by
the worker against the design tokens; coordinator review pending.
`cargo xtask check` green (fm﻿t, clippy, test, spec, perf smoke,
lab-selftest, ui-lint clean).
Spec issues / follow-ups: (1) `zug-search::rank` panics on multibyte
CLDR names (curly quotes, accented flag names: word-offset slicing in
`matching.rs` is not char-boundary safe), so the picker cannot safely
route emoji rows through the shared ranker — flagged for the
`zug-search` owner; the `SearchItem` export is still provided for the
shell to rank, and the export should be sanitized once the ranker is
fixed. (2) The spec asks for CLDR keywords "in many languages": the
`emojis` crate ships English names/shortcodes, and no extra language
pack is bundled — a follow-up would add a small multilingual alias
table. (3) `ItemKind` has no dedicated emoji kind; rows export as
`ItemKind::Command` with subtitle `Emoji`/`Symbol`.
