---
id: CLIP-02
title: Respect password managers / sensitive data
area: Clipboard history
priority: P0
phase: 2
status: in-review
depends_on: [CLIP-01]
crate: zug-clip
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [privacy, password]
raycast_tier: Free
---

# CLIP-02 — Respect password managers / sensitive data

## Raycast behaviour (parity target)
Disabled Applications (password managers excluded by default).

## Our spec
Honor 'ExcludeClipboardContentFromMonitorProcessing', 'CanIncludeInClipboardHistory'=0, 'Clipboard Viewer Ignore' formats + app denylist (1Password, Bitwarden, KeePassXC). Regex filters for keys/tokens (sk-..., ghp_...).

## Windows API / hook
RegisterClipboardFormatW for those names

## Rust crates
regex

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/clip-02.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Worker (muse/muse-ember-1.0:max), branch feat/clip-02-security:
- Implemented crates/zug-clip/src/privacy.rs (CLIP-02): PrivacyFilter honors ExcludeClipboardContentFromMonitorProcessing + Clipboard Viewer Ignore on presence and CanIncludeInClipboardHistory only on "0", a case-insensitive substring denylist defaulting to 1Password/Bitwarden/KeePassXC, and compiled regex secret patterns (sk-…, ghp_/gho_/ghu_/ghs_/ghr_, xox…, AKIA…, PEM headers). Exclusion order: marker format → denied app → secret text; the reason carries no secret payload. Wired into capture via capture_checked/capture_once_checked (CaptureOutcome::Filtered, no SQLite write); capture_formats stays filter-free for storage tests. register_privacy_formats (RegisterClipboardFormatW) is dry-run gated with placeholder ids.
- Evidence: cargo xtask lab --filter clip-02 → target/lab/run-2140/contact-sheet.png, lint=clean, perf ok (8 ms budget); cargo xtask check green (fmt, clippy -D warnings, 32 zug-clip tests, spec, perf smoke, lab selftest, ui-lint 40 nodes clean). Contact sheet shows unchanged shell chrome (no UI in scope); visual review vs design-tokens.toml pending coordinator.
- Spec issue: the spec says RegisterClipboardFormatW 'for those names' without pinning CanIncludeInClipboardHistory semantics; verified against Win10 docs — only "0" opts out, so "1"/empty keep the copy. Note: marker-data decoding accepts UTF-16LE or ASCII (clipboard drivers vary).

