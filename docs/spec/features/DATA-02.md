---
id: DATA-02
title: Sync via folder (OneDrive/Dropbox/git)
area: "Data & sync"
priority: P2
phase: 5
status: in-review
depends_on: [CORE-22]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [sync, backup]
raycast_tier: Pro
---

# DATA-02 — Sync via folder (OneDrive/Dropbox/git)

## Raycast behaviour (parity target)
Cloud Sync (Pro) across Mac/Windows/iOS.

## Our spec
Point config dir at any synced folder; conflict-safe (per-item files, last-write wins with backup). No account.

## Windows API / hook
-

## Rust crates
-

## Verify by
Unit + lab scenario

## Done when
- [x] lab/scenarios/data-02.toml passes and behaviour matches 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Implemented `crates/zug-config/src/sync.rs`: per-file folder sync between the
config dir and any synced folder (OneDrive/Dropbox/git checkout — no account,
no service), exposed as `sync_dirs(local, sync) -> SyncReport`. Files absent
on one side are copied to the other (first-sync); identical files noop.
Conflicts resolve by deterministic last-write-wins — newer mtime wins, ties
break by a per-file revision stamp (kept in `zug-sync.toml` inside the sync
folder), then by lexicographically larger bytes — so every machine picks the
same winner regardless of sync order. The loser's bytes are preserved as a
timestamped `<file>.conflict.<yyyymmdd-hhmmss>.bak` backup next to the losing
file before any overwrite (never silently discarded); backups never
overwrite each other (a numeric suffix disambiguates same-second backups).

Evidence (2026-11-16, branch `feat/data-02-sync-themes`): unit tests
`winner_is_newer_mtime_regardless_of_order`,
`winner_tie_breaks_by_revision_then_bytes`,
`backup_name_carries_timestamp_and_never_overwrites`; integration tests
`folder_sync_pushes_new_file_to_synced_folder`,
`folder_sync_pulls_new_remote_file_and_noops_when_identical`,
`folder_sync_last_write_wins_and_backs_up_the_loser`,
`folder_sync_remote_newer_wins_and_keeps_revision_stamp`; all pass.
`lab/scenarios/data-02.toml` (runnable LAB-05 scenario) passes live via
`cargo xtask lab --filter data-02` (contact sheet run-7664, lint clean).
No new deps (std only; reuses ConfigFile::{all,filename} + atomic_write).
