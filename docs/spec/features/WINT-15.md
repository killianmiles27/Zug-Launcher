---
id: WINT-15
title: Dictation (speech to text)
area: Windows integration
priority: P3
phase: 3
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [dictation, voice, speech]
raycast_tier: Pro
---

# WINT-15 — Dictation (speech to text)

## Raycast behaviour (parity target)
Dictate into active app / to Note / dictation history; Pro on Windows.

## Our spec
Local Whisper (whisper.cpp, GPU via Vulkan/CUDA) or any STT API key. Push-to-talk hotkey; inserts via paste.

## Windows API / hook
WASAPI capture

## Rust crates
cpal, whisper-rs

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-15.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Implemented `crates/zug-win/src/dictation.rs` + `catalog.rs`: `PushToTalk` state machine, silence-gated `transcribe`, `SttBackend` implementations (`OpenAiWhisperHttp` multipart/WAV over `reqwest`, `WhisperCliBackend` dry-run gated subprocess, `FakeStt`), `Win32_Media_Audio` WASAPI capture behind `skip_if_dry_run` + `ComGuard` (`RPC_E_CHANGED_MODE`-safe), `paste_into_active` (clipboard + `restore_previous_foreground` + `inject_paste_chord`), `save_to_note`, `History` ring, and catalog commands (`Dictate into Active App`, `Dictate to Note`, `Search Dictation History`). Used direct `Win32_Media_Audio` + `whisper-cli`/HTTP instead of `whisper-rs`/`cpal` (no CMake/Clang in environment).
- Evidence: `cargo clippy --tests -p zug-win -- -D warnings` clean; `cargo test -p zug-win` 70 passed (`state_pipeline_and_ring`, `dry_run_capture_whisper_cli_paste_and_note_are_safe`); `cargo xtask lab --filter wint-15` green (`ui-lint: clean (9 rules, 20 nodes)`, `5.912 ms <= 8 ms`, contact sheet `target/lab/run-24608/contact-sheet.png` reviewed).
