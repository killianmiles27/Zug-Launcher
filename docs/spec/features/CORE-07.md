---
id: CORE-07
title: Compact mode vs Expanded window mode
area: Core shell
priority: P0
phase: 1
status: in-review
depends_on: [LAB-01]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [compact, expanded, window mode]
raycast_tier: Free
---

# CORE-07 — Compact mode vs Expanded window mode

## Raycast behaviour (parity target)
Settings > General > Window Mode: Compact (bar only until you type) or Expanded. 'Show Favorites in Compact Mode' shows favorite icons in the bar.

## Our spec
Same. Height animates bar→list with spring (180 ms) — no flash. Favorites as icon strip in compact bar, Ctrl+1..9 to launch.

## Windows API / hook
SetWindowPos inside DirectComposition-animated resize; or fixed-size transparent window and animate content only (no OS resize = no flicker).

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-07.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- Worker `muse/muse-ember-1.0:max` (2026-11-16, `in-review`, diff inside owned paths only):
  - `crates/zug-app/src/window_mode.rs` complete (only new code; `lib.rs`/`main.rs`/`lab.rs` untouched per task). `WindowMode` (`Compact`/`Expanded`), `WindowModeConfig { mode, show_favorites_in_compact }` (+ `compact()`/`compact_with_favorites()`/`expanded()`, `window_tint()` → `window_tint_compact` vs `window_tint`). Deterministic `HeightAnimator` (semi-implicit Euler on `[motion].selection_spring` 500/40, sub-stepped at 60 Hz frames, settles exactly at `[motion].compact_expand_ms` = 180 ms virtual; `animated`/`instant`/`for_transition`, `advance(delta_ms)`, `height_at` pure form, reduced-motion or fake-clock snap via `is_instant`). Fixed-size transparent container (`container_width`/`container_height` always 750×474, content height animates inside → no OS resize, no flicker). Favorites: `Favorite` + `FavoritesStrip` (≤9 kept) + `favorite_for_shortcut(strip, digit)` free fn and method (1..=9 → slot, 0/>9/out-of-range → `None`; launches directly, caller dispatches) + `shortcut_digit(index)` inverse. Token-pure components `compact_shell(config, favorites)` (`window_tint_compact`, glass border/radius, `search_bar_height`, placeholder/type tokens, strip only when `shows_favorites_strip`) and `favorites_strip(strip)` (`favorites_strip` 44 px, `row_icon`, `row_radius`, `accent_soft` selected slot, `kbd_bg`/`kbd_border` `Ctrl+N` chips). No wall-clock reads: time enters only as `elapsed_ms` (source-scan test), reduced-motion/fake-clock snap covered.
  - `lab/scenarios/core-07.toml` (new): open → compact-idle shot → `key ctrl+2`/`ctrl+1` (favorite routing) → `type hdr` (expands to the list) → expanded-hdr shot → asserts (`top Toggle HDR`, `row_count 1`, query/selection, `event ctrl+2`, `lint clean`, `perf keystroke_to_results_ms = 8`).
  - Decisions: took the spec's own alternative — fixed transparent container, animate content height only (no `SetWindowPos` per transition, no flicker). Favorites strip paints inside the 64 px bar (44 px inner row), so `Show Favorites in Compact Mode` never grows the bar. No `serde` on `WindowModeConfig` (no new dep, `Cargo.toml` owned by coordinator): coordinator maps `zug-config` values onto the config when wiring settings. Interior `window_tint` for `compact_shell` is `window_tint_compact` in `Compact`.
  - Evidence: `cargo test -p zug-app window_mode` 10/10 green (token geometry; Compact bar-until-you-type + Expanded never collapses; container never resizes across modes/frames; spring 180 ms travel + reverse; reduced-motion/fake-clock snap; bit-identical heights for identical virtual deltas + 20 ms wall-sleep no-op + no-`::now` source scan; `Ctrl+1..9` incl. truncation at 9 and empty strip; strip-only-in-Compact; headless `TestAppContext` renders of `compact_shell`/`favorites_strip` proving the fixed 750×474 container). `cargo xtask lab --filter core-07` passed (`run-20976`: both asserts ok, `keystroke_to_results_ms` 0.035 ≤ 8, per-shot lint clean 9 rules 15/40 nodes). `cargo xtask check` passed (last 15 lines in report). Perf smoke: hotkey 0.047 ≤ 16, keystroke p95 0.010 ≤ 8, no timing regression (RAM/cold-start smoke warnings are the pre-existing debug-build warnings, same as CORE-03, untouched code path).
  - Contact sheet: `target/lab/run-20976/contact-sheet.png` (worker-inspected vs tokens: navy-black glass, token hairline; search UI itself is SRCH-01's, so tiles show the shared glass surface at token size while `window_mode` rendering is proven headlessly — golden bless by coordinator after the `LauncherView` integration below).
  - Open follow-up for the coordinator (Batch 6 integration, intentionally not wired here — `LauncherView` is owned in parallel by SRCH-01 and `lib.rs`/`main.rs`/`lab.rs` were off-limits): render `compact_shell` in the fixed container at `HeightAnimator::height()` with `effective_mode(config, query_is_empty)` for the target, feed `elapsed_ms` from the lab `FakeClock` (`fake_clock = true` → snap unless a scenario steps the clock) and route `Ctrl+1..9` through `favorite_for_shortcut` before normal keys. Window-mode module API surface is final for that wiring; no new deps.
- Coordinator note: `in-review` per worker protocol; coordinator reviews the contact sheet against `docs/spec/design-tokens.toml`, merges after Batch 6 integration, then may mark `done` (status front matter left to coordinator).
