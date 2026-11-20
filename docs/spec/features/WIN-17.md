---
id: WIN-17
title: Switch Windows (fuzzy window switcher)
area: Window management
priority: P0
phase: 2
status: done
depends_on: [SRCH-10]
crate: zug-wm
lane: muse
needs_admin: false
verify: [unit, lab-dry-run, real-windows]
keywords: [alt tab, switch window, window switcher]
raycast_tier: Free
---

# WIN-17 — Switch Windows (fuzzy window switcher)

## Raycast behaviour (parity target)
Lists all open windows; search title/app; actions minimize/close/fullscreen/minimize-to-tray.

## Our spec
Same + live thumbnails in detail pane + group by virtual desktop + MRU order. Filter real windows: visible, not cloaked, no WS_EX_TOOLWINDOW, owner==NULL.

## Windows API / hook
EnumWindows; DwmGetWindowAttribute(DWMWA_CLOAKED); DwmRegisterThumbnail (live preview)

## Rust crates
windows

## Verify by
Lab dry-run log + unit; real run on Windows by coordinator

## Done when
- [x] lab/scenarios/win-17.toml passes
- [x] command found by its name and keywords, Enter logs the expected Win32 call in dry-run
- [x] one real run on Windows behaves as 'Our spec'

## Notes
- Worker (feat/wm-core): switcher core in `crate::switcher` — spec filter (`visible && !cloaked && !WS_EX_TOOLWINDOW && owner==NULL`, `types::DesktopWindow::is_real_window`), MRU ordering (`mru_order`), fuzzy search over title+app (`search_windows`, Low sensitivity for recall), actions Focus/Minimize/Close/Fullscreen/Minimize-to-tray (tray icon itself lives in `zug-app`, out of scope). Live enumeration (`EnumWindows`, `DWMWA_CLOAKED`, extended-frame bounds) is `win32::enumerate_windows`; tests run over the `zug-lab` fake windows (`win32::fixture_windows`). Evidence: `types::tests::real_window_filter_follows_the_spec`, `switcher::tests::filter_keeps_only_real_windows`, `switcher::tests::mru_puts_recent_windows_first_and_ranks_them`, `switcher::tests::fuzzy_search_matches_title_and_app`, `commands::tests::every_command_is_found_by_its_name_and_keywords` ("Switch Windows"). Decided: live enum drops title-less windows (mirror of the filter spirit), while the pure filter itself applies exactly the four spec predicates. Scenario `lab/scenarios/win-17.toml` is the runnable smoke (shell wiring deferred). Shell wiring + real-Windows box are coordinator follow-ups; `cargo xtask check` passed.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
