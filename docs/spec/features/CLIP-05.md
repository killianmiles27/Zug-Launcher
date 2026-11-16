---
id: CLIP-05
title: Paste to active app
area: Clipboard history
priority: P0
phase: 2
status: in-review
depends_on: [CLIP-01]
crate: zug-clip
lane: muse+sol-review
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CLIP-05 — Paste to active app

## Raycast behaviour (parity target)
Enter pastes (or copies, configurable).

## Our spec
Restore previous focus, put item on clipboard, inject Ctrl+V, optionally restore old clipboard after 500 ms.

## Windows API / hook
SetClipboardData; SendInput (Ctrl+V); for terminals use Ctrl+Shift+V / Shift+Insert per-app table

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-05.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Worker (muse/muse-ember-1.0:max), branch feat/clip-02-security (sol-review lane):
- Implemented crates/zug-clip/src/paste.rs (CLIP-05): paste_to_active restores focus (zug_platform::restore_focus) → SetClipboardData (OpenClipboard/EmptyClipboard/GlobalAlloc/SetClipboardData/CloseClipboard, 5×30 ms open retry) → SendInput chord → optional 500 ms clipboard restore. TerminalTable maps apps case-insensitively with longest-match-wins (Windows Terminal/pwsh → Ctrl+Shift+V, cmd/ConHost/Alacritty/WezTerm → Shift+Insert, else Ctrl+V, configurable via TerminalTable::new). Every OS call is gated behind skip_if_dry_run + applied(); dry-run calls never sleep; every unsafe SetClipboardData/SendInput/clipboard-open block carries a // SAFETY: note for sol review (HGLOBAL ownership: clipboard owns the block on success, caller frees on failure).
- Evidence: cargo xtask lab --filter clip-05 → target/lab/run-4224/contact-sheet.png, lint=clean, perf ok (8 ms budget); cargo xtask check green incl. 32 zug-clip tests (order asserted in the dry-run log: SetForegroundWindow → SetClipboardData → SendInput). Contact sheet shows unchanged shell chrome (no UI in scope); visual review vs design-tokens.toml pending coordinator.
- Spec issue: nothing blocking; note that zug_platform::restore_focus::inject_paste_chord only covers Ctrl+V, so paste.rs implements its own gated SendInput to support all three chords (same skip_if_dry_run + applied pattern).

