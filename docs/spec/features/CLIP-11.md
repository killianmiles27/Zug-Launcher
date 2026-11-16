---
id: CLIP-11
title: Save clip as snippet / send to AI
area: Clipboard history
priority: P1
phase: 3
status: in-review
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CLIP-11 — Save clip as snippet / send to AI

## Raycast behaviour (parity target)
Save as Snippet; send to AI Chat; Ask Clipboard AI extension.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-11.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max), branch feat/clip-04-view:
- Implemented crates/zug-clip/src/snippet_ai.rs: SnippetDraft (rename-aware title, OCR-inclusive body) persisted in clipboard_snippets (save_snippet/list_snippets, newest first), AskClipboardAiPayload + SendToAiChatPayload, render_context markdown (kind/source/captured + content + OCR section).
- Evidence: `cargo xtask lab --filter clip-11` → target/lab/run-27152/contact-sheet.png, lint=clean; `cargo xtask check` green (snippet_ai::tests draft/payload/context/persistence).
- Spec issue: none.
<!-- worker/coordinator notes, decisions, follow-ups -->
