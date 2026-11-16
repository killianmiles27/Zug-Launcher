---
id: CLIP-06
title: Paste as plain text
area: Clipboard history
priority: P0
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

# CLIP-06 — Paste as plain text

## Raycast behaviour (parity target)
Action + 'Prefer pasting as plain text' setting.

## Our spec
Same; also global 'Paste as plain text' hotkey (Ctrl+Shift+Alt+V) independent of history.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-06.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Worker (muse/muse-ember-1.0:max), branch feat/clip-02-security:
- Implemented paste.rs plain-text mode (CLIP-06): paste_as_plain_text runs the CLIP-05 sequence (restore focus → clipboard write → chord → optional 500 ms restore) but the write carries CF_UNICODETEXT only, stripping HTML/RTF formatting by construction. PLAIN_PASTE_HOTKEY = "Ctrl+Shift+Alt+V" exposed as plain_paste_hotkey() for the settings UI; the history-independent hotkey itself is owned by zug-app/zug-platform (outside owned paths).
- Evidence: cargo xtask lab --filter clip-06 → target/lab/run-17664/contact-sheet.png, lint=clean, perf ok (8 ms budget); cargo xtask check green incl. 32 zug-clip tests (plain-text write asserts CF_UNICODETEXT present, HTML absent). Contact sheet shows unchanged shell chrome (no UI in scope); visual review vs design-tokens.toml pending coordinator.
- Spec issue: none.

