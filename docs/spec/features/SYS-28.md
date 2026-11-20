---
id: SYS-28
title: Open Task Manager / Restart Explorer
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [task manager, explorer restart]
raycast_tier: Free
---

# SYS-28 — Open Task Manager / Restart Explorer

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
taskmgr.exe; kill & relaunch explorer.exe

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-28.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-23-radio-net-ctrl, muse/muse-ember-1.0:max): `Open Task Manager` (immediate) + `Restart Explorer` (destructive Enter-to-confirm) in `crates/zug-sys/src/catalog.rs` (keywords `task manager`/`taskmgr`/`explorer restart`/`restart explorer` etc.; plans `ShellExecuteW taskmgr.exe` / `TerminateProcess explorer.exe` + `ShellExecuteW explorer.exe`), native in `crates/zug-sys/src/sysmgr.rs` (`run_system_command` for taskmgr; ToolHelp snapshot for `explorer.exe` PIDs + `kill_process` + relaunch). Evidence: `sysmgr::tests` (case-insensitive explorer match), `catalog::tests` (finding + ranking), `exec::tests` (armed second-Enter for restart + dry-run log equals plan, no process/shell change in lab), `cargo test -p zug-sys` 68 passed, `cargo xtask lab --filter sys-28` passes (id `srch-sys-28`, query `open task manager`, top `Open Task Manager`, 10.850 ms at scenario-local 12 ms — the short `task manager` query ranks the `Task Manager` App first, so the full Verb+Object phrase is required; restart is proven in unit tests), contact sheet `target/lab/run-28344/contact-sheet.png` reviewed (single `Open Task Manager / Performance` row). `cargo xtask check` green with `RUST_TEST_THREADS=1` (same pre-existing parallel flake note as SYS-23). Perf: keystroke p95 0.016 ms (budget 8), no regression.
- Spec issue: none — the spec title is `Restart Explorer`; the fixture row is the shorthand `Restart Windows Explorer` (same pattern as SYS-01 `Lock Screen` vs `Lock`). Real-Windows run left for the coordinator (verify taskmgr launches and explorer restarts with taskbar).
- Oracle audit fixed: restart validates `QueryFullProcessImageNameW == %SystemRoot%\explorer.exe` (case-insensitive) + same session (`ProcessIdToSessionId`), waits via `WaitForSingleObject` with RAII handles, and always relaunches trusted `%SystemRoot%\explorer.exe` (even on 0 kills/failures); plan updated to match; 77 passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
