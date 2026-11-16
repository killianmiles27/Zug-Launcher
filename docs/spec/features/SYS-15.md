---
id: SYS-15
title: Toggle System Appearance (dark/light) + Auto Dark Mode
area: System commands
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [dark mode, light mode, theme]
raycast_tier: Free
---

# SYS-15 — Toggle System Appearance (dark/light) + Auto Dark Mode

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Registry AppsUseLightTheme/SystemUsesLightTheme + broadcast WM_SETTINGCHANGE 'ImmersiveColorSet'; sunrise calc locally

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [ ] lab/scenarios/sys-15.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
