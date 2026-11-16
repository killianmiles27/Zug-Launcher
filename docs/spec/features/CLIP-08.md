---
id: CLIP-08
title: Pin / rename / edit / delete entries
area: Clipboard history
priority: P1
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

# CLIP-08 — Pin / rename / edit / delete entries

## Raycast behaviour (parity target)
Rename, pin, delete, edit before paste, bulk delete last 5/15/30 min or 1/24 h.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-08.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max), branch feat/clip-04-view:
- Implemented crates/zug-clip/src/edit.rs (BulkWindow 5m|15m|30m|1h|24h + cutoff, normalize_name) and store.rs writes: set_pinned, rename, delete_item, delete_within (bulk last-window, pinned items excluded), edit_text (edit-before-paste keeps id/timestamp/pinned/rename, recomputes hash, merges on clash). Schema: pinned/display_name columns + migrations for older DBs; list_recent now pinned-first.
- Evidence: `cargo xtask lab --filter clip-08` → target/lab/run-10344/contact-sheet.png, lint=clean; `cargo xtask check` green (store::tests pin/rename/delete/bulk + edit-keep/dedupe, edit::tests windows/names).
- Spec issue: none.
<!-- worker/coordinator notes, decisions, follow-ups -->
