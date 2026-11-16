---
id: FILE-01
title: Instant filename index (NTFS MFT + USN journal)
area: File search
priority: P0
phase: 2
status: not-started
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
- [ ] lab uses fixture tree
- [ ] service install done by the user

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
