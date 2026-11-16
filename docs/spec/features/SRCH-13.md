---
id: SRCH-13
title: URL detection
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [link, website]
raycast_tier: Free
---

# SRCH-13 — URL detection

## Raycast behaviour (parity target)
Typed URL/domain surfaces open actions; infers https://.

## Our spec
Same + 'open in browser profile X'.

## Windows API / hook
ShellExecuteExW

## Rust crates
url

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-13.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-07-hotkeys): `crates/zug-search/src/urls.rs` —
  `detect_url` classifies the trimmed single-token query with the `url`
  crate: explicit `scheme://` parses directly, bare domains infer
  `https://` and need a domain host (dot + alphabetic TLD ≥2, or
  `localhost`, IP, or `:port`) so plain words never surface; queries
  with whitespace are rejected. `url_actions` emits `Open …` plus one
  `Open in <profile> …` per `BrowserProfile` (ids `url-open` /
  `url-open-in-<slug>`), and `prepend_url_actions` leads a ranked list
  with them on URL queries only (identity otherwise). `open_url` /
  `open_url_in_profile` are `ShellExecuteExW` via `skip_if_dry_run`
  (lab records `ShellExecuteExW url="…"` and returns `Ok`; the real
  run forwards once to `zug_platform::run_system_command` with no
  double logging). No direct Win32 in this crate.
- Evidence: 5 unit tests in `urls.rs` incl.
  `bare_domains_infer_https_and_explicit_schemes_round_trip`
  (`github.com` → `https://github.com/`, explicit round-trip),
  `plain_words_and_spaced_queries_are_not_urls`,
  `url_actions_include_open_and_each_profile`,
  `url_actions_lead_a_url_query_but_not_a_plain_query`,
  `open_url_is_dry_run_only_in_lab` (2 `ShellExecuteExW` dry-run
  lines, empty-URL error); all 79 lib tests + 3 integration tests
  green, `tests/ranking.toml` 14 cases green;
  `lab/scenarios/srch-13.toml` passes (`top=Toggle HDR` for `hdr`,
  lint clean, keystroke→results 4.912ms ≤ 8ms). Contact sheet:
  `target/lab/run-7160/contact-sheet.png`. `cargo xtask check` passed.
  No new dependency: `url 2.5.8` was already in
  `crates/zug-search/Cargo.toml` (docs/spec/stack.md).
- Follow-up (coordinator, Batch 8 wiring): GPUI open-action rows and
  profile picker in `LauncherView` from `prepend_url_actions`
  (profiles from settings); no `zug-app` changes here.
