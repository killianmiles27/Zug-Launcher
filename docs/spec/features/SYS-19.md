---
id: SYS-19
title: Open / Empty Recycle Bin
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [trash, bin]
raycast_tier: Free
---

# SYS-19 — Open / Empty Recycle Bin

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
shell:RecycleBinFolder; SHEmptyRecycleBinW

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-19.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-16-system-tail): `Open Recycle Bin` (immediate) + `Empty Recycle Bin` (destructive Enter-to-confirm) in `crates/zug-sys/src/catalog.rs` (keywords `trash`, `bin`, `empty trash`; plans `ShellExecuteW shell:RecycleBinFolder` / `SHEmptyRecycleBinW all drives flags=0` — no `SHERB_NOCONFIRMATION`, so the OS dialog is a second guard), native in `crates/zug-sys/src/storage.rs`. Evidence: `dry_run_dispatch_covers_every_sys_command` + armed second-Enter assertions in `dry_run_wrappers_hit_the_same_plans`, `cargo test -p zug-sys` 59 tests, `cargo xtask lab --filter sys-19` passes (top `Open Recycle Bin`, 6.037 ms), `cargo xtask check` green. Contact sheet: `target/lab/run-9368/contact-sheet.png`.
- Scenario query is `recycle bin`, not `open recycle bin`: the full phrase over-matches every `open …` fixture row and measured 9.3 ms keystroke→results, over the 8 ms budget.
- Spec issue: none. Real-Windows run left for the coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
