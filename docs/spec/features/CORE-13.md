---
id: CORE-13
title: System tray icon + menu
area: Core shell
priority: P1
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [tray]
raycast_tier: Free
---

# CORE-13 — System tray icon + menu

## Raycast behaviour (parity target)
'Show in System Tray' toggle.

## Our spec
Tray icon (Zug peak glyph) with: Open, AI Chat, Notes, Settings, Pause hotkeys, Quit.

## Windows API / hook
Shell_NotifyIconW

## Rust crates
tray-icon or windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-13.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
