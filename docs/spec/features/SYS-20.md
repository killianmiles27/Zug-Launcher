---
id: SYS-20
title: Eject All Disks
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [usb, eject]
raycast_tier: Free
---

# SYS-20 — Eject All Disks

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
CM_Request_Device_EjectW on removable volumes

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-20.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/sys-16-system-tail): `Eject All Disks` in `crates/zug-sys/src/catalog.rs` (keywords `usb`, `safely remove`, `eject`; plan `CM_Request_Device_EjectW`), native in `crates/zug-sys/src/storage.rs` (removable drives via `GetDriveTypeW = DRIVE_REMOVABLE`; devnodes via `CM_Get_Device_ID_ListW` filtered to the `USBSTOR` service + `CM_Locate_DevNodeW`; eject via `CM_Request_Device_EjectW`; removable drive with no ejectable devnode is an error, never faked). Evidence: `storage::tests`, `cargo test -p zug-sys` 59 tests, `cargo xtask lab --filter sys-20` passes (top `USB` — the fixture catalog has no eject row, same pattern as sys-13; 5.163 ms), `cargo xtask check` green. Contact sheet: `target/lab/run-5316/contact-sheet.png`.
- Limitation: SD/SCSI removable disks (services other than `USBSTOR`) are detected as removable drives but report an error until more services are enumerated.
- Spec issue: none. Real-Windows run left for the coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
