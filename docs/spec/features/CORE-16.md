---
id: CORE-16
title: "Single instance + deeplinks (zug://)"
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [deeplink, url scheme]
raycast_tier: Free
---

# CORE-16 — Single instance + deeplinks (zug://)

## Raycast behaviour (parity target)
raycast:// deeplinks for commands, extensions, window-management commands.

## Our spec
zug://command/<ext>/<cmd>?args=..., zug://ai?prompt=..., zug://snippet/<name>. Second launch forwards args to running instance over named pipe.

## Windows API / hook
CreateMutexW; HKCU\Software\Classes\zug protocol handler; named pipe

## Rust crates
interprocess

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-16.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
