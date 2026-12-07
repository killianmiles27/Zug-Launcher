---
id: CORE-08
title: Liquid-glass backdrop (dark blue/black)
area: Core shell
priority: P0
phase: 1
status: done
depends_on: [LAB-01]
crate: zug-app
lane: muse+sol-review
needs_admin: false
verify: [lab-scenario, ui-lint, golden]
keywords: [theme, glass, blur]
raycast_tier: Free
---

# CORE-08 — Liquid-glass backdrop (dark blue/black)

## Raycast behaviour (parity target)
Dark translucent window with blur; themes Raycast Dark/Light.

## Our spec
On Windows 11 22H2 and later, DWM supplies a transient acrylic backdrop. The GPU layer specifies the theme tint, a continuous 1 px rounded border, soft outer shadows, subtle noise to reduce banding, and a specular sweep on open. The Windows 10 fallback uses accent-policy acrylic. See `docs/spec/design-tokens.toml`.

## Windows API / hook
DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE=DWMSBT_TRANSIENTWINDOW, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE=ROUND, DWMWA_BORDER_COLOR); DwmExtendFrameIntoClientArea(-1). Win10: SetWindowCompositionAttribute (undocumented).

## Rust crates
windows, gpui (patch Windows platform if needed)

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/core-08.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->
- 2026-12-07: Removed the separate top accent strip at the user's request. The theme border now supplies the full window outline. Dark and light CORE-08 lab scenarios passed layout lint. Before/after pixel comparisons for both idle and query states showed changes only on the former accent row (`target/lab/run-20156` → `run-8908` dark, `run-27544` → `run-27424` light).
- Coordinator design (2026-11-16, for `muse+sol-review`):
  - Win32 DWM backdrop (`crates/zug-platform/src/glass.rs`): `DwmSetWindowAttribute` with `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW`, `DWMWA_USE_IMMERSIVE_DARK_MODE = TRUE`, `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`, `DWMWA_BORDER_COLOR` from `window_tint` / `glass_border`, `DwmExtendFrameIntoClientArea(-1)` (MARGINS {-1,-1,-1,-1}), plus Win10 fallback (`SetWindowCompositionAttribute` `ACCENT_ENABLE_ACRYLICBLURBEHIND` when Win11 attribute unsupported) and full `ZUG_DRY_RUN=1` / lab logging + `applied` tracking.
  - GPUI surface (`crates/zug-app/src/glass.rs`): use `zug_ui::Tokens::get()` (`color.window_tint`, `color.glass_border`, `color.glass_highlight`, `glass.rim_top`, `glass.rim_bottom`, `glass.noise_opacity`, `shadow.window`, `layout.window_radius`) to paint the 1 px top-lit inner rim highlight gradient, navy glass tint, outer shadow/border, and optional subtle noise/specular sweep (`motion.rim_sweep_ms` / `rim_sweep_opacity`, off by default). Do NOT sample desktop pixels; stay deterministic in lab.
- Worker `muse/muse-ember-1.0:max` (2026-11-16, `in-review`, diff to `zug-oracle` by coordinator):
  - `crates/zug-platform/src/glass.rs` new (plus `pub mod glass;` in `lib.rs`): `apply_glass(hwnd, GlassConfig)` + pure `glass_side_effects`/`glass_fallback_side_effect`, `colorref_from_rgb`/`abgr_from_rgba`, const mirrors `DWMWA_*`/`DWMSBT_TRANSIENTWINDOW`/`DWMWCP_ROUND`/`WCA_ACCENT_POLICY`/`ACCENT_ENABLE_ACRYLICBLURBEHIND`/`FULL_FRAME_MARGIN=-1`. Win11 path is 4x `DwmSetWindowAttribute` (backdrop, dark TRUE, corner ROUND, border `COLORREF`) + `DwmExtendFrameIntoClientArea(-1)`; `applied()` records each success, dry-run (`dry_run_enabled`) records the same five `SideEffect`s in `log()` and returns `{AcrylicTransient, suppressed:true, steps:5}`. Win10 fallback runs only when the backdrop call fails: `SetWindowCompositionAttribute` acrylic, resolved at runtime via `LoadLibraryW`/`GetProcAddress` against `user32.dll` (the MSVC `user32.lib` does not export the undocumented entry — static `#[link]` fails LNK2019 — and `DwmExtend*` is hand-declared to avoid needing `Win32_UI_Controls` on `zug-platform`). Dark/corner/border are best-effort on the fallback path; the frame extend is attempted on both and is fatal on failure. Tests: 6 (`zug-platform glass`, incl. `dry_run_logs_the_acrylic_plan_and_suppresses` via the `LAB_SWITCH` hook, colour-order + constant mirrors + plan/fallback strings).
  - `crates/zug-app/src/glass.rs` new + `LauncherView` in `lib.rs` (sole `Render` calls `glass::try_apply_glass()` once then `glass::glass_root()`): tint root `color.window_tint`, border `color.glass_border`, radius `layout.window_radius`, outer shadow `glass.shadow_outer` (`y=24, blur=64`); 1 px top line `color.glass_rim_top` + 180° rim gradient `glass_rim_top → transparent` over `glass.rim_fade_fraction` (40% of 474 px = 189.6 px), 135° sheen `color.glass_sheen` → transparent (`glass.sheen_angle_deg`), noise veil `color.text_primary` at `glass.noise_opacity` (2%), sweep off by default (`rim_sweep_enabled()==false`, `specular_sweep_layer()==None`, durations from `motion.rim_sweep_ms/opacity`). `glass_config()` maps `glass_border #7896DC → COLORREF 0x00DC9678`, `window_tint #060A16B8 → ABGR 0xB8160A06`. `try_apply_glass` finds the `Zug` window via `process_windows`+title (first-window fallback, mirrors `lab::attach_lab_window`) and calls `apply_glass`. Tests: 6 (`zug-app glass`, token mirrors for colours/geometry/shadows/noise+sweep/gradients/config).
  - Token-name mapping (spec text vs `design-tokens.toml`): the task brief's `glass.rim_top`/`rim_bottom`/`glass_highlight`/`shadow.window` are `color.glass_rim_top` / transparent fade end / `color.glass_sheen` / `glass.shadow_outer` in the file; `rim_bottom` is the transparent end of the rim gradient (no token), not a second colour. No new crates, no `Cargo.toml`/`Cargo.lock`/`INDEX.md` changes.
  - Evidence: `cargo xtask lab --filter core-08` PASS (`top="Toggle HDR" row_count=1 visible=true lint=clean (9 rules, 15 nodes) keystroke 0.019 ms ≤ 8`); `lab.log` shows five dry-run entries `DwmSetWindowAttribute hwnd=0x5F0580 … DWMSBT_TRANSIENTWINDOW(3)`, `DWMWA_USE_IMMERSIVE_DARK_MODE TRUE`, `DWMWCP_ROUND(2)`, `DWMWA_BORDER_COLOR 0x00DC9678`, `DwmExtendFrameIntoClientArea margins=-1,-1,-1,-1` plus `applied SetWindowLongPtrW/SetWindowPos`; `cargo xtask check` green (fmt/clippy/test/spec/perf-smoke/lab-selftest/ui-lint 40 nodes); perf smoke `hotkey 0.053 ms ≤ 16`, `keystroke 0.011 ms ≤ 8` (baseline `0.077`/`0.015`, cold-start/RAM over budget in debug smoke both before and after — no regression). Contact sheet `target/lab/run-4836/contact-sheet.png` (2 tiles, `glass-idle`/`glass-hdr`): both tiles read as solid dark navy — the D3D backbuffer is premultiplied-transparent on this machine (pre-existing, `lab-05-smoke` PNGs are identically transparent on `main`), so the sheet shows the dark canvas and the 1 px rim/sheen are not visible in capture; the live desktop window shows tint+rim, and the coordinator should eyeball one real run outside lab before `done`.
- Worker oracle-fix pass (`muse/muse-ember-1.0:max`, 2026-11-16, `in-review`):
  1. `ACCENT_ENABLE_ACRYLICBLURBEHIND` corrected `3 → 4` (`3` is `ACCENT_ENABLE_BLURBEHIND`), constants + fallback-string tests updated to `4`.
  2. `apply_glass_windows` now reads the `DwmSetWindowAttribute` HRESULT via `err.code().0 as u32` (no `GetLastError()`), gates the Win10 fallback on `is_unsupported_backdrop_error` (`E_INVALIDARG 0x80070057` / `ERROR_NOT_SUPPORTED 0x80070032` via `E_INVALIDARG_HRESULT`/`ERROR_NOT_SUPPORTED_HRESULT`), and returns `GlassError::Win32 { DwmSetWindowAttribute, win32_code }` for any other HRESULT (fallback also surfaces the backdrop code). Unit-tested via `is_unsupported_backdrop_error` (`E_FAIL`/`ERROR_INVALID_HANDLE`/`S_OK` do not fall back).
  3. `SetWindowCompositionAttribute` is cached in `static SET_WCA: OnceLock<Option<SetComposition>>` (`cached_set_wca`), resolving `user32.dll` once per process (`GetModuleHandleW` first, `LoadLibraryW` fallback); `LauncherView` gained `glass_attempted` + public `find_glass_window()` so it retries only while no HWND exists and latches once an HWND was present (success or failure) instead of spinning DWM/WCA calls every frame. Tests: `no_glass_window_headlessly`, `launcher_starts_without...` asserts `!attempted`.
  4. Bare `px(1.0)`/`.border_1()` replaced with `glass::hairline_thickness()` = `layout.spacing[0] / lint.grid` (`1.0` at 100% today) used by both the top-rim height `.h(px(hairline_thickness()))` and the root `.border(px(hairline_thickness()))`. Test: `hairline_is_token_derived_not_a_bare_literal`.
  - Evidence after fixes: `cargo xtask check` PASS (fmt/clippy/test/spec/perf-smoke/lab-selftest/ui-lint 40 nodes, `xtask check passed`); `cargo xtask lab --filter core-08` PASS (`run-352`, `top Toggle HDR row_count=1 lint clean 15 nodes keystroke 0.016 ms`), `target/lab/run-352/contact-sheet.png`.
- Coordinator review & closeout (`2026-11-16`, `done`):
  - `zug-oracle` (`gpt-6.1-sol`) re-review verdict: `APPROVE` (all 4 fixes verified).
  - Fixed root cause of `[0,0,0,0]` GPUI capture frames in `crates/zug-app/src/lab.rs` (placed lab window via `cx.spawn` outside `&mut App` borrow so `WM_SIZE` -> `bounds_changed` updates `viewport_size` to `750x474`); re-ran `cargo xtask lab --filter core-08` (`target/lab/run-10336/contact-sheet.png`) and visually verified the navy tint (`window_tint`), 1 px top rim (`glass_rim_top`), diagonal sheen (`glass_sheen`), rounded corners, and hairline border (`glass_border`).
  - `cargo xtask check` passed on `main` post-merge (`lab-selftest` 169 checks, `ui-lint` 40 nodes clean).
