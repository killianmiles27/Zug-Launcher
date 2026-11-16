---
id: WINT-12
title: "Calendar (today's events)"
area: Windows integration
priority: P3
phase: 5
status: not-started
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [calendar, meeting]
raycast_tier: Free
---

# WINT-12 — Calendar (today's events)

## Raycast behaviour (parity target)
Calendar integration, events in root search, join meeting.

## Our spec
Microsoft Graph / Google Calendar via OAuth PKCE (user's own app registration). Join links detection (Teams/Zoom/Meet).

## Windows API / hook
-

## Rust crates
oauth2, reqwest

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [ ] lab/scenarios/wint-12.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [ ] ui-lint clean
- [ ] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
