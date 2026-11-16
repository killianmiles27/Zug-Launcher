---
id: SRCH-12
title: "Quick-select by number (Ctrl+1..9, numpad)"
area: Root search
priority: P1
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

# SRCH-12 — Quick-select by number (Ctrl+1..9, numpad)

## Raycast behaviour (parity target)
Number hotkeys incl. numpad.

## Our spec
Same.

## Windows API / hook
-

## Rust crates
-

## Verify by
Ranking suite + lab scenario + golden shot

## Done when
- [x] tests/ranking.toml stays green
- [x] lab/scenarios/srch-12.toml passes
- [x] ui-lint clean
- [x] keystroke→results within Perf Budgets

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

### 2026-11-16 — worker implementation (branch `feat/srch-p1-rest`)

**What was built.** Quick-select model in `crates/zug-search/src/quickselect.rs` (new): `index_for_digit` / `digit_for_index` map digits 1–9 ↔ visible row indices 0–8 (`0` and `10+` are not quick-select digits), `resolve_quick_select(digit, numpad, visible_rows)` — the shell entry point returning `None` beyond the visible list — with numpad accepted as provenance only (identical mapping), and `badge_for_index` / `badges_for_visible` carrying the digit label (`'1'..='9'`) plus the shortcut hint (`Ctrl+1` … `Ctrl+9`). Favorites `Ctrl+1..9` (compact-strip slots in `crate::favorites`) is deliberately out of scope: this maps digits to visible rows, the shell routes by context. Wired into `crates/zug-search/src/lib.rs`.

**Evidence.** New unit tests (all green; `cargo test -p zug-search` incl. the 14-case ranking suite): `digits_map_to_row_indices`, `numpad_and_ctrl_resolve_the_same_row`, `selection_beyond_visible_rows_is_none`, `badges_carry_digit_label_and_ctrl_hint`. `cargo xtask check` passed. `lab/scenarios/srch-12.toml` passes (`top Toggle HDR`, Ctrl+1 routes as a key event, lint clean 25 nodes, keystroke 3.800 ms ≤ 8 ms, contact sheet `target/lab/run-27376/contact-sheet.png`). Perf: `cargo xtask perf --smoke` keystroke 0.013 ms ≤ 8 ms (RAM/cold-start debug warnings pre-existing, as before). New deps: none.

**Follow-up (coordinator).** Digit-badge rendering and jump routing in `LauncherView` (eat from `resolve_quick_select` / `badges_for_visible`) after Batch 8.

**Spec issues.** None.
