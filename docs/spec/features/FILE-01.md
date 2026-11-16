---
id: FILE-01
title: Instant filename index (NTFS MFT + USN journal)
area: File search
priority: P0
phase: 2
status: in-review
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
- [ ] Indexes C: in < 3 s, stays live via USN journal, survives reboot
- [x] lab uses fixture tree
- [ ] service install done by the user

## Notes
- Worker (feat/file-01-index, muse+sol-review): pure USN V2/V3 buffer parser in `crates/zug-index/src/usn.rs` (synthetic MFT/USN fixture buffers in `usn::tests`: `parses_v2_buffer_round_trip`, `parses_v3_buffer_and_resolves_parent_chain`, `truncated_and_overflowing_buffers_are_rejected`, `cyclic_parent_chain_returns_none_instead_of_looping`); Win32 volume/USN reader in `volume.rs` (`CreateFileW` + `DeviceIoControl` FSCTL_ENUM_USN_DATA / READ_USN_JOURNAL / QUERY_USN_JOURNAL) + `protocol.rs` (`\\.\pipe\zug-indexer` JSON, `answer_request` over `store::IndexStore`) + `service.rs` (`zug-indexer` SCM scaffold, `ServiceInstallPlan` + `sc.exe create` line) — ALL strictly gated by `zug_platform::skip_if_dry_run`, lab/tests never open `\\.\C:` or touch SCM (`volume::tests::volume_reader_is_dry_run_gated_and_never_opens_a_handle_in_lab`, `service::tests::install_is_dry_run_gated_and_never_touches_scm_in_lab`). Non-admin fallback parallel walk + `notify` watch in `walker.rs` (`fixture_tree_snapshot` = 50k `files:realistic-tree` rows, `walk_collects_files_and_folders`); SQLite persistence in `store.rs` (`upsert_and_query_round_trip`, survives reboot via WAL file store).
- `Indexes C: in < 3 s` + `service install done by the user` left unticked per task (needs_admin): coordinator admin run only (close Raycast, install `zug-indexer` as admin, measure MFT enumeration + USN liveness). Sol-review (muse+sol-review lane): USN parser + pipe framing + SCM gate pre-merge.
- No new deps (pre-wired `rusqlite`, `notify`, `serde`, `windows`, `zug-platform`, `zug-lab`, `zug-search`). Spec drift: `usn-journal-rs`/`ntfs-reader`/`windows-service`/`jwalk` from the spec table were not used — hand-rolled parser over `windows` + `notify` + `rusqlite` keeps the dep tree to the pre-wired stack.
