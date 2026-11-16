---
id: CORE-21
title: "Toasts & HUD"
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [CORE-03]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-21 — Toasts & HUD

## Raycast behaviour (parity target)
Toasts (with progress/pending) and HUDs, dismissable.

## Our spec
In-window toasts at bottom bar (like Raycast footer) + floating HUD pill near bottom-center when window is closed (e.g. 'Copied to clipboard').

## Windows API / hook
Layered topmost no-activate window (WS_EX_NOACTIVATE|WS_EX_TOPMOST|WS_EX_TRANSPARENT)

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-21.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
