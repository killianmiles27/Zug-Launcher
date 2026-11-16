---
id: CORE-18
title: Accessibility (screen readers)
area: Core shell
priority: P2
phase: 5
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [narrator, screen reader]
raycast_tier: Free
---

# CORE-18 — Accessibility (screen readers)

## Raycast behaviour (parity target)
WebView-based ARIA.

## Our spec
UIA tree via AccessKit: list items announce title, subtitle, type, shortcut.

## Windows API / hook
UI Automation provider

## Rust crates
accesskit

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-18.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
