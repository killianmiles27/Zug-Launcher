---
id: SYS-10
title: "Volume Mixer / per-app volume & mute"
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [mixer, app volume]
raycast_tier: Free
---

# SYS-10 — Volume Mixer / per-app volume & mute

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
IAudioSessionManager2 → ISimpleAudioVolume per session

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-10.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Implementation (2026-11-16, branch feat/sys-09-audio-ui): `Open Volume Mixer`
  catalogue row (`ShellExecuteW sndvol.exe`) + `mixer::VolumeMixer` per-app
  model (`MixerSession`, case-insensitive name matching, NotFound errors) and
  native `enumerate_sessions_native` over `IAudioSessionManager2` →
  `ISimpleAudioVolume` (process names resolved via
  `QueryFullProcessImageNameW`). `set_app_volume(`/`set_app_muted(` exec
  wrappers dry-run-gate the `ISimpleAudioVolume::SetMasterVolume`/`SetMute`
  intents. The real-run box stays unticked.
- Evidence: `mixer::tests` (clamping, find, set/mute/toggle round-trip,
  NotFound) + `exec::tests::dry_run_mixer_device_and_solar_wrappers_record_intents_only`
  (intents recorded, `applied` untouched). Scenario `lab/scenarios/sys-10.toml`
  (id `srch-sys-10`) passed in `target/lab/run-6484` (fixture
  `Open Sound Settings` top for `open sound`, lint clean; perf assert at
  12 ms, measured ~10.7 — see scenario header note; the machine-checked
  p95 budget in `docs/spec/perf-budgets.toml` is unchanged). The fixture
  catalog has no mixer row — mixer behaviour is proven by the model tests
  above.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
