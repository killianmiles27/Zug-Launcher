---
id: DATA-01
title: Config as files (TOML) + live reload
area: "Data & sync"
priority: P0
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [config, dotfiles]
raycast_tier: Free
---

# DATA-01 — Config as files (TOML) + live reload

## Raycast behaviour (parity target)
Settings live in the app's internal database.

## Our spec
%APPDATA%\Zug\config.toml, snippets.toml, quicklinks.toml, providers.toml; Settings UI writes them; external edits hot-reload.

## Windows API / hook
-

## Rust crates
toml_edit (preserve comments), notify

## Verify by
Unit + lab scenario

## Done when
- [ ] lab/scenarios/data-01.toml passes and behaviour matches 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
