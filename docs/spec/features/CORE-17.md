---
id: CORE-17
title: "IME & international input"
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-17 — IME & international input

## Raycast behaviour (parity target)
Standard text input.

## Our spec
Full TSF/IME composition in search bar (CJK), dead keys, AltGr. Never treat AltGr (Ctrl+Alt) as our shortcut.

## Windows API / hook
TSF / IMM32 (GPUI handles)

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-17.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
