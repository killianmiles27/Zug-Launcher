---
id: SYS-01
title: Lock Screen
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [lock]
raycast_tier: Free
---

# SYS-01 — Lock Screen

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
LockWorkStation

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-01.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented in crates/zug-sys/src/catalog.rs (SystemCommand::LockScreen, id `lock-screen`, keywords lock/lock screen/secure) + src/exec.rs `lock_screen()` → LockWorkStation behind skip_if_dry_run. Unit evidence: catalog::tests (completeness, keyword finding, search_items_rank_by_keyword_with_zug_search) + exec::tests (dry_run_dispatch_covers_every_sys_command, dry_run_wrappers_hit_the_same_plans assert dry-run log == [LockWorkStation]). Scenario: lab/scenarios/sys-01.toml (id srch-sys-01, query `lock` → top `Lock`, lint clean). Contact sheet reviewed: target/lab/run-13912/contact-sheet.png (lock-query tile). Decision: spec title `Lock Screen` kept in zug-sys; fixture row is shorthand `Lock` (live proof today); coordinator merge of zug-sys::search_items() into the root catalog should deduplicate by id and keep the spec title. Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
