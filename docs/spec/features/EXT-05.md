---
id: EXT-05
title: Extension events/hooks
area: Extensions
priority: P3
phase: 4
status: not-started
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [automation]
raycast_tier: Free
---

# EXT-05 — Extension events/hooks

## Raycast behaviour (parity target)
Background refresh intervals.

## Our spec
Subscribe to: clipboard change, foreground app change, file changes in scope, schedule (cron), hotkey, deeplink.

## Windows API / hook
-

## Rust crates
cron

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/ext-05.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
