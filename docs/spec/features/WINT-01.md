---
id: WINT-01
title: Windows Settings search (every setting + Control Panel)
area: Windows integration
priority: P0
phase: 1
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [settings, control panel, display, bluetooth settings]
raycast_tier: Free
---

# WINT-01 — Windows Settings search (every setting + Control Panel)

## Raycast behaviour (parity target)
Root search covers every setting from the Windows settings catalog and Control Panel tasks, grouped by Windows' categories.

## Our spec
Ship a curated catalog: ~250 ms-settings: URIs with keywords + Control Panel canonical names + task links. Results labeled 'Windows Settings' (as in screenshot).

## Windows API / hook
ms-settings: URIs; control.exe /name Microsoft.*; shell:::{CLSID}

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-01.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
