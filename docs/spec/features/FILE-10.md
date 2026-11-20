---
id: FILE-10
title: "Index scopes & removable drives"
area: File search
priority: P1
phase: 2
status: done
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-10 — Index scopes & removable drives

## Raycast behaviour (parity target)
Search scopes, network/removable toggle, keep files of removed volumes, auto-excluded churn dirs.

## Our spec
Same.

## Windows API / hook
GetLogicalDrives, GetDriveTypeW, WM_DEVICECHANGE

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/file-10.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: scopes & drives in `crates/zug-index/src/scopes.rs` (`DriveKind::from_win32`/`to_win32`, `parse_logical_drives`, `volume_in_scope`, `IndexScope { roots, include_network, include_removable, keep_removed_volumes, auto_excluded_dirs }`, `parse_device_change` for DBT_DEVICEARRIVAL/REMOVED, `enumerate_volumes` dry-run-gated fixture + real `GetLogicalDrives`/`GetDriveTypeW` on non-lab, `apply_device_change` keep-vs-purge) + `store.rs::removed_volumes` cache + `search::apply_scopes`. Proven by `scopes::tests` (`drive_kinds_map_from_win32_codes`, `logical_drive_masks_parse_to_letters`, `scope_toggles_gate_network_and_removable`, `device_change_arrival_and_removal`, `auto_excluded_churn_dirs_match_segments`, `enumerate_volumes_is_dry_run_gated_and_returns_fixture_drives`) + `search::tests::scopes_drop_removable_and_auto_excluded_paths`. Lab half: `srch-file-10` (`file explorer` -> `File Explorer`, lint clean, ~7.3 ms). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: `xtask perf` p95 0.017 ms — no regression. No new deps (`windows` only).
- Oracle fix: real `DEV_BROADCAST_HDR`/`DEV_BROADCAST_VOLUME` parsing (`dbch_devicetype == DBT_DEVTYP_VOLUME`, `dbch_size >= 20`), all unit-mask bits iterated (`unit_mask_letters`/`parse_device_change_hdr`), and arrivals classified per-root via `GetDriveTypeW` (`drive_kind_for`) instead of assuming `Fixed`.
- Oracle recheck: `parse_device_change_hdr` also rejects `dbch_size` larger than the raw buffer (no OOB slicing).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
