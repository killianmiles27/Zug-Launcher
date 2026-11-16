---
id: CLIP-05
title: Paste to active app
area: Clipboard history
priority: P0
phase: 2
status: not-started
depends_on: [CLIP-01]
crate: zug-clip
lane: muse+sol-review
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CLIP-05 — Paste to active app

## Raycast behaviour (parity target)
Enter pastes (or copies, configurable).

## Our spec
Restore previous focus, put item on clipboard, inject Ctrl+V, optionally restore old clipboard after 500 ms.

## Windows API / hook
SetClipboardData; SendInput (Ctrl+V); for terminals use Ctrl+Shift+V / Shift+Insert per-app table

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-05.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
