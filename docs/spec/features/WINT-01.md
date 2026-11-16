---
id: WINT-01
title: Windows Settings search (every setting + Control Panel)
area: Windows integration
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [settings, control panel, display, bluetooth settings]
raycast_tier: Free
---

# WINT-01 — Windows Settings search (every setting + Control Panel)

## Raycast behaviour (parity target)
Root search covers every setting from the Windows settings catalog and Control Panel tasks, grouped by Windows' categories.

## Our spec
Ship a curated catalog: ~250 ms-settings: URIs with keywords + Control Panel canonical names + task links. Results labeled 'Windows Settings' (as in screenshot).

## Windows API / hook
ms-settings: URIs; control.exe /name Microsoft.*; shell:::{CLSID}

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-01.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Implemented `crates/zug-win/src/settings.rs`: 210-entry curated catalog
(13 categories) of `ms-settings:` URIs, Control Panel canonical names and
`shell:`/`shell:::` folders as `SearchItem`s (`ItemKind::Setting`, which
`zug-search` tags `Windows Settings`; the category is the subtitle, so
section grouping falls out of `group_into_sections`). `open_entry` is
`ShellExecuteExW` gated by `zug_platform::skip_if_dry_run` (real launches
also recorded via `applied()`); classic tools (`taskmgr.exe`, `diskmgmt.msc`,
…) open directly through the shell search path. Note: the task prompt
says `ItemKind::WindowsSetting`, but the shipped enum is
`ItemKind::Setting` with `type_tag() == "Windows Settings"`.

Evidence (branch `feat/win-core`): 7 unit tests in
`crates/zug-win/src/settings.rs` (`catalog_meets_the_spec_size_and_shape`,
`canonical_ids_and_categories_exist`,
`search_items_are_setting_kind_with_windows_settings_tag`,
`search_finds_display_wifi_and_recycle_bin`,
`fixture_catalog_hdr_settings_query_ranks_hdr_settings`,
`control_panel_and_shell_targets_have_stable_open_files`,
`open_entry_records_a_dry_run_shell_execute`) + lab scenario
`lab/scenarios/wint-01.toml` (id `srch-wint-01`) passing on a live
instance (`target/lab/run-6852`, top `HDR Settings`, keystroke->results
6.8 ms). Contact sheet `target/lab/run-6852/contact-sheet.png` reviewed
by the worker against `docs/spec/design-tokens.toml` (navy acrylic, search
bar + `Quick AI Tab` hint, `Windows Settings` tag) — coordinator review
still pending, so that box stays unticked. `cargo xtask check` green
(fm﻿t, clippy, test, spec, perf smoke, lab-selftest, ui-lint clean).
Scenarios use the `srch-` id prefix (unified evaluator installs only for
`srch-*`/`app-*` lab names — same workaround as `srch-calc-05`) and the
file name stays `wint-01.toml`.
Spec issues / follow-ups: none new; Power/Sleep and Recycle Bin rows are
in the catalog (`Power & Sleep`, `Recycle Bin`).
