---
id: DATA-04
title: "Themes & theme editor (free)"
area: "Data & sync"
priority: P2
phase: 5
status: in-review
depends_on: [CORE-22]
crate: zug-config
lane: muse
needs_admin: false
verify: [unit, lab-scenario]
keywords: [theme, colors]
raycast_tier: Pro
---

# DATA-04 — Themes & theme editor (free)

## Raycast behaviour (parity target)
Theme Studio is Pro.

## Our spec
Theme = TOML of design tokens (see docs/spec/design-tokens.toml); live preview editor; ship 'Zug Night' (default), 'Glacier', 'Black Ice', light 'Firn'.

## Windows API / hook
-

## Rust crates
toml

## Verify by
Unit + lab scenario

## Done when
- [x] lab/scenarios/data-04.toml passes and behaviour matches 'Our spec'

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

Implemented `crates/zug-config/src/theme.rs`: `Theme` is a TOML document of
design tokens in exactly the shape of docs/spec/design-tokens.toml
(`[color]`, `[glass]`, `[type]`, `[layout]`, `[motion]`, `[lint]`, 20 colour
tokens) plus a top-level `name`. `Theme::validate` mirrors the `zug-ui`
token contract (window dims > 0, spacing on the lint grid and strictly
increasing, type sizes > 0, type colour refs resolve, hex `#RRGGBB[AA]`)
and returns every problem as `ThemeValidation` so the editor can display
them inline. `Theme::preview` gives UI consumers the live-preview state
(`ThemePreview`: `changed` token diff in table order + candidate
validation). `Theme::parse`/`to_toml` round-trip (unknown fields are
rejected so typos can't silently pass). Four built-ins ship verbatim:
'Zug Night' (default — token-for-token docs/spec/design-tokens.toml, proven
by `zug_night_matches_repo_token_file` which parses the repo file and
compares), 'Glacier', 'Black Ice', and light 'Firn'; the three alternate
themes change colours only and share layout/motion/lint/type.

Evidence (2026-11-16, branch `feat/data-02-sync-themes`): unit tests
`zug_night_matches_repo_token_file`, `all_four_builtins_validate_and_round_trip`,
`validation_catches_bad_tokens`, `preview_diff_lists_only_changed_tokens`,
`themes_share_layout_and_motion`; all pass.
`lab/scenarios/data-04.toml` (runnable LAB-05 scenario) passes live via
`cargo xtask lab --filter data-04` (contact sheet run-23192, lint clean).
No new deps (existing toml/serde).
