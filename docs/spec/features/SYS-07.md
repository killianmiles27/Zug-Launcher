---
id: SYS-07
title: Toggle Energy Saver
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [battery saver, power mode]
raycast_tier: Free
---

# SYS-07 — Toggle Energy Saver

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Research: no public API; power overlay scheme / registry — verify on 24H2

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-07.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented as SystemCommand::ToggleEnergySaver (id `toggle-energy-saver`, keywords battery saver/power mode) + exec::toggle_energy_saver() → RegSetValueExW HKCU\Software\Microsoft\EnergySaver EnergySaverEnabled toggle behind skip_if_dry_run. Win11 24H2 behavior: no public Energy Saver setter exists; HKLM SYSTEM\CurrentControlSet\Control\Power\EnergySaverState is read-only inspection, the documented power-mode GUIDs (Best power efficiency/Balanced/Best performance) switch Power mode not Energy Saver, and HKLM\SOFTWARE\Policies\Microsoft\Power\EnergySaver\EnableEnergySaver is an admin policy not a live toggle — so the implementation uses the per-user registry seam and does not claim an overlay GUID does the same thing. Unit evidence: catalog/exec dry-run tests (log == RegSetValueExW … EnergySaverEnabled). Scenario: lab/scenarios/sys-07.toml (srch-sys-07) proves the shell side (hdr → Toggle HDR, lint clean) since the fixture catalog has no Energy Saver row; `battery saver`/`power mode` finding is proven over the zug-sys catalogue. Coordinator: verify on 24H2 that Quick Settings reflects the toggle; if not, add the PBT_POWERSETTINGCHANGE notification. Contact sheet: target/lab/run-13912/contact-sheet.png (hdr-query tile). Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
