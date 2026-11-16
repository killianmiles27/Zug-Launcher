---
id: CORE-22
title: Settings window
area: Core shell
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [preferences, settings, config]
raycast_tier: Free
---

# CORE-22 — Settings window

## Raycast behaviour (parity target)
Sidebar: Account, General, Launcher, Shortcuts, Keyboard, Cloud Sync, Advanced, Organizations, About, AI, Applications, Browser, per-extension pages; searchable settings (v0.59).

## Our spec
Same IA, minus account/org pages. Every setting is backed by a TOML file (config.toml) with live reload — Settings UI is just a view. Settings are searchable from root search too ('hotkey', 'gap').

## Windows API / hook
-

## Rust crates
toml, notify, serde

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-22.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
