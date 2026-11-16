---
id: SRCH-09
title: Fallback commands
area: Root search
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [web search, fallback]
raycast_tier: Free
---

# SRCH-09 — Fallback commands

## Raycast behaviour (parity target)
Shown when nothing matches; customizable list (search engines, Quicklinks/Snippets with arguments, Quick AI).

## Our spec
Same; also shown at bottom of non-empty results. Default: Ask AI, Google, Search Files, Everything-style path search.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [ ] tests/ranking.toml stays green
- [ ] lab/scenarios/srch-09.toml passes
- [ ] ui-lint clean
- [ ] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
