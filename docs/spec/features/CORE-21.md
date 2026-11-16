---
id: CORE-21
title: "Toasts & HUD"
area: Core shell
priority: P0
phase: 1
status: in-review
depends_on: [CORE-03]
crate: zug-app
lane: muse
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: []
raycast_tier: Free
---

# CORE-21 — Toasts & HUD

## Raycast behaviour (parity target)
Toasts (with progress/pending) and HUDs, dismissable.

## Our spec
In-window toasts at bottom bar (like Raycast footer) + floating HUD pill near bottom-center when window is closed (e.g. 'Copied to clipboard').

## Windows API / hook
Layered topmost no-activate window (WS_EX_NOACTIVATE|WS_EX_TOPMOST|WS_EX_TRANSPARENT)

## Rust crates
gpui

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-21.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

- **Worker (muse) 2026-11-16:** implemented `zug-platform/src/hud.rs`
  (HUD descriptor + bottom-center geometry + dry-run show/hide/destroy) and
  `zug-app/src/hud.rs` (toast manager + pill model + GPUI components),
  plus `lab/scenarios/core-21.toml`. `lib.rs` untouched by design:
  coordinator wires `footer_toast` into the footer and `HudPill` via
  `zug_platform::hud` after merge.

Evidence:

- `cargo xtask lab --filter core-21` → PASS (`target/lab/run-20452/`): all
  asserts ok (`top=Toggle HDR`, `row_count=1`, `query=hdr`,
  `visible=false`, `event=action/toggle-hdr`), `ui-lint: clean (9 rules,
  1 nodes)` on both shots, `keystroke_to_results_ms=0.028` vs budget 8
  (no Perf Budget regression; HUD adds no per-keystroke work).
- `cargo xtask check` → PASSED (fmt, clippy `-D warnings`, `cargo test
  --workspace`, spec check, perf smoke, lab selftest, ui-lint; last 15
  lines in the worker report).
- Contact sheet `target/lab/run-20452/contact-sheet.png` (tile 1: open
  window with footer toast `Launched: Toggle HDR` + `↵ | Actions Ctrl K`;
  tile 2: bare navy-black glass after close), reviewed against
  `docs/spec/design-tokens.toml`.
- Platform unit tests (11): `WS_EX_*` bit patterns, `MonitorArea`
  bottom-center geometry (primary, secondary ±, taskbar edge, oversized
  pin), descriptor/ex-style, exact dry-run call evidence for show/hide/
  destroy (log populated, `applied()` empty), null-handle refusal.
- App unit + headless tests (11): kind→token colour mapping (exact
  `0x3DDC97FF`/`0xFF5C6CFF`/`0xFFB547FF` literals), `ToastManager`
  sequential ids, `>=`-deadline expiry, `dismiss` refuses non-dismissable,
  ttl/deadline arithmetic, clamped progress, `FakeClock`-driven expiry and
  spinner phase (never wall time), pill size `375x40` from
  `window_width/2` x `row_height`, headless `TestAppContext` windows for
  `hud_pill`/`footer_toast`.

Decisions:

- `HudCall`/`HudMode` mirrors `LifecycleCall` in `window_lifecycle.rs`
  (dry-run via `skip_if_dry_run`, real run via `applied()`); `MonitorArea`
  is the pure geometry sibling of `monitor::WorkArea` (no Win32 on this
  host in tests); docked HUD pill sized from tokens, not constants.
- Toast deadlines are caller-fed virtual ms (`FakeClock::elapsed_ms` in
  lab); `ToastManager::tick(now_ms)` removes + returns expired so expiry
  is observable; no timers/threads in the hot path.
- Scenario uses `sleep_ms` before shots (same fix as `srch-01`): the
  first `shot` otherwise captures the initial bare frame because the
  presented frame lags the RPCs.
- Follow-up (coordinator): wire `footer_toast` + `ToastManager` into
  `crates/zug-app/src/lib.rs` footer/`LauncherView`, and drive the
  floating pill with `zug_platform::hud::show_hud/hide_hud/destroy_hud`;
  bless goldens if the new look is approved.
