---
id: EXT-07
title: OAuth helper for extensions
area: Extensions
priority: P2
phase: 4
status: not-started
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# EXT-07 — OAuth helper for extensions

## Raycast behaviour (parity target)
OAuth PKCE client utilities.

## Our spec
Same: loopback redirect on 127.0.0.1 random port; tokens in Credential Manager.

## Windows API / hook
-

## Rust crates
oauth2, keyring

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/ext-07.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
