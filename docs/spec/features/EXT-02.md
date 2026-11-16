---
id: EXT-02
title: Raycast extension compatibility layer
area: Extensions
priority: P2
phase: 4
status: not-started
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [raycast extensions]
raycast_tier: Free
---

# EXT-02 — Raycast extension compatibility layer

## Raycast behaviour (parity target)
Raycast store extensions (MIT-licensed repo) with platforms ['Windows'].

## Our spec
Tier 2: lazily spawned Node runtime implementing the @raycast/api surface (List/Grid/Detail/Form/ActionPanel/Toast/LocalStorage/Cache/Preferences/Clipboard/AI). Process only exists while a compat command runs; killed after 60 s idle.

## Windows API / hook
-

## Rust crates
Node (external, spawned on demand), JSON-RPC over stdio

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/ext-02.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
