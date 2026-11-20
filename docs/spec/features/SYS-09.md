---
id: SYS-09
title: "Volume Up/Down/Set/Mute (0/25/50/75/100%)"
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [sound, audio, volume]
raycast_tier: Free
---

# SYS-09 — Volume Up/Down/Set/Mute (0/25/50/75/100%)

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
IAudioEndpointVolume (Core Audio) on default render endpoint

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-09.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Implementation (2026-11-16, branch feat/sys-09-audio-ui): `Raise Volume`,
  `Lower Volume`, `Set Volume 0/25/50/75/100%`, `Mute Volume`/`Unmute Volume`
  (9 catalogue rows). Pure helpers `audio::{clamp_percent, percent_to_scalar,
  step_percent, is_volume_preset}`; native `default_endpoint_volume` resolves
  `IMMDeviceEnumerator` default device + `Interface::cast::<IAudioEndpointVolume>()`
  because `IMMDevice::Activate` needs un-enabled StructuredStorage/Variant
  features. Raise/Lower step = ±10% (pinned `VOLUME_STEP_PERCENT`). Notes
  appended; the real-run box stays unticked.
- Evidence: `audio::tests` (presets pin, clamp/step edges, scalar round-trip,
  catalogue plan agreement), `catalog::tests::sys09_preset_commands_cover_every_pinned_level`,
  `catalog::tests::search_items_rank_by_keyword_with_zug_search` (louder/quieter/mute/max volume),
  `exec::tests::dry_run_dispatch_covers_every_sys_command` and
  `dry_run_wrappers_hit_the_same_plans` (dry-run records the
  `IAudioEndpointVolume::*` plans, `applied` stays empty).
  Scenario `lab/scenarios/sys-09.toml` (id `srch-sys-09`) passed in
  `target/lab/run-6196` (fixture `Raise Volume` top for `raise volume`,
  lint clean, perf 7.45 ms). Not covered by lab: real volume change
  (needs real-Windows run — left unticked).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
