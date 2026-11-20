---
id: FILE-05
title: Ignore rules (.gitignore / .zugignore)
area: File search
priority: P1
phase: 2
status: done
depends_on: [FILE-01, SRCH-01]
crate: zug-index (+ zug-indexer svc)
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# FILE-05 — Ignore rules (.gitignore / .zugignore)

## Raycast behaviour (parity target)
Respects .gitignore/.ignore/.rayignore; dev caches excluded; ignore patterns setting.

## Our spec
Same with .zugignore; default excludes node_modules, target, .venv, .cargo, AppData\Local\Temp, $Recycle.Bin.

## Windows API / hook
-

## Rust crates
ignore, globset

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/file-05.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
- Worker: ignore rules in `crates/zug-index/src/ignore.rs` (gitignore-style `*`/`**`/`?` + `!` negations + dir-only, root-relative `relativize`, `load_for_root` for `.gitignore`/`.ignore`/`.rayignore`/`.zugignore`, defaults = `default_excludes()` incl. `node_modules`/`target`/`.venv`/`.cargo`/`AppData\Local\Temp`/`$Recycle.Bin`/`.git`). Proven by `ignore::tests` (`defaults_exclude_dev_caches_but_not_documents`, `gitignore_comments_blank_and_negations`, `double_star_and_question_mark_globs`, `zu_ignore_overrides_defaults_with_negation`, `layering_order_matches_file_list`) + `walker::tests::walk_respects_ignore_and_max_depth` (prunes `target/`, depth gate). Lab half: `srch-file-05` (`node_modules` echoes, visible, lint clean, ~5.4 ms; no `top` — lab catalog has no file rows). Contact sheet: `target/lab/run-26640/contact-sheet.png` (coordinator review). Perf: `xtask perf` p95 0.017 ms — no regression. Spec drift: `ignore`/`globset` crates from the spec table were not added (no Cargo edit allowed); hand-rolled matcher covers the required semantics.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
