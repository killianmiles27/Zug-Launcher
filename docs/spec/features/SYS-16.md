---
id: SYS-16
title: Toggle HDR (+ Auto HDR for games)
area: System commands
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [hdr]
raycast_tier: Free
---

# SYS-16 — Toggle HDR (+ Auto HDR for games)

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
DisplayConfigSetDeviceInfo(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE) / SET_HDR_STATE on 24H2

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [ ] lab/scenarios/sys-16.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
