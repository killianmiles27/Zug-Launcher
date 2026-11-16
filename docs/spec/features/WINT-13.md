---
id: WINT-13
title: Notes (floating markdown notes)
area: Windows integration
priority: P1
phase: 5
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [notes, scratchpad]
raycast_tier: Free
---

# WINT-13 — Notes (floating markdown notes)

## Raycast behaviour (parity target)
Raycast Notes: floating notes window, markdown, todos, images, send to AI.

## Our spec
Notes are plain .md files in a folder you own (sync with OneDrive/git). Floating always-on-top window toggle; Ctrl+J send to AI.

## Windows API / hook
-

## Rust crates
comrak or pulldown-cmark

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-13.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14): `crates/zug-win/src/notes.rs` with `analyze_markdown` (`pulldown-cmark` heading outline + task list, code blocks excluded), in-memory `NoteStore` CRUD (the host maps entries to real `.md` files in the user-owned OneDrive/git folder; `validate_name` blocks traversal), `always_on_top_request` floating-window builder and `build_ai_payload` Ctrl+J send-to-AI payload. Spec note: `pulldown-cmark` is used (spec allows `comrak or pulldown-cmark`). 3 unit tests (`outline_and_todos_come_from_pulldown_cmark`, `store_crud_round_trips`, `window_and_ai_payloads_carry_title_body_and_todos`). Lab: `lab/scenarios/wint-13.toml` (`srch-wint-13`) `create note` -> `Create Note`, lint clean, keystroke 7.5/8 ms; contact sheet `target/lab/run-24884/contact-sheet.png` reviewed. No new deps. Perf: no regression.
