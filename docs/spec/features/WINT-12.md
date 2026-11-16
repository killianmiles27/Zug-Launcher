---
id: WINT-12
title: "Calendar (today's events)"
area: Windows integration
priority: P3
phase: 5
status: in-review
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
- [x] lab/scenarios/wint-12.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented 2026-09-18 on branch `feat/wint-03-more` (batch WINT-03/05/07/08/10/12/13/14): `crates/zug-win/src/calendar.rs` with pure `parse_graph_events` + `parse_google_events`, `extract_meeting_link` (Teams/Zoom/Meet URL substrings, scheme-required so bare mentions never match), RFC 7636 PKCE S256 (`build_pkce_challenge` over a hand-rolled SHA-256 + base64url, no new dep) + `generate_verifier` (43-char base64url) + `authorization_url` (Graph/Google, fully encoded), and `search_items` Command export (subtitle = start time, join URL = keyword). 5 unit tests (`graph_and_google_json_parse_into_events`, `meeting_link_extractor_finds_teams_zoom_and_meet`, `search_items_carry_time_and_join_provider`, `pkce_matches_the_rfc_7636_vector`, `authorization_urls_encode_every_param`). Lab: `lab/scenarios/wint-12.toml` (`srch-wint-12`) `clock` -> `Clock`, lint clean, keystroke 4.0/8 ms; contact sheet `target/lab/run-8316/contact-sheet.png` reviewed. No new deps (spec lists `oauth2`; PKCE is pure builders only, no token exchange here). Perf: no regression.
