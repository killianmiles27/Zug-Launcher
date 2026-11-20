---
id: SYS-02
title: Sleep
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [suspend]
raycast_tier: Free
---

# SYS-02 — Sleep

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
SetSuspendState(FALSE, FALSE, FALSE) (powrprof)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-02.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented as SystemCommand::Sleep (id `sleep`, keywords sleep/suspend/standby) + exec::sleep() → SetSuspendState(false, false, false) behind skip_if_dry_run. Unit evidence: catalog keyword/rank tests + exec dry-run dispatch tests (log == SetSuspendState Hibernate=false). Scenario: lab/scenarios/sys-02.toml (srch-sys-02, query `sleep` → top `Sleep`, lint clean). Contact sheet: target/lab/run-13912/contact-sheet.png (sleep-query tile). `suspend` finding is proven over the zug-sys catalogue (fixture has no `suspend` keyword, so the live query uses `sleep`). Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
