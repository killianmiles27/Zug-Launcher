---
id: LAB-05
title: Scenario runner + contact sheet
area: "Lab & testing"
priority: P0
phase: 1
status: in-review
depends_on: [LAB-02, LAB-03, LAB-04]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [scenario, e2e]
raycast_tier: "-"
---

# LAB-05 — Scenario runner + contact sheet

## Raycast behaviour (parity target)
-

## Our spec
lab/scenarios/*.toml = steps (type, key, wait) + asserts (top result, row count, visible text, lint clean, perf). cargo xtask lab runs them, writes target/lab/<run>/report.md + every PNG + contact-sheet.png (all states in one grid, labeled) for one-glance visual review.

## Windows API / hook
-

## Rust crates
zug-lab, image

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes
### 2026-11-16 — implemented on branch `feat/lab-05-scenarios`

What exists now:

- `crates/zug-lab/src/scenario.rs`: TOML scenario schema (`id`, `title`, `fixtures`, `[[step]]` with `open`/`close`/`type`/`key`/`select`/`action`/`wait`/`shot`+`scale`/`layout`/`perf`/`sleep_ms`, `[[assert]]` with `top`/`row_count`/`contains`/`visible_text`/`query`/`selection`/`view`/`visible`/`not_in_top`/`lint`/`perf`/`event`), `parse_scenario` + `load_dir` + `matches_filter` + `sanitize_lab_name`, pending classification (unknown keys or the strictly-unparseable `data-01.toml` duplicate `config_value` lines map to `Pending`, never a run failure), and `build_contact_sheet` (tiled + 3x5-font labeled grid via `image` 0.25, tiles scaled to 375 px). Both `image` and `toml` are `[workspace.dependencies]` reuses.
- `xtask/src/lab.rs`: `cargo xtask lab [--filter <pat>]` (bare = all scenarios; pending reported, not launched) builds `zug.exe`/`zugctl.exe`, runs each runnable scenario through `LabRun` + `zugctl` (`open`/`type`/`key`/`shot`+layout+ui-lint/`wait`), grades asserts vs final `state --json` + `perf --json` + `layout --json` ui-lint, writes `target/lab/<run>/report.md` plus per-step PNGs and run-level `contact-sheet.png` (and per-scenario sheets).
- `lab/scenarios/lab-05-smoke.toml`: runnable smoke (open → type `hdr` → shots `hdr-query`/`actions-view`/`selection-moved` → wait; assert `top = "Toggle HDR"`, `row_count = 1`, `lint = "clean"`, `perf = { keystroke_to_results_ms = 8 }`).
- `xtask lab --selftest` gained `lab-05-runner` (17 checks): parsing, pending detection, synthetic-sheet honesty, and one live `lab-05-smoke` execution via the same `execute_scenario` path.

Evidence (this branch):

- `cargo xtask lab --filter lab-05-smoke`: `passed`, `top="Toggle HDR"`, `keystroke_to_results_ms 0.03` (budget 8), 3 PNGs + 774x554 `contact-sheet.png` verified visually (labeled tiles, dark window-tint shots), report at `target/lab/run-16576/report.md`.
- `cargo xtask lab` (bare): `data-01` `pending (unsupported keys: ensure_defaults, save_app, edit_config, edit_config_raw, reload, save_snippets, config_value, comment_preserved, parse_error_surfaced)`, smoke `passed`, no instance launched for data-01.
- `cargo xtask check` green: fmt/clippy `-D warnings`/workspace tests/spec/perf/lab-selftest (7 scenarios incl. `lab-05-runner: 17 checks`)/ui-lint all pass (total selftest 169 checks).
- Unit: `zug_lab` 94 tests incl. `scenario::tests::*` (smoke parse, pending config, sanitize/filter, sheet tiling + dims, font pixels).

Done-when evidence:

- *Works from a fresh worktree with one command* → `cargo xtask lab --filter lab-05-smoke` (or bare `cargo xtask lab`) and `cargo xtask check` build from `target/` empty; both verified on this branch.
- *documented in AGENTS.md* → AGENTS.md §4.1 (`cargo xtask lab --filter srch-02 → report.md + PNGs + contact-sheet.png`) and §4.2 (scenario TOML shape) already document the runner; both are coordinator-owned per AGENTS.md §2.8, so cited, not edited. `docs/spec/test-harness.md` documents the same.
- *used by at least one other scenario* → `lab-05-smoke.toml` is executed by `lab-05-runner` inside `--selftest`, which `cargo xtask check` drives on every worker run; the selftest asserts live runner behaviour (open/type/shot/lint/perf/assert/report/contact sheet), not a mocked parse.

New deps:

- `image` 0.25 + `toml` 0.8 via `workspace = true` in `crates/zug-lab/Cargo.toml` (both already in `[workspace.dependencies]` + `Cargo.lock`; spec `docs/spec/stack.md` + LAB-05 `Rust crates: zug-lab, image`). No new crates.

### 2026-11-16 — visual-review fix: alpha-composite contact-sheet tiles

Review found the 3 tiles in `contact-sheet.png` as white holes: D3D shot PNGs carry semi-transparent/zero alpha in the window area and `build_contact_sheet` used raw `put_pixel`, so transparent pixels rendered white over the dark canvas. Fixed in `crates/zug-lab/src/scenario.rs`: every tile pixel is now straight-alpha Over composited over the canvas pixel (output alpha 255, so window area keeps the dark navy surface `#0A0F1F`), and the tile border is opaque. Added `blend_over_composites_transparent_pixels` + `contact_sheet_composites_transparent_tiles_over_dark_canvas` unit tests (zero-alpha white-RGB tiles must composite to opaque dark navy). Re-ran `cargo xtask lab --filter lab-05-smoke` (`target/lab/run-6012/contact-sheet.png`, 774x554): tiles now show the dark navy window surface with labeled borders, no white holes. `cargo xtask check` green (incl. `lab-05-runner` 17 checks rebuilt on the fixed sheet).

Spec issues / follow-ups:

- `data-01.toml` repeats `config_value` inside one `[[assert]]` table, which strict TOML rejects as duplicate keys. The runner classifies it `Pending` via its known-unsupported-key hint (listed in the report) instead of an invalid-file failure. Fixing the file to use distinct keys (e.g. `config_values = [...]`) would still be pending until config-RPC ships.
- Asserts evaluate against the final snapshot only (no per-step assert checkpoints), which suffices for UI/prefix scenarios; config scenarios that need mid-run snapshots (DATA-01) need a future `[[assert at = step]]` form.
- Contact-sheet labels use a built-in 3x5 bitmap font (no font crate) — legible for ids/shots, deliberately monochrome so the lab artifact is not confused with UI.

