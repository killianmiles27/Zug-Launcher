---
id: APP-09
title: "Smart app names & synonyms"
area: Applications
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-09 — Smart app names & synonyms

## Raycast behaviour (parity target)
Mac only: alternate names/Spotlight keywords. Windows: titles only.

## Our spec
Index exe name, AUMID, publisher, file description, acronym, and a synonym table: 'word'→Microsoft Word, 'terminal'/'cmd'/'wt'→Windows Terminal, 'explorer'/'files', 'calc', 'settings', 'paint', 'vs'/'vsc'/'code'→VS Code.

## Windows API / hook
GetFileVersionInfoW (FileDescription, CompanyName)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-09.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11 worker: implemented in `crates/zug-apps/src/synonyms.rs` — `exe_stem()`, `acronym()` (word initials + camelCase split, ≥2 initials so 1-letter queries don't collide with SRCH-02 frecency ranking), `aumid_tokens()` (drops publisher-hash suffixes), `synonyms_for()` table (word/winword→Word, terminal/cmd/wt→Windows Terminal, explorer/files→File Explorer, calc→Calculator, paint→Paint, vs/vsc/code→VS Code, settings, cmd/console), `search_terms()`, `enriched_search_item()` merging `VersionInfo`, and `file_version_info()` (`GetFileVersionInfoSizeW`/`GetFileVersionInfoW`/`VerQueryValueW`, dry-run gated, `None` in lab/tests). `App::search_item()` now populates `aliases` from `search_terms()` (additive: existing field shapes unchanged, zug-app construction untouched). Unit tests: `exe_stem_reads_last_path_component`, `acronym_covers_words_and_camel_case`, `aumid_tokens_drop_separators_and_publisher_hash`, `synonym_table_answers_to_raycast_names`, `version_info_merges_into_search_item`, `version_info_is_recorded_not_read_in_dry_run`, `index::tests::search_item_carries_smart_names`. Lab: `lab/scenarios/app-09.toml` passes (top=Microsoft Word for query "word", keystroke 5.2 ms); contact sheet `target/lab/run-28440/contact-sheet.png` (APP-09/WORD-QUERY tile); `cargo xtask check` passed.
