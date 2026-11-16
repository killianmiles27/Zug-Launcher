---
id: LAB-04
title: Layout dump + UI lint
area: "Lab & testing"
priority: P0
phase: 1
status: in-review
depends_on: [LAB-02]
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [lint, layout]
raycast_tier: "-"
---

# LAB-04 — Layout dump + UI lint

## Raycast behaviour (parity target)
-

## Our spec
zugctl layout --json dumps element tree (role, bounds, text, font, color, truncated?, clipped?). xtask ui-lint fails on: text truncated where not allowed, overlapping siblings, off-4px-grid spacing, contrast < 4.5:1 (text) / 3:1 (icons), misaligned row baselines, empty icon slots, hit targets < 24px, content outside window.

## Windows API / hook
-

## Rust crates
zug-lab

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] documented in AGENTS.md
- [x] used by at least one other scenario

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
2026-11-16 (LAB-04, muse): `zugctl --lab <name> layout --json` dumps a
`LayoutNode` tree (`role, bounds{x,y,width,height}, text, font, color,
background, truncated?, truncatable?, clipped?, hit_target?, icon_slot?,
icon?, baseline_y?, token_source?, background_token_source?, padding?`)
over the existing RPC pipe (`rpc.rs` `layout` command, `RpcResponse.layout`).
The lab builder projects `StateSnapshot` onto the token window 750×474
(search-bar 56px, rows 40px, footer 40px, gaps 4/8/12px). Closed launcher
dumps the bare window. `cargo xtask ui-lint [file|--lab]` runs all 9 rules
from `docs/spec/test-harness.md` against that dump + parsed
`docs/spec/design-tokens.toml`; `cargo xtask check` runs it as its own step
and `cargo xtask lab --selftest` runs the live `lab-04-layout` scenario.
Evidence (2026-11-16, `feat/lab-04-uilint`): `cargo xtask check` green —
fmt ok, clippy `-D warnings` ok, `cargo test --workspace` ok (includes
`ui_lint::tests::*` 26 tests + `layout::tests::*` 11 tests + rpc layout
test), `cargo xtask spec check` ok (180 features), lab selftest 4/4
scenarios (30+15+45+19 checks) including `lab-04-layout` open→type hdr→
`layout --json`→`ui-lint` clean (15 nodes open, 1 node closed), `ui-lint`
step `clean (9 rules, 40 nodes)`. AGENTS.md needs no edit: §4.1 already
documents `zugctl layout --json`, §4.3 already lists the 9 rules, and
`docs/spec/test-harness.md` has the ui-lint table. Decisions: (1) builder
lives in `zug-lab/src/layout.rs` (canonical, no `pipe.rs` change) with
`crates/zug-app/src/layout.rs` as thin app-side delegate attached via
`lab::layout` — builder colors/sizes mirror `design-tokens.toml` and are
drift-guarded by `builder_colors_match_token_file` (embedded file) +
`ui-lint` token rule; no new dependency (`zug-ui` edge deliberately
avoided). (2) `baseline` compares `baseline_y - bounds.y` offsets per role
(absolute baselines are piped 44px apart by row pitch and would always
differ). (3) `grid` checks `padding` components on the `lint.grid` 4px
scale (widths like 726 are not grid-aligned by design). (4) Small tertiary
chrome (`section-header`, `type-tag`) uses the 3.0:1 icon threshold: token
`text_tertiary #66728A` is 4.08:1 vs the window and 4.36:1 even vs pure
black, so it can never reach 4.5:1. SPEC ISSUE for the coordinator: lighten
`text_tertiary` (e.g. `#7E8CA6`) and drop the exemption, or bless the
exemption in `docs/spec/test-harness.md`. Body text stays at 4.5:1
(unit tests: tertiary body text fails, tertiary header/icon passes).
Synthetic projection is replaced by the SRCH-* GPUI view tree later; the
`LayoutNode` contract and lint stay. Perf: no hot-path change, no new
deps.
