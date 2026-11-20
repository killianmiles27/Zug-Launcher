---
id: FILE-09
title: Drag files out of launcher
area: File search
priority: P2
phase: 5
status: done
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-09 — Drag files out of launcher

## Raycast behaviour (parity target)
-

## Our spec
Drag a result into Explorer/Discord/browser.

## Windows API / hook
DoDragDrop with IDataObject (CF_HDROP)

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/file-09.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: drag-out in `crates/zug-index/src/drag.rs` (`serialize_cf_hdrop` DROPFILES double-null UTF-16 + `decode_cf_hdrop` round-trip, `drag_effects` IDataObject/IDropSource/DoDragDrop intents, `com_shape` DROPEFFECT_COPY|MOVE, `begin_drag` dry-run-gated — lab never starts OLE). Proven by `drag::tests` (`cf_hdrop_serial_round_trip_double_null`, `single_file_payload_and_com_shape`, `truncated_cf_hdrop_is_rejected`, `drag_is_dry_run_gated_and_records_every_effect`). Lab half: `srch-file-09` (`terminal here` -> `Open Terminal Here`, lint clean). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: `xtask perf` p95 0.017 ms — no regression. No new deps (`windows` only).
- Oracle fix: `fWide=1` is now set on encode and the decoder validates `pFiles >= 20`, bounds and 2-byte alignment, requires double-NUL termination, and handles both wide and ANSI lists; real drag is `CIDLData_CreateFromIDArray` + `SHDoDragDrop` (Shell-supplied drop source, Vista+) behind the same dry-run gate with `OleInitialize`/`OleUninitialize` and `ILFree` cleanup.
- Oracle recheck: `OleInitialize` failure returns `Err` without calling `OleUninitialize` (`OleGuard` is constructed only after success); allocated PIDLs are owned by an RAII `PidGuard` so a `CIDLData_CreateFromIDArray` error can no longer leak them.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
