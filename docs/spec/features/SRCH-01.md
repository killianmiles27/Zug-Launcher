---
id: SRCH-01
title: Unified fuzzy root search
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [CORE-03, LAB-07]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [search]
raycast_tier: Free
---

# SRCH-01 — Unified fuzzy root search

## Raycast behaviour (parity target)
Searches apps, commands, files, quicklinks, snippets, AI commands, scripts, settings, Windows Settings, URLs, colors, calculator.

## Our spec
Same sources + window titles, browser tabs, clipboard (opt-in). See 'Fuzzy Search' tab for full algorithm. Results sectioned; each row shows type tag on the right ('Command', 'Application', 'Windows Settings').

## Windows API / hook
-

## Rust crates
frizbee, nucleo-matcher (fallback)

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-01.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
