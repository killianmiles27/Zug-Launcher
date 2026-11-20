---
id: SYS-17
title: Toggle Night Light
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse+sol-review
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [night light, blue light]
raycast_tier: Free
---

# SYS-17 — Toggle Night Light

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
Undocumented CloudStore registry blob — fragile (Raycast broke this once); test per build

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-17.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-16-system-tail, muse+sol-review quality): `Toggle Night Light` in `crates/zug-sys/src/catalog.rs` (keywords `blue light`, `night light`, `warm screen`; plan `RegSetValueExW ... BlueLightReductionState`). Native in `crates/zug-sys/src/nightlight.rs`: Bond CompactBinary v1 parser for the undocumented CloudStore blob (field 0 present = on-now, field 10 manual cause, field 20 FILETIME, envelope timestamp advanced; unknown fields preserved, malformed blobs rejected — no fixed-offset patching, which is what broke Raycast before). Evidence: `nightlight::tests` (documented on/off blobs, toggle round-trip, timestamp monotonic, usable + unknown-field preservation, malformed-blob errors, synthesized blob), `cargo test -p zug-sys` 59 tests, `cargo xtask lab --filter sys-17` passes (top `Toggle Night Light`, 7.650 ms), `cargo xtask check` green. Contact sheet: `target/lab/run-3236/contact-sheet.png`.
- Blob layout/reverse-engineering notes and byte walkthrough are in `crates/zug-sys/src/nightlight.rs` module docs (source: win-nightlight-lib format docs, Windows 11 builds 26100/26300).
- Spec issue: none. Real-Windows run left for the coordinator (test per build, as the spec says this registry blob is fragile).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
