---
id: APP-03
title: Live app list updates
area: Applications
priority: P0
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

# APP-03 — Live app list updates

## Raycast behaviour (parity target)
New installs appear.

## Our spec
Watch Start Menu dirs; PackageCatalog events for MSIX installs; re-index debounced.

## Windows API / hook
ReadDirectoryChangesW; Windows.ApplicationModel.PackageCatalog

## Rust crates
notify, windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/app-03.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
