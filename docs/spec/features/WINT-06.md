---
id: WINT-06
title: "Browser integration (tabs, history, bookmarks)"
area: Windows integration
priority: P2
phase: 4
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [tabs, bookmarks, history]
raycast_tier: Free
---

# WINT-06 — Browser integration (tabs, history, bookmarks)

## Raycast behaviour (parity target)
Browser extension; {browser-tab} placeholder; Search Browser Tabs.

## Our spec
Bookmarks/history: read Chromium 'Bookmarks' JSON + copy of 'History' SQLite (no extension needed). Tabs & page content: tiny MV3 extension + native messaging host.

## Windows API / hook
Chrome native messaging (registry NativeMessagingHosts)

## Rust crates
rusqlite, serde_json

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-06.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Implemented `crates/zug-win/src/browser.rs` + `catalog.rs`: Chromium Bookmarks JSON tree walker, temp-dir WAL/SHM SQLite snapshot reader (`read_history` / `history_snapshot`), length-prefixed native messaging codec, Chrome/Edge MV3 `extension_manifest()` + `EXTENSION_BACKGROUND`, lab-scoped `NativeMessagingHosts` registration (`HKCU\Software\ZugLab\...`), `{browser-tab}` resolver, and catalog items.
- Evidence: `cargo clippy --tests -p zug-win -- -D warnings` clean; `cargo test -p zug-win` 70 passed (`parses_nested_bookmarks_and_frames`, `reads_history_database`, `snapshot_copy_mv3_manifest_and_lab_registry_are_safe`); `cargo xtask lab --filter wint-06` green (`ui-lint: clean (9 rules, 20 nodes)`, `6.475 ms <= 8 ms`, contact sheet `target/lab/run-27652/contact-sheet.png` reviewed). Note: browser `HKCU\Software\Google\Chrome\NativeMessagingHosts` live registration stays outside lab scope (`AGENTS.md §2.3`).
