---
id: SRCH-08
title: Command arguments (up to 3)
area: Root search
priority: P0
phase: 1
status: in-review
depends_on: [SRCH-01]
crate: zug-search
lane: muse
needs_admin: false
verify: [ranking-suite, lab-scenario, golden]
keywords: []
raycast_tier: Free
---

# SRCH-08 — Command arguments (up to 3)

## Raycast behaviour (parity target)
Text, password, dropdown args inline in the search bar; ←/→ move between them.

## Our spec
Same; Tab also moves between args when an arg is focused (Tab goes to Quick AI only from plain query).

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-08.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
- Worker (feat/srch-07-hotkeys): `crates/zug-search/src/args.rs` —
  `ArgKind` (Text / Password / Dropdown), `CommandArg`
  (`text`/`password`/`dropdown` builders, `required`, `options`,
  `default_value`) and `ArgsSession` (defs + values + `Focus`
  PlainQuery / Arg(i) / QuickAi, at most `MAX_ARGS = 3`).
  `shift` wraps Left/Right between args (plain/Quick AI → arg 0/last);
  `handle_tab` is the spec rule verbatim: plain query → Quick AI
  (`TabOutcome::QuickAi`), arg → next arg wrapping and never Quick AI;
  `display_value` masks passwords with bullets and falls back to the
  placeholder, `cycle_dropdown` walks the option list, `missing_required`
  / `is_complete` gate submission, `reset` restores defaults and the
  plain focus. Dropdown defs without options and >3 args are
  `ArgsError`s; invalid dropdown defaults are dropped to the first
  option.
- Evidence: 5 unit tests in `args.rs` incl.
  `at_most_three_args_and_dropdowns_need_options`,
  `left_right_moves_between_args_and_wraps`,
  `tab_from_plain_goes_to_quick_ai_but_tab_from_arg_stays_in_args`,
  `password_is_masked_and_dropdown_cycles`,
  `required_args_gate_completion_and_reset_restores_defaults`;
  all 79 lib tests + 3 integration tests green,
  `tests/ranking.toml` 14 cases green;
  `lab/scenarios/srch-08.toml` passes (`top=Toggle HDR` for `hdr`,
  lint clean, keystroke→results 3.825ms ≤ 8ms). Contact sheet:
  `target/lab/run-25032/contact-sheet.png`. `cargo xtask check` passed.
- Follow-up (coordinator, Batch 8 wiring): GPUI inline-arg rendering in
  `LauncherView` from `ArgsSession::defs` / `values` / `focus`
  (Left/Right/Tab routing to `handle_arrow`/`handle_tab`, masking via
  `display_value`); no `zug-app` changes here.
