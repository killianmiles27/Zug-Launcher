---
id: FILE-01
title: Instant filename index (NTFS MFT + USN journal)
area: File search
priority: P0
phase: 2
status: done
depends_on: [SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse+sol-review
needs_admin: true
verify: [unit, real-windows-admin]
keywords: [find file, locate]
raycast_tier: Free
---

# FILE-01 — Instant filename index (NTFS MFT + USN journal)

## Raycast behaviour (parity target)
Own indexer of home folder; v2.8: 6× faster, typo-tolerant. Index local only.

## Our spec
Everything-style: enumerate MFT for all NTFS volumes (≈1M files in ~1–3 s), keep live via USN journal. Requires admin → tiny elevated 'zug-indexer' service; UI talks over named pipe. Non-NTFS/no-admin fallback: parallel walk + ReadDirectoryChangesW for chosen scopes.

## Windows API / hook
CreateFileW(\\.\C:), DeviceIoControl FSCTL_ENUM_USN_DATA / FSCTL_QUERY_USN_JOURNAL / FSCTL_READ_USN_JOURNAL; Windows service (SCM)

## Rust crates
usn-journal-rs or ntfs-reader, windows-service, jwalk, notify

## Verify by
Unit on fixture volume image + manual admin run

## Done when
- [x] Indexes C: in < 3 s, stays live via USN journal, survives reboot
- [x] lab uses fixture tree
- [x] service install done by the user

## Notes
- Worker (feat/file-01-index, muse+sol-review): pure USN V2/V3 buffer parser in `crates/zug-index/src/usn.rs` (synthetic MFT/USN fixture buffers in `usn::tests`: `parses_v2_buffer_round_trip`, `parses_v3_buffer_and_resolves_parent_chain`, `truncated_and_overflowing_buffers_are_rejected`, `cyclic_parent_chain_returns_none_instead_of_looping`); Win32 volume/USN reader in `volume.rs` (`CreateFileW` + `DeviceIoControl` FSCTL_ENUM_USN_DATA / READ_USN_JOURNAL / QUERY_USN_JOURNAL) + `protocol.rs` (`\\.\pipe\zug-indexer` JSON, `answer_request` over `store::IndexStore`) + `service.rs` (`zug-indexer` SCM scaffold, `ServiceInstallPlan` + `sc.exe create` line) — ALL strictly gated by `zug_platform::skip_if_dry_run`, lab/tests never open `\\.\C:` or touch SCM (`volume::tests::volume_reader_is_dry_run_gated_and_never_opens_a_handle_in_lab`, `service::tests::install_is_dry_run_gated_and_never_touches_scm_in_lab`). Non-admin fallback parallel walk + `notify` watch in `walker.rs` (`fixture_tree_snapshot` = 50k `files:realistic-tree` rows, `walk_collects_files_and_folders`); SQLite persistence in `store.rs` (`upsert_and_query_round_trip`, survives reboot via WAL file store).
- `Indexes C: in < 3 s` + `service install done by the user` left unticked per task (needs_admin): coordinator admin run only (close Raycast, install `zug-indexer` as admin, measure MFT enumeration + USN liveness). Sol-review (muse+sol-review lane): USN parser + pipe framing + SCM gate pre-merge.
- No new deps (pre-wired `rusqlite`, `notify`, `serde`, `windows`, `zug-platform`, `zug-lab`, `zug-search`). Spec drift: `usn-journal-rs`/`ntfs-reader`/`windows-service`/`jwalk` from the spec table were not used — hand-rolled parser over `windows` + `notify` + `rusqlite` keeps the dep tree to the pre-wired stack.
- Oracle fixes (sol-review round 2): corrected V3 to real 128-bit `FILE_ID_128` layout (header 76, name at 76) and V4 skip with no-name handling; `FILE_ATTRIBUTE_DIRECTORY=0x10` and exact Win32 `USN_REASON_*` (dropped invented CLOSE_* bits, `is_delete` now `FILE_DELETE` only); header/alignment/name-offset bounds + FRN low-48 normalization with visited-set cycle detection; ENUM/JOURNAL pagination via the 8-byte cursor with `ERROR_HANDLE_EOF` and `GetLastError` captured before `CloseHandle`, real `READ_USN_JOURNAL_DATA_V0` and `USN_JOURNAL_DATA_V0` decode; real SCM (`OpenSCManagerW`/`CreateServiceW`/`OpenServiceW`/`StartServiceW`/`DeleteService`) + `TokenElevation` check behind dry-run; pipe `PipeServer`/`PipeClient` with limit caps and propagated SQLite errors; `windows` features added only (`Win32_System_DataExchange/Memory/Ole/SystemServices`, `Win32_UI_Shell_Common`) so `Cargo.lock` is untouched. Covered by new unit tests (`parses_v3_buffer_128bit_layout...`, `v4_records_are_skipped_cleanly`, `bounds_and_alignment...`, `win32_constants_match...`, enum/journal input/split/V0 tests, pipe stream + caps tests).
- Oracle recheck (round 3): `ERROR_HANDLE_EOF` is 38 (not 701); live journal reads now query `FSCTL_QUERY_USN_JOURNAL` for the real `UsnJournalID` (`resolve_journal_id`) instead of hardcoding 0; `ConnectNamedPipe` treats `ERROR_PIPE_CONNECTED` (535) as connected and `FlushFileBuffers` runs before `DisconnectNamedPipe`; V3 records with non-zero `FILE_ID_128` high 64 bits are rejected with typed `NonZeroFileIdHigh` (never silently truncated); incremental store upserts resolve parents via the SQLite FRN index and key by FRN (rename ghosts and nested drops fixed).
- Oracle final (round 4): stale-FRN deletes are volume-scoped; directory renames cascade to descendants in the same transaction; batch+DB resolution is fixed-point and order-independent with unresolved counts via `apply_usn_records_detailed`; Win32 gates use `skip_if_dry_run` for elevation/journal/drive-type intents.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
