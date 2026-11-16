---
id: WINT-15
title: Dictation (speech to text)
area: Windows integration
priority: P3
phase: 3
status: not-started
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
- [ ] lab/scenarios/wint-15.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
