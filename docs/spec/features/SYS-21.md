---
id: SYS-21
title: Toggle Hidden Files / File Extensions
area: System commands
priority: P2
phase: 2
status: not-started
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [hidden files, extensions]
raycast_tier: Free
---

# SYS-21 — Toggle Hidden Files / File Extensions

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Registry Explorer\Advanced Hidden / HideFileExt + SHChangeNotify / refresh Explorer windows

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [ ] lab/scenarios/sys-21.toml passes
- [ ] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [ ] one real run on Windows behaves as 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
