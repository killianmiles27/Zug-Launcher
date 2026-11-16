---
id: APP-06
title: Open file location / properties
area: Applications
priority: P1
phase: 1
status: not-started
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-06 — Open file location / properties

## Raycast behaviour (parity target)
Show in File Explorer.

## Our spec
Reveal target exe (not the .lnk) + Properties dialog.

## Windows API / hook
SHOpenFolderAndSelectItems; SHObjectProperties

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
