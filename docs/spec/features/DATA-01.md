---
id: DATA-01
title: Config as files (TOML) + live reload
area: "Data & sync"
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [config, dotfiles]
raycast_tier: Free
---

# DATA-01 — Config as files (TOML) + live reload

## Raycast behaviour (parity target)
Settings live in the app's internal database.

## Our spec
%APPDATA%\Zug\config.toml, snippets.toml, quicklinks.toml, providers.toml; Settings UI writes them; external edits hot-reload.

## Windows API / hook
-

## Rust crates
toml_edit (preserve comments), notify

## Verify by
Unit + lab scenario

## Done when
- [ ] lab/scenarios/data-01.toml passes and behaviour matches 'Our spec'

## Notes
Implemented `crates/zug-config` (new workspace member): `ConfigStore` owns
`%APPDATA%\Zug\{config,snippets,quicklinks,providers}.toml`, with
`ConfigPaths::lab_dir` for `%LOCALAPPDATA%\ZugLab\<name>\config` and
`ZUG_CONFIG_DIR` / `ZUG_LAB` env resolution. Writes go through `toml_edit`
(header comments + unknown keys preserved, `[[*]]` header-decor carried
over on array saves) and are atomic (temp file + rename in the same dir).
Missing files decode as defaults; `ensure_defaults()` writes commented
starter templates without overwriting user files. `ConfigWatcher` watches
the dir via `notify` (200 ms debounce), swaps the shared snapshot on
success, and on invalid TOML emits `Error{file,message}` while retaining
the last valid snapshot, recovering when the file is fixed. API keys are
never in these files (Credential Manager per `ai-byok.md`).

Evidence (2026-11-16, branch `feat/data-01-config`): 7 unit tests
(`paths::tests::*`, `types::tests::*`, watcher debounce) + 11 integration
tests in `crates/zug-config/tests/integration.rs` using per-test temp dirs:
`missing_files_yield_defaults`, `ensure_defaults_creates_templates_without_overwriting`,
`programmatic_save_preserves_comments_and_unknown_keys`,
`snippet_save_preserves_header_comment`, `quicklink_and_provider_saves_round_trip`,
`saves_leave_no_temp_files`, `update_document_generic_mutation_preserves_formatting`,
`reload_picks_up_external_edits`, `invalid_toml_keeps_last_valid_and_surfaces_parse_error`,
`watcher_reloads_external_edits`, `watcher_error_then_recovery` — all pass.
`cargo xtask check` green (fmt, clippy, test, spec ok: 180 features,
lab-selftest single/concurrent). New deps: `toml_edit 0.22` + `notify 8`
(workspace `docs/spec/stack.md`); `serde`/`toml` already workspace deps;
no new deps beyond those. `lab/scenarios/data-01.toml` written per AGENTS.md
§4.2 with 1:1 test mapping in comments, but LAB-05 runner is not built yet
(`cargo xtask lab` prints "scenarios arrive with LAB-05"), so the Done-when
box stays unticked and runner execution waits on LAB-05. No perf regression
(config reload is 4 small files, no hot path).
