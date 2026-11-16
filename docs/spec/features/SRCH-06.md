---
id: SRCH-06
title: Aliases
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: [alias, nickname]
raycast_tier: Free
---

# SRCH-06 — Aliases

## Raycast behaviour (parity target)
Assign alias; exact alias wins; alias shown as tag; alias+space focuses first argument.

## Our spec
Same; multiple aliases per item; aliases also usable inside extensions' lists.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-06.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-04-actions): `crates/zug-search/src/aliases.rs` —
  `AliasManager` (multiple aliases per item, one owner per alias, normalized
  lookup via `matching::normalize`); `apply_alias_manager`/
  `with_manager_aliases` stamp manager aliases onto `SearchItem::aliases`
  (deduped vs catalog aliases) so existing Tier 0 in `rank.rs` picks them up
  with no ranker change; `matched_alias`/`alias_tag` for the row tag;
  `alias_invocation` → `AliasInvocation` for the `alias␣` → focus-argument-1
  signal (longest-prefix, multi-word, verbatim argument). Decisions:
  *last assignment wins* on alias collision (previous owner loses it — an alias
  can never be ambiguous for Tier 0); prefix/typo hits show no tag (tag promises
  an exact alias, like Raycast); `alias` alone (no space) stays plain Tier 0 search.
- Evidence: 8 unit tests in `aliases.rs` incl. `tier_zero_exact_manager_alias_beats_exact_title`
  (alias beats exact title) and `alias_space_focuses_argument_one`; all 58 lib tests
  + 3 integration tests green, `tests/ranking.toml` 14 cases green;
  `lab/scenarios/srch-06.toml` passes (`top=Visual Studio Code` for `vsc`, lint clean,
  keystroke→results 5.576ms ≤ 8ms). Contact sheet:
  `target/lab/run-7836/contact-sheet.png`. `cargo xtask check` passed.
- Follow-up (coordinator, Batch 8 wiring): render the alias tag from
  `matched_alias` and focus argument 1 from `alias_invocation` in `LauncherView`;
  persist via `AliasManager::all`/`from_pairs` (sorted pairs, last write wins).
  No `zug-config` changes here.
- 2026-11-16 shell-wire worker (feat/shell-wire): the alias tag is wired.
  `search::alias_badge` = `matched_alias` over the catalog item, and
  `result_title` renders the badge chip (display alias as typed, e.g.
  `VSC`) after the title on exact whole-query alias hits only
  (`vsc-query.png`, `target/lab/run-4472/`; verified against
  `docs/reference/raycast-01.png` row rhythm). Argument-focus
  (`alias_invocation` → focus arg 1) renders with the input field,
  still a follow-up.
