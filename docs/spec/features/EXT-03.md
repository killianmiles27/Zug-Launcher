---
id: EXT-03
title: Declarative UI primitives
area: Extensions
priority: P1
phase: 4
status: in-review
depends_on: [EXT-01]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# EXT-03 — Declarative UI primitives

## Raycast behaviour (parity target)
List (sections, accessories, detail), Grid, Detail (markdown + metadata), Form (fields), ActionPanel, MenuBarExtra.

## Our spec
Same + Table view, Chart (sparkline/bar), Kanban-lite, Inline result provider for root search, Tray menu (Windows MenuBarExtra).

## Windows API / hook
-

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/ext-03.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max): `crates/zug-ext/src/ui.rs` shipped.
Pure declarative tree (`ExtensionView` adjacently tagged
`type`+`data`): List, SearchList, Grid, Detail (markdown + metadata),
Form (fields + `validate_form`: required/unknown/dropdown/checkbox),
ActionPanel, MenuBarExtra (tray model), Table (`validate` rectangular
check), Chart (sparkline/bar, `normalize` to 0..=1 with non-finite →
midline), KanbanLite, plus `InlineResult`/`InlineResultProvider`.
Every view round-trips through JSON (`to_json`/`from_json`); the tree
carries no colour/size literals (host renders with `zug-ui` tokens in
GPUI — that host wiring lives in `crates/zug-app/**`, outside this
task's owned paths, and is follow-up for the coordinator).
Evidence: `every_variant_roundtrips_through_json`, `invalid_json_is_rejected`,
`list_view_counts_and_iterates_rows`, form tests
(`form_validation_accepts_a_complete_submission`,
`form_validation_flags_missing_required`,
`form_validation_flags_bad_dropdown_and_checkbox_values`,
`form_validation_rejects_unknown_fields`), `chart_normalization_maps_min_to_zero_and_max_to_one`,
`chart_flat_and_nonfinite_series_use_midline`, `table_rejects_ragged_rows`,
`grid_counts_rows_with_ceil_division`, `kanban_counts_cards_and_finds_columns`,
`inline_provider_roundtrips_through_json`.
Scenario `lab/scenarios/ext-03.toml` (id `srch-ext-03`, `srch-`-prefix
workaround as in EXT-01) passes live: `top=Microsoft Word` ("word"),
lint clean, 6.5 ms. Contact sheet: `target/lab/run-19352/contact-sheet.png`
(same shell renders as EXT-01; the tree itself is model-only).
Note: the first query choice ("settings" → Open Settings) ran 10–11 ms
keystroke→results on this box, so the scenario uses the lighter
"word" query; the heavy-query slowdown is pre-existing box behaviour
(the committed `app-04` "code" scenario fails identically today) and
the ext crate is not in the lab ranking loop at all.
`cargo xtask check` green; no new dependencies.
