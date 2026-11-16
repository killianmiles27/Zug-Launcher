---
id: EXT-04
title: Root search providers from extensions
area: Extensions
priority: P2
phase: 4
status: in-review
depends_on: [EXT-01, EXT-03]
crate: zug-ext (+ zug-ext-host)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# EXT-04 — Root search providers from extensions

## Raycast behaviour (parity target)
Extensions appear as commands; content mostly inside commands.

## Our spec
Extensions can stream results directly into root search (e.g. GitHub PRs, Notion pages) with their own fuzzy keywords and ranking prior.

## Windows API / hook
-

## Rust crates
-

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/ext-04.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
Worker (muse/muse-ember-1.0:max): `crates/zug-ext/src/search_provider.rs`
shipped. `RootSearchProvider::to_search_items` maps `ExtensionItem`s to
`zug_search::SearchItem`s (id `<provider>:<kebab-title>`, kind Command,
lowercased keywords/aliases, prior clamped to -0.15..=0.10) and
`search`/`search_with` rank through `zug_search::rank`/`rank_with`, so
extension rows blend with apps/commands. `stream()` preserves provider
order; `slug` builds stable ids.
Evidence: `items_map_to_search_items_with_clamped_priors`,
`out_of_range_priors_are_clamped_to_the_search_range`,
`query_matches_a_streamed_item_by_keyword`,
`query_matches_a_streamed_item_by_alias`,
`search_is_scoped_to_the_provider_items`,
`empty_query_lists_the_provider_items` (empty query lists everything
by prior, per the search pipeline), `stream_and_count_preserve_provider_order`,
`slug_handles_punctuation_and_case`.
Scenario `lab/scenarios/ext-04.toml` (id `srch-ext-04`, `srch-`-prefix
workaround as in EXT-01) passes live: `top=Toggle HDR` ("hdr"), lint
clean, 5.8 ms. Contact sheet: `target/lab/run-24556/contact-sheet.png`.
`cargo xtask check` green; no new dependencies.
