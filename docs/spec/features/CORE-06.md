---
id: CORE-06
title: Restore focus to previous app on close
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

# CORE-06 — Restore focus to previous app on close

## Raycast behaviour (parity target)
Paste actions target the previously focused app.

## Our spec
Record foreground HWND before show; on hide restore it; paste actions SetForegroundWindow(prev) then inject Ctrl+V.

## Windows API / hook
GetForegroundWindow, SetForegroundWindow, AttachThreadInput (fallback)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
