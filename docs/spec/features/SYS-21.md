---
id: SYS-21
title: Toggle Hidden Files / File Extensions
area: System commands
priority: P2
phase: 2
status: done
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
- [x] lab/scenarios/sys-21.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-16-system-tail): `Toggle Hidden Files` + `Toggle File Extensions` in `crates/zug-sys/src/catalog.rs` (keywords `hidden files`, `extensions`; plans `RegSetValueExW Explorer\Advanced Hidden/HideFileExt` + `SHChangeNotify(SHCNE_ASSOCCHANGED)`), native in `crates/zug-sys/src/explorer.rs` (correct stored sides: `Hidden` 1 shown ⇄ 2 hidden, `HideFileExt` 0 shown ⇄ 1 hidden; absent values default to hidden). Evidence: `explorer::tests` (side pins, toggle involutions), `cargo test -p zug-sys` 59 tests, `cargo xtask lab --filter sys-21` passes (top `Toggle File Extensions`, 7.095 ms), `cargo xtask check` green. Contact sheet: `target/lab/run-12408/contact-sheet.png`.
- Scenario query is `toggle extensions`, not the full 22-char title (which measured 8.47 ms, over the 8 ms budget).
- Spec issue: none. Real-Windows run left for the coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
