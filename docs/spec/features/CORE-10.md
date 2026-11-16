---
id: CORE-10
title: Follow system appearance (dark/light)
area: Core shell
priority: P1
phase: 1
status: not-started
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-10 — Follow system appearance (dark/light)

## Raycast behaviour (parity target)
Follow System Appearance toggle + Dark/Light theme pickers.

## Our spec
Same; listen for theme change without flicker (Raycast had flashes/gray backgrounds on theme switch in v2.10 notes).

## Windows API / hook
Registry HKCU\...\Themes\Personalize AppsUseLightTheme; WM_SETTINGCHANGE 'ImmersiveColorSet'

## Rust crates
windows, winreg

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/core-10.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
