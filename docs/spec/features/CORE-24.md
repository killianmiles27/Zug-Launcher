---
id: CORE-24
title: Diagnostics panel
area: Core shell
priority: P2
phase: 5
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [debug, logs]
raycast_tier: Free
---

# CORE-24 — Diagnostics panel

## Raycast behaviour (parity target)
Settings > About diagnostics (e.g. Sticky Keys warning).

## Our spec
Shows: hotkey owner conflicts, hook health, index stats, memory per process, log tail, 'copy debug report'.

## Windows API / hook
-

## Rust crates
tracing, tracing-appender

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-24.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
