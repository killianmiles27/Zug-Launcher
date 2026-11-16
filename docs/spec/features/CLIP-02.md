---
id: CLIP-02
title: Respect password managers / sensitive data
area: Clipboard history
priority: P0
phase: 2
status: not-started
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
- [ ] lab/scenarios/clip-02.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
