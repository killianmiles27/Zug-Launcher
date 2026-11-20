---
id: SYS-11
title: Switch sound output / input device
area: System commands
priority: P2
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse+sol-review
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [speakers, headphones, microphone]
raycast_tier: Free
---

# SYS-11 — Switch sound output / input device

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
IMMDeviceEnumerator + undocumented IPolicyConfig::SetDefaultEndpoint

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-11.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Implementation (2026-11-16, branch feat/sys-09-audio-ui): `Switch Audio Output`
  / `Switch Audio Input` rows. Model: `AudioDevice`/`AudioDeviceKind`
  (`next_device` cycles, `validate_switch` checks kind/existence). Native:
  `IMMDeviceEnumerator::EnumAudioEndpoints` + `GetDefaultAudioEndpoint`, and
  the switch via the undocumented `IPolicyConfig` COM interface
  (`CLSID {870AF99C-171D-4F9E-AF0D-E63DF40C2BC9}`,
  `IID {F8679F50-9274-4E8A-9CF9-70B7D115395C}`). windows-rs 0.61 has no
  wrapper, so the native binds only vtable slot 3 (`SetDefaultEndpoint`)
  through an `IUnknown` created by generic `CoCreateInstance` (the object
  vtable at that pointer is the IPolicyConfig vtable). `lane: muse+sol-review`:
  kept the layout/GUID verbatim from EndpointSwitcher/SoundVolumeView and
  commented it; sol review of the slot-3 layout is outstanding (left for
  the coordinator). Dry-run gates before COM init. Real-run box stays unticked.
- Evidence: `devices::tests` (cycle, validation, ids) +
  `exec::tests::dry_run_mixer_device_and_solar_wrappers_record_intents_only`
  (`IPolicyConfig::SetDefaultEndpoint` + `IMMDeviceEnumerator::EnumAudioEndpoints`
  intents recorded, no COM in lab). Scenario `lab/scenarios/sys-11.toml`
  (id `srch-sys-11`) passed in `target/lab/run-6484` (fixture `Switch Audio
  Output` top for `switch audio`, lint clean, perf 6.7 ms).

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
