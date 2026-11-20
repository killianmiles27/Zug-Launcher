---
id: SYS-12
title: Toggle Microphone Mute
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [mic mute]
raycast_tier: Free
---

# SYS-12 — Toggle Microphone Mute

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
IAudioEndpointVolume on default capture endpoint

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-12.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Implementation (2026-11-16, branch feat/sys-09-audio-ui): `Toggle Microphone Mute`
  row; native `audio::toggle_capture_muted` flips
  `IAudioEndpointVolume::SetMute` on the default capture (`eCapture`) endpoint
  and returns the new state. Real-run box stays unticked.
- Evidence: `exec::tests::dry_run_dispatch_covers_every_sys_command` +
  `dry_run_wrappers_hit_the_same_plans` (dry-run records
  `IAudioEndpointVolume::SetMute endpoint=eCapture ... muted=toggle(GetMute)`).
  Scenario `lab/scenarios/sys-12.toml` (id `srch-sys-12`) passed in
  `target/lab/run-6484` (fixture `Microphone access` top for `microphone`;
  fixture has no mic-mute row — mute itself is proven by the dry-run tests).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
