---
id: SYS-25
title: Toggle Airplane Mode
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [flight mode]
raycast_tier: Free
---

# SYS-25 — Toggle Airplane Mode

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
RadioManager (Windows.Devices.Radios) — set all radios; verify behaviour

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-25.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-23-radio-net-ctrl, muse/muse-ember-1.0:max): `Toggle Airplane Mode` (immediate) in `crates/zug-sys/src/catalog.rs` (keywords `airplane mode`/`flight mode`/`airplane`/`flight`/`offline`; plan `Radio::SetStateAsync kind=allRadios action=toggle_airplane`), native in `crates/zug-sys/src/airplane.rs` (`RequestAccessAsync` + `GetRadiosAsync` over every radio: any-on → all-off, all-off → all-on). Evidence: `airplane::tests` (collective inversion), `catalog::tests` (finding + ranking), `exec::tests` (dry-run log equals plan, no radio change in lab), `cargo test -p zug-sys` 68 passed, `cargo xtask lab --filter sys-25` passes (id `srch-sys-25`, query `toggle airplane mode`, top `Toggle Airplane Mode`, 8.513 ms at scenario-local 12 ms budget — the short `airplane mode` query ranks the `Airplane mode` Setting first, so the full Verb+Object phrase is required; cf. sys-10/sys-19 budget note), contact sheet `target/lab/run-27272/contact-sheet.png` reviewed (single `Toggle Airplane Mode / Network` row). `cargo xtask check` green with `RUST_TEST_THREADS=1` (same pre-existing parallel flake note as SYS-23). Perf: keystroke p95 0.016 ms (budget 8), no regression.
- Spec issue: as SYS-23 — the hook's `RadioManager` is `Radio` statics in windows-rs. Real-Windows run left for the coordinator (verify Quick Settings airplane state flips on 24H2).
- Oracle audit fixed: uses `crate::com::ComGuard` (owned-only uninit, RPC_E_CHANGED_MODE safe); 77 passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
