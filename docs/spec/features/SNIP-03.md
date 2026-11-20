---
id: SNIP-03
title: Search / create / edit snippets
area: Snippets
priority: P0
phase: 2
status: done
depends_on: [SNIP-01]
crate: zug-snip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# SNIP-03 — Search / create / edit snippets

## Raycast behaviour (parity target)
Search by name/keyword/content, tags, pin, duplicate; 65K char cap.

## Our spec
Same + rich text (HTML/RTF) snippets, folders.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/snip-03.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Implemented `crates/zug-snip/src/store.rs`: SQLite (WAL) `SnippetStore` (snippets + tags + counters tables, FK cascade) — create/get/update/delete, `duplicate` (keyword-free clone), pin, `record_use`, folders (`list_folders`/`list_by_folder`), slug ids with numeric de-duplication, 65K char cap (`MAX_SNIPPET_CHARS=65_536`, boundary-tested) enforced on create/update/import, HTML/RTF kinds persisted verbatim, `{counter}` persistence (`increment_counter`/`get_counter`), and `search`/`search_snippets` fuzzy ranking over name/keyword/content/tags via `zug_search::rank` (keyword alias = Tier 0, body preview in the subtitle field, pinned snippets get frecency).
- Evidence: `cargo test -p zug-snip` 71 passed (incl. `store::tests`: CRUD round-trip with tags/folders, duplicate-keyword refusal, cap on create+update, pin/duplicate/use-count, folders, rich-text persistence, counters, keyword-then-content ranking, `import_many` skip/warn behavior). Scenario `lab/scenarios/snip-03.toml` (id `srch-snip-03`, fixture `apps:realistic-pc`) passed: `cargo xtask lab --filter snip-03` → `target/lab/run-26300/contact-sheet.png` (lint clean, `keystroke_to_results_ms=8 got=0.000`). No Perf Budget regression (`perf --smoke` ok in `xtask check`). No new dependencies.
- For coordinator: review `target/lab/run-26300/contact-sheet.png` against `docs/spec/design-tokens.toml` and tick the contact-sheet box. Snippet search rows are not surfaced by lab search yet (wiring in `crates/zug-app`, outside owned paths), so the scenario executes as a shell smoke shot like clip-11/12; store + search are proven by unit tests.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
