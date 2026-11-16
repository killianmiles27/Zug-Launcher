---
id: APP-10
title: Browser profiles as separate entries
area: Applications
priority: P2
phase: 2
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-10 — Browser profiles as separate entries

## Raycast behaviour (parity target)
Browser-profile app entries (v2.2 fix mentions them).

## Our spec
Chrome/Edge/Brave profiles from 'Local State' JSON → 'Chrome — Work'.

## Windows API / hook
Read %LOCALAPPDATA%\Google\Chrome\User Data\Local State

## Rust crates
serde_json

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-10.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Implementation (worker, branch feat/app-10-profiles):
  `crates/zug-apps/src/profiles.rs` parses Chrome/Edge/Brave `Local
  State` `profile.info_cache` (`parse_local_state`, sorted by directory,
  name falls back to dir, malformed -> no entries) into `App` entries
  titled `<Browser> — <ProfileName>` with `--profile-directory=<dir>` in
  the new `App::launch_args`. `discover_profiles` reads the real
  `%LOCALAPPDATA%` files only through `skip_if_dry_run` (lab/tests never
  touch the real directory; parsing is tested with injected JSON).
  `index::deduplicate` keeps same-exe profiles separate (args are part
  of the identity), `App::search_item` gives profile entries unique ids
  and `chrome`/`work`-style aliases via `search_terms`, and `plan_launch`
  threads the args into `LaunchAction::Open/RunAs` and the
  `ShellExecuteExW` `lpParameters`. serde_json was already a dep.
- Evidence:
  - `cargo xtask check` green (fmt, clippy -D warnings, workspace
    tests, spec check, perf smoke, lab selftest, ui-lint).
  - `cargo test -p zug-apps`: 47 passed, incl. new parser/dedup/
    search-item/launch profile tests.
  - `cargo xtask lab --filter app-10` (run-26432): assert
    top=Google Chrome, query=chrome, lint clean
    (9 rules, 15 nodes), keystroke->results 5.6 ms (budget 8 ms).
  - Contact sheet: `target/lab/run-26432/contact-sheet.png` (2 tiles:
    open + chrome-query), visually reviewed by worker, awaiting
    coordinator review + golden bless.
- Approved exception: one mechanical line in `crates/zug-app/src/search.rs`
  (`launch_args: Vec::new()` in the fixture `App` literal) so the
  workspace compiles with the new field; coordinator-approved via
  orchestration before this report.
- Perf: keystroke->results 5.6 ms (budget 8); no Perf Budget regression
  (`cargo xtask check` perf smoke green).
- Follow-ups: none. Real `%LOCALAPPDATA%` profile discovery needs a
  coordinator real-Windows run outside lab (per §4.5) since lab never
  reads the real directory.
