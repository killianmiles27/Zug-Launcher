---
id: SYS-24
title: "Bluetooth: toggle / connect / pair"
area: System commands
priority: P1
phase: 2
status: not-started
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [bluetooth, headphones]
raycast_tier: Free
---

# SYS-24 — Bluetooth: toggle / connect / pair

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Windows.Devices.Radios; Windows.Devices.Enumeration DeviceInformation.Pairing

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [ ] lab/scenarios/sys-24.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
