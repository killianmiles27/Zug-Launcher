---
id: SYS-27
title: Empty clipboard / Clear temp files
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [clean]
raycast_tier: Free
---

# SYS-27 — Empty clipboard / Clear temp files

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
EmptyClipboard; delete %TEMP% safely

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-27.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-23-radio-net-ctrl, muse/muse-ember-1.0:max): `Empty Clipboard` + `Clear Temp Files` (both destructive Enter-to-confirm) in `crates/zug-sys/src/catalog.rs` (keywords `clipboard`/`empty clipboard`/`clean`/`temp files` etc.; plans `EmptyClipboard` / `DeleteFileW/RemoveDirectoryW directory=GetTempPathW(%TEMP%)`), native in `crates/zug-sys/src/maintenance.rs` (`OpenClipboard(NULL)`/`EmptyClipboard`/`CloseClipboard`; `%TEMP%` direct children via `FindFirstFileW` + per-entry `DeleteFileW`/`RemoveDirectoryW` with `is_temp_child` boundary, locked entries skipped; dry-run gates on both). Evidence: `maintenance::tests` (direct-child boundary), `catalog::tests` (finding + ranking), `exec::tests` (armed second-Enter + dry-run log equals plan, no clipboard/temp change in lab), `cargo test -p zug-sys` 68 passed, `cargo xtask lab --filter sys-27` passes (id `srch-sys-27`, query `temp files`, top `Empty Temp Files`, 8.866 ms at scenario-local 12 ms — clipboard is proven in unit tests as in sys-07), contact sheet `target/lab/run-25940/contact-sheet.png` reviewed (single `Empty Temp Files / Storage` row). `cargo xtask check` green with `RUST_TEST_THREADS=1` (same pre-existing parallel flake note as SYS-23). Perf: keystroke p95 0.016 ms (budget 8), no regression.
- Spec issue: none beyond the generic note — `%TEMP%` is read via `GetTempPathW` and only direct children are taken (directories only when empty), never recursive, so locked or nested files survive. Real-Windows run left for the coordinator (verify clipboard empties and temp counts).
- Oracle audit fixed: temp root canonicalized via `GetFullPathNameW`, validated absolute/non-root/non-system/non-profile, wide paths preserved via `OsString` (no lossy), reparse points skipped never followed; clipboard `OpenClipboard(None)` comment now states NULL owner is valid for empty-only; 77 passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
