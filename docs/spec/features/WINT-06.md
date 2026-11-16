---
id: WINT-06
title: "Browser integration (tabs, history, bookmarks)"
area: Windows integration
priority: P2
phase: 4
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: terra
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [tabs, bookmarks, history]
raycast_tier: Free
---

# WINT-06 — Browser integration (tabs, history, bookmarks)

## Raycast behaviour (parity target)
Browser extension; {browser-tab} placeholder; Search Browser Tabs.

## Our spec
Bookmarks/history: read Chromium 'Bookmarks' JSON + copy of 'History' SQLite (no extension needed). Tabs & page content: tiny MV3 extension + native messaging host.

## Windows API / hook
Chrome native messaging (registry NativeMessagingHosts)

## Rust crates
rusqlite, serde_json

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
