---
id: APP-10
title: Browser profiles as separate entries
area: Applications
priority: P2
phase: 2
status: not-started
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-10 — Browser profiles as separate entries

## Raycast behaviour (parity target)
Browser-profile app entries (v2.2 fix mentions them).

## Our spec
Chrome/Edge/Brave profiles from 'Local State' JSON → 'Chrome — Work'.

## Windows API / hook
Read %LOCALAPPDATA%\Google\Chrome\User Data\Local State

## Rust crates
serde_json

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-10.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
