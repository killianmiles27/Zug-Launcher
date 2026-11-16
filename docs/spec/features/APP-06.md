---
id: APP-06
title: Open file location / properties
area: Applications
priority: P1
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-apps
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# APP-06 — Open file location / properties

## Raycast behaviour (parity target)
Show in File Explorer.

## Our spec
Reveal target exe (not the .lnk) + Properties dialog.

## Windows API / hook
SHOpenFolderAndSelectItems; SHObjectProperties

## Rust crates
windows

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/app-06.toml passes
- [ ] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11 worker: implemented in `crates/zug-apps/src/file_location.rs` — pure `plan_reveal`/`plan_properties(app)` over the `App` record: reveal target is the resolved `.exe` (never the `.lnk`; an unresolved `.lnk`/non-exe target or no target is `Unavailable`), reveal → `SHOpenFolderAndSelectItems(folder=parent, select=target)` via `ILCreateFromPathW` PIDLs, properties → `SHObjectProperties(SHOP_FILEPATH, path, NULL)`. Every Win32 call gated via `skip_if_dry_run` + `applied()`; outcomes carry exact `SideEffect`s. Unit tests: `reveal_targets_the_exe_not_the_shortcut`, `reveal_plan_records_folder_and_exe`, `properties_plan_uses_filepath_sheet`, `parent_dir_reads_last_component`, `dry_run_records_intents_and_reaches_no_os` (all dry-run, no OS calls). Lab: `lab/scenarios/app-06.toml` passes (`target/lab/run-28156`, ok assert: top VS Code, query code, actions_open, event ctrl+k, lint clean, keystroke 6.5 ms vs 8 budget; perf-assert failures on earlier runs were machine load, CPU 100%, baseline app-04 failed the same way). Perf: `cargo xtask perf --smoke` keystroke p95 0.019 ms (ok vs 8), hotkey 0.038 ms (ok vs 16) — no regression. Visual: `target/lab/run-28156/contact-sheet.png` — navy glass, glacier-blue selection, search-bar `Quick AI  Tab` hint, footer `Zug opened` + `Actions Ctrl K`, identical chrome to baseline app-04 (no UI changed in this task). No new deps. One infra fix shared with APP-07/08: `crates/zug-apps/src/lib.rs` gains a crate-wide `DRY_RUN_TEST_LOCK`; the five dry-run tests (incl. launch/synonyms test-only) took that lock instead of per-module `ENV_LOCK`s, which raced on the shared log and flaked (`launch::dry_run_records_exact_intents_and_reaches_no_os`). Spec issue: none.
