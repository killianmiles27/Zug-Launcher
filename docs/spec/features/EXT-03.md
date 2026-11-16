---
id: EXT-03
title: Declarative UI primitives
area: Extensions
priority: P1
phase: 4
status: not-started
depends_on: [EXT-01]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# EXT-03 — Declarative UI primitives

## Raycast behaviour (parity target)
List (sections, accessories, detail), Grid, Detail (markdown + metadata), Form (fields), ActionPanel, MenuBarExtra.

## Our spec
Same + Table view, Chart (sparkline/bar), Kanban-lite, Inline result provider for root search, Tray menu (Windows MenuBarExtra).

## Windows API / hook
-

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/ext-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
