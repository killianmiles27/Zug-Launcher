---
id: SYS-03
title: Hibernate
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: []
raycast_tier: Free
---

# SYS-03 — Hibernate

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
SetSuspendState(TRUE, ...)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-03.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented as SystemCommand::Hibernate (id `hibernate`, keywords hibernate/hibernation) + exec::hibernate() → SetSuspendState(true, false, false) behind skip_if_dry_run. Unit evidence: catalog/exec dry-run tests (log == SetSuspendState Hibernate=true). Scenario: lab/scenarios/sys-03.toml (srch-sys-03, query `hibernate` → top `Hibernate`, lint clean). Contact sheet: target/lab/run-13912/contact-sheet.png (hibernate-query tile). Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
