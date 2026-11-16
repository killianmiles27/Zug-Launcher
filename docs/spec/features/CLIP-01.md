---
id: CLIP-01
title: Clipboard capture (all formats)
area: Clipboard history
priority: P0
phase: 2
status: not-started
depends_on: [CORE-21, LAB-10]
crate: zug-clip
lane: muse+sol-review
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [clipboard, copy history, paste]
raycast_tier: Free
---

# CLIP-01 — Clipboard capture (all formats)

## Raycast behaviour (parity target)
Records text, images, files, links, emails, colors; keeps all original formats; groups multi-item copies.

## Our spec
Same. Store each format blob; dedupe by hash; capture source app + timestamp.

## Windows API / hook
AddClipboardFormatListener → WM_CLIPBOARDUPDATE; OpenClipboard/EnumClipboardFormats/GetClipboardData (CF_UNICODETEXT, 'HTML Format', 'Rich Text Format', CF_DIBV5, 'PNG', CF_HDROP)

## Rust crates
windows, clipboard-win

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/clip-01.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
