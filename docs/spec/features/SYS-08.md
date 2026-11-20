---
id: SYS-08
title: "Play/Pause, Next/Previous Track, Seek ±10s"
area: System commands
priority: P1
phase: 2
status: done
depends_on: [SRCH-10, LAB-09]
crate: zug-sys
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [music, media]
raycast_tier: Free
---

# SYS-08 — Play/Pause, Next/Previous Track, Seek ±10s

## Raycast behaviour (parity target)
Built-in System command.

## Our spec
Same; named Verb+Object; confirmation for destructive ones (shutdown, quit all) with Enter-to-confirm toast.

## Windows API / hook
GlobalSystemMediaTransportControlsSessionManager (WinRT) for targeted control + now-playing; fallback SendInput VK_MEDIA_*

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/sys-08.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
Implemented as PlayOrPauseMedia/NextTrack/PreviousTrack/SeekForward/SeekBackward (keywords play/pause/next/previous/seek/music/media) + exec wrappers → SMTC RequestAsync → GetCurrentSession → TryPlay/TryPause/TrySkipNext/TrySkipPrevious/TryChangePlaybackPositionAsync, falling back to SendInput VK_MEDIA_PLAY_PAUSE/NEXT_TRACK/PREV_TRACK via zug_platform::inject_key when SMTC has no session or fails. Seek is ±10000ms from the timeline position and has no SendInput fallback (no seek VKs), surfacing the SMTC error instead. Unit evidence: catalog/exec dry-run tests (log == SMTC RequestAsync + SendInput for transport, SMTC-only for seek). Scenario: lab/scenarios/sys-08.toml (srch-sys-08, query `pause` → top `Play or Pause Media`, lint clean; next/previous/seek verified visually where fixtures exist and in unit tests for seek). Contact sheet: target/lab/run-13912/contact-sheet.png (pause-query tile). Real-Windows check left to coordinator.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
