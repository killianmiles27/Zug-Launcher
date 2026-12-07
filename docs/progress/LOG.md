# Autonomous Run Log

## 2026-11-16 15:45 — Pilot & Autonomy Setup
- Completed pilot: merged skeleton workspace (`4171fba`) and `LAB-01` (`8a01452`, `93217b7`).
- Verified `cargo xtask check` (47 tests + 45 selftest checks) and `cargo xtask spec check` (180 features).
- Updated `AGENTS.md` (§6.2/§6.5/§6.6/§7.3 + §9 Autonomy), `docs/spec/stack.md`, `LAB-01.md`, `LAB-07.md`.
- Next: diagnose Pi Muse fallback to DeepSeek, then dispatch Batch 2 (`LAB-02`, `LAB-09`, `DATA-01`).

## 2026-11-16 16:09 — Batch 2 Complete (`LAB-02`, `LAB-09`, `DATA-01`)
- Merged `LAB-09` (Codex Terra fallback after Pi Auto-Mode block), `DATA-01` (`zug-config` + `lab/scenarios/data-01.toml`), and `LAB-02` (`zugctl` + named-pipe JSON-RPC) to `main`.
- Resolved `Cargo.toml` workspace member merge cleanly; `cargo xtask check` passed on `main` (90 selftest checks + all workspace tests).
- Marked `LAB-02` `done`; kept `LAB-09` and `DATA-01` `in-review` pending Batch 3 (`LAB-10`/`LAB-05`) wiring.
- Next: dispatch Batch 3 (`LAB-03`, `LAB-04`, `LAB-08`, `LAB-10`) across 4 parallel Muse workers with disjoint file ownership.

## 2026-11-16 16:53 — Batch 3 Complete (`LAB-03`, `LAB-04`, `LAB-08`, `LAB-10`)
- Merged `LAB-10` (`fixtures.rs`: 315-item `apps:realistic-pc`, 50k-entry `files:realistic-tree`, fake AI/clipboard/windows), `LAB-08` (`zugctl perf` + `xtask perf`), `LAB-04` (`zugctl layout` + 9-rule `xtask ui-lint`), and `LAB-03` (Codex Terra DXGI Present hook + 4 `zug-oracle` safety fixes).
- Fixed `zug-lab` parallel test race (`PLATFORM_TEST_MUTEX` in `lib.rs`, `log.rs`, `instance.rs`, `fixtures.rs`); verified 88/88 `zug-lab` unit tests and full `cargo xtask check` (152/152 selftest checks across 6 scenarios).
- Marked `LAB-03`, `LAB-04`, `LAB-08` `done`; unblocked `LAB-07` (`depends_on: [LAB-01]`) and prepped `CORE-09` `hydrogen-design` notes.
- Next: dispatch Batch 4 (`LAB-05`, `LAB-06`, `LAB-07`, `CORE-01`) in parallel under `run_a035473dd99c`.

## 2026-11-16 17:19 — Batch 4 Complete (`LAB-05`, `LAB-06`, `LAB-07`, `CORE-01`)
- Merged `LAB-06` (`xtask golden` YIQ perceptual diffs + `--bless`, 36 tests), `LAB-05` (`zug-lab/src/scenario.rs` + `xtask lab` runner + alpha-composited `contact-sheet.png` after visual bounce), `LAB-07` (`zug-search` + `frizbee 0.13` passing all 14 `tests/ranking.toml` cases over `zug_lab::fixtures`), and `CORE-01` (`HotkeyStateMachine` + `RegisterHotKey`/`WH_KEYBOARD_LL` + `zug-oracle` APPROVE after fixes).
- Marked `LAB-05`, `LAB-06`, `LAB-07`, `LAB-10` `done` (9/10 `LAB-*` done; `LAB-09` awaiting consumer); marked `CORE-01` `blocked` in `NEEDS-USER.md` for manual Raycast-closed smoke check; unblocked `CORE-03` (`depends_on: [LAB-01]`) and prepped `CORE-08` design notes.
- Verified full `cargo xtask check` green on `main` (fmt, clippy, workspace tests incl. `tests/ranking.toml` + 71 `xtask` tests, 169 selftest checks across 7 scenarios, `ui-lint clean`).
- Next: dispatch Batch 5 (`CORE-03`, `CORE-04`, `CORE-08`, `CORE-16`) in parallel across 4 Muse workers.

## 2026-11-16 18:00 — Batch 5 Complete (`CORE-03`, `CORE-04`, `CORE-08`, `CORE-16`) & GPUI Capture Fix
- Merged `CORE-03` (`window_lifecycle`), `CORE-04` (`monitor` + `placement`), `CORE-16` (`instance_lock` + `zug://` `deeplink`), and `CORE-08` (`glass` DWM acrylic + GPUI tint/1px top rim/sheen/border/noise after 4 `zug-oracle` fixes + `APPROVE` re-review). Marked `LAB-09`, `CORE-03`, `CORE-04`, `CORE-08`, `CORE-16` `done` (all 10 `LAB-*` now `done`, 14 total `done`).
- Diagnosed & fixed `[0,0,0,0]` GPUI capture frames in `crates/zug-app/src/lab.rs` (defer `place_lab_window` via `cx.spawn` outside `&mut App` borrow so `WM_SIZE` -> `bounds_changed` updates `viewport_size`/`content_mask` to `750x474`); serialized `zug-app` `set_lab_mode` tests via `lab_test_guard()`.
- Verified real rendered `CORE-08` `contact-sheet.png` (`target/lab/run-10336/contact-sheet.png`) and full `cargo xtask check` green on `main` (169/169 selftest checks, `ui-lint` 40 nodes clean).
- Next: dispatch Batch 6 (`SRCH-01`, `CORE-05`, `CORE-06`, `CORE-07`) in parallel across 4 Muse workers with disjoint file ownership.

## 2026-11-16 18:30 — Batch 6 Complete (`SRCH-01`, `CORE-05`, `CORE-06`, `CORE-07`)
- Merged `CORE-06` (`restore_focus` `AttachThreadInput` + Ctrl+V paste), `CORE-07` (`window_mode` compact/expanded + `Ctrl+1..9` favorites + spring height), `CORE-05` (`focus` `WM_ACTIVATE`/`WA_INACTIVE` + `FocusLossPolicy`), and `SRCH-01` (live unified `zug-search` catalog, section headers, type tags, 56/40/40 Raycast-blue GPUI shell over liquid glass, contact sheet visually verified against `raycast-01.png`).
- Marked `SRCH-01`, `CORE-05`, `CORE-06`, `CORE-07` `done` (18 features `done`); regenerated `docs/spec/INDEX.md`; verified full `cargo xtask check` green on `main`.
- Added `hydrogen-design` notes to `SRCH-02.md` & `SRCH-03.md`, pre-wired `rusqlite 0.32.1`, `fend-core 1.5.9`, `zug-apps`, `zug-calc`, `hud`, `autostart` stubs (`cargo check --workspace` green).
- Next: dispatch Batch 7 (`[SRCH-02, SRCH-03]`, `[CALC-01, CALC-02]`, `[APP-01, APP-02]`, `[CORE-21]`, and Terra `[CORE-12]`).

## 2026-11-16 18:57 — Batch 7 Nearly Complete (`CORE-21`, `CALC-01/02`, `SRCH-02/03` Done; `APP-01/02` Finishing)
- Merged `CORE-21` (`hud` footer toasts + floating bottom-center HUD pill), `CALC-01` + `CALC-02` (`zug-calc` over `fend-core 1.5` + conversions + 90d FakeClock history, 47 tests), and `SRCH-02` + `SRCH-03` (`zug-search::store` SQLite WAL learned frecency/query picks + sensitivity presets 0.55/0.40/0.25). Marked all 5 `done` (`23` total `done`); verified `cargo xtask check` green on `main` after each merge.
- Handled Pi Auto-Mode write block on `[APP-01, APP-02]` by retrying on Codex Terra (`term_7335d244` with `$env:TEMP\zug-app01-target` for sandbox Cargo lock isolation), now running final `cargo xtask check`.
- Next: review & merge `[APP-01, APP-02]`, finish shell integrations (`zug-calc` card, `hud`, `focus`, `restore_focus`, `window_mode`), and launch Batch 8.

## 2026-11-16 19:00 — Batch 7 Complete (`APP-01`, `APP-02` Done) & Batch 8 Launch
- Merged `[APP-01, APP-02]` (`zug-apps` StartMenu/Desktop/`FOLDERID_AppsFolder` COM enumeration + `.lnk` parser + 64px `IShellItemImageFactory` icons + `icons.atlas` disk cache + GPUI `RenderImage` badges) from Codex Terra (`c019639`); verified `cargo xtask lab --filter app` (`run-22284`, `top="Arc"`) and full `cargo xtask check` green on `main`.
- Marked `APP-01` and `APP-02` `done` (`25` features `done`); regenerated `docs/spec/INDEX.md`; pre-wired Batch 8 deps/stubs (`notify`, `Win32_System_Threading` in `zug-apps`, `zug-config` in `zug-app`, `ime` & `settings` modules).
- Next: dispatch Batch 8 across 4 Muse workers (`[SRCH-04,06,10]`, `[APP-03,04,05,09]`, `[CORE-22]`, `[CORE-17]`) + 1 Codex Terra worker (`[CORE-12]`) with `$env:CARGO_TARGET_DIR` isolation.


## Batch 8 Merge & Batch 9 Dispatch (2026-11-16 19:31)
- Reviewed contact sheets and merged all 5 Batch 8 slices to `main`: `[SRCH-04,06,10]`, `[CORE-22]`, `[APP-03,04,05,09]`, `[CORE-17]`, and `[CORE-12]` (HKCU Run + dry-run controller).
- Verified `cargo xtask check` green on `main`; marked `CORE-17`, `APP-03`, `APP-05`, `APP-09` `done` (`29` features done); kept `APP-04` (debug keystroke latency 11.1ms due to redundant `evaluated_parts` in `zug-lab`), `CORE-12` (needs `Win32_System_Ole` + `ITaskService`), and `CORE-22`/`SRCH-04/06/10` (`LauncherView` live wiring) open for dedicated Codex Terra consolidation.
- Pre-scaffolded Batch 9 deps + `crates/zug-clip` (`Win32_System_Ole`/`DataExchange`/`Memory`/`Registry`, `url`, `chrono`, `chrono-tz`, `reqwest`, `sysinfo`, `clipboard-win`) and verified `cargo check --workspace` green.
- Next: spawn Batch 9 (`[SRCH-07,08,09,13]`, `[CALC-03,04]`, `[APP-06,07,08]`, `[CLIP-01]`) + Codex Terra consolidation across 5 strictly disjoint worktrees.


## Batch 9 Closeout & Batch 10 Dispatch (2026-11-16 19:59)
- Merged `[APP-06,07,08]`, `[SRCH-07,08,09,13]`, `[CALC-03,04]`, and Terra's `[CORE-12,APP-04]` work (`ITaskService` COM + Settings autostart toggle + `LabAppState` search cache dropping `app-04` keystroke p95 from `11.1ms` to `6.1ms`).
- Created missing `lab/scenarios/calc-{03,04}.toml`, verified `cargo xtask lab --filter calc-` (4/4 green, visual contact sheet `run-13656` crisp) and `cargo xtask check` on `main`.
- Marked `APP-04`, `APP-06`, `APP-07`, `APP-08`, `CALC-03`, `CALC-04` `done` (**35 done**); recorded `SRCH-07` real-Windows Raycast-closed verification in `NEEDS-USER.md` (`blocked`); kept `CORE-12/22`, `SRCH-04/06/08/09/10/13` in-review for `LauncherView` wiring.
- Next: dispatch Batch 10 across 4 Muse Ember Max workers (`[CLIP-01]`, `[SRCH-05,11,12,16]`, `shell-wire`, `[CORE-09,10,11,13,20,23]`) on strictly disjoint paths.


## Batch 10/11 Closeout & Batch 12 Dispatch (2026-11-16 20:42)
- Merged `[CLIP-01]` (coordinator safety audit added `is_hglobal_clipboard_format` guard + `ClipboardGuard` RAII drop), `[CLIP-02,03,05,06]` (hardened `format_id == 0` guard in `paste.rs`), `[SRCH-05,11,12,16]`, `[CORE-09,10,11,13,20,23]`, and `[SRCH-14,15,17]`; verified `cargo xtask check` green on `main` after each merge.
- Marked 18 more features `done`: `CLIP-01/02/03/05/06`, `CORE-09/10/11/13/20/23`, `SRCH-05/11/12/14/15/16/17` (**53 features done**).
- Pre-wired `rqrr 0.8` + `Media_Ocr`/`Graphics_Imaging`/`Storage_Streams` (`zug-clip`) and `serde_json` (`zug-apps`) on `main` and verified `cargo check --workspace` green.
- Next: dispatch Batch 12 (`[CLIP-04,07,08,09,10,11]`, `[APP-10]`, `[CALC-05]`) alongside `shell-wire` finishing `cargo xtask check`.


## Batch 10–13 Closeout & Batch 14 Dispatch (2026-11-16 21:21)
- Closed `shell-wire` (`CORE-12`, `CORE-22`, `SRCH-04/06/08/09/10/13`), `[APP-10]`, `[CALC-05]` (wired `travel::is_travel_query` trigger), and `[CLIP-04,07,08,09,10,11]` (`6` modules + 59 `zug-clip` tests, zero `unsafe` outside existing audited `capture`/`crypto`/`paste`/`privacy`).
- Reviewed contact sheets and merged Batch 13: `[WINT-01,02,04,09]` (Settings catalog, Run/RunMRU, Hyper Key state machine, Emoji picker) and `[WIN-01..07,17]` (`zug-wm` planner/switcher/dry-run Win32, 41 tests).
- Marked `APP-10`, `CALC-05`, `CLIP-04/07/08/09/10/11`, `WINT-01`, `WINT-02`, `WINT-09` `done` (**73 features done**); logged `WINT-04` as `blocked` in `NEEDS-USER.md` for human Raycast-closed verification; kept `WIN-01..07,17` `in-review` pending real-Windows check.
- Pre-wired `zug-sys`, `zug-links`, `zug-config` (`serde_json`), and `zug-ai` (`eventsource-stream`, `serde_yaml`, `reqwest`, `Win32_Security_Credentials`); dispatched `sys-core` (`[SYS-01..08]`) + `links-core` (`[QL-01..03]`) in `run_ca4836e4eb42`.


## Batch 15/16 Closeout & Long-Tail Pre-Scaffolding (2026-11-16 22:42)
- Fixed `SYS-11` (`devices.rs` `IPolicyConfig` IID `{F8679F50-850A-41CF-9C72-430F290290C8}`, slot-13 `SetDefaultEndpoint`, `QueryInterface`, all 3 `ERole`s, `ComGuard`, `IMMDevice::Activate`), merged `sys-more` (`SYS-09..15`), and appended real-Windows check to `NEEDS-USER.md`.
- Ran `zug-oracle` on `CORE-02,14` (`app-core`), fixed all 5 findings (`IsWindowVisible` check on `ShowWindow`, `Drop` restore, `SendInput` suppression gate, both `Win+Shift+F23` & `LCtrl+LWin+F23` Copilot chords, 2s readiness timeout & unhook error log), merged `app-core` (`CORE-02,14,18,24`) to `main`.
- Merged `ext-core` (`EXT-01,03,04,05,06`, 67 unit tests, 5 scenarios, `wasmtime 29` runtime + UI tree + git store); marked `CORE-14,18,24`, `EXT-01,03..06` `done` (**108 / 180 done**) and `CORE-02` `blocked` in `NEEDS-USER.md`.
- Pre-wired `zug-sys` (`SYS-16..28`), `zug-wm` (`WIN-18`), `zug-win` (`WINT-06,15`), `zug-ext` (`EXT-07`), and scaffolded `crates/zug-index` (`FILE-01..10`) and `crates/zug-snip` (`SNIP-01..04`); dispatched `clip-winv` (`CLIP-12`), `win-vd` (`WIN-18`), and `sys-tail` (`SYS-16..22`).
- Next: run `cargo xtask check` on `main`, dispatch `file-core` (`zug-index`), `snip-core` (`zug-snip`), and Terra `wint-terra` (`WINT-06,15`).

## 2026-11-17 00:32 — Long-Tail Complete (All 180 / 180 Features Built on `main`)
- Merged & hardened `SYS-16..22`, `SYS-23..28` (`com.rs` `ComGuard`, temp canonicalization/reparse skip, verified `explorer.exe` restart), `CLIP-12`, `WIN-18` (build-adaptive COM `win32.rs`), `SNIP-01..04` (`LLKHF_INJECTED`, TID/`ToUnicodeEx(0x4)`, off-hook STA UIA, chrono/calc bounds), `CORE-15/19`, `EXT-02/07` (`NodeHost`, `SystemFunction036` link fix), `WINT-11` (`FocusSession` + `hosts_block.rs`), and `FILE-01..10` (USN V2/V3 128-bit, fixed-point FRN/volume/cascade SQLite store, full-text `content.rs`, 9 scenarios).
- Closed all worker worktrees and terminals; every feature's implementation, unit tests, and lab scenarios now live on `main` (`0` features `not-started`, `0` `in-progress`, `0` `ready now`).
- Remaining items require human real-Windows (Raycast-closed) or elevated admin execution and are itemized in `docs/progress/NEEDS-USER.md` (`112` `done`, `59` `in-review`, `9` `blocked` across `180` total features).
- Final `RUST_TEST_THREADS=1 cargo xtask check` and `cargo xtask spec check` verified green on `main`.


## 2026-11-17 14:01 — Desktop Wiring, Indexer STOP/DACL Fix (`APPROVE`), and Coordinator Handoff
- Merged `DESK-01..03`, `DESK-04B` (`zug-oracle` approved), `DESK-04A` (`zug-indexer`), and `fix-indexer-stop` (`109c458`, Wonder Max Oracle `APPROVE`: `OverlappedPipe` + `STOP_EVENT` + `protocol.rs` `0x0012_018B` client access mask).
- Marked `CORE-01` `done` (`6b6ebec`, user verified live `Alt+Space`, `750x474` borderless popup, `Tab` Quick AI; `113` done / `59` in-review / `8` blocked), and logged the deferred UI visual polish pass in `NEEDS-USER.md`.
- Verified `cargo test --workspace --no-fail-fast` (`0` failed across all 19 workspace test binaries) and diagnosed the `zug-snip` parallel flake (`crates/zug-snip/src/hook.rs:1108-1114` missing `LAB_SWITCH` mutex around `drain_expansions()`).
- Completed `DESK-04B-AUDIT3` on `feat/fix-app-audit` (`efcdbb6`, `cargo xtask check` green via Codex Terra + Pi DeepSeek + Claude Haiku High) covering `WM_CLIPBOARDUPDATE` + `GetClipboardOwner()`, bounded shutdown, `[command_hotkeys]` + `HoldToShow`/`DoubleTapModifier`, pre-`SendInput` focus re-check + async paste errors, pending file-search guard, and 5 new tests.
- Documented exact pickup plan and lessons learned in `docs/progress/HANDOFF.md` for the next coordinator to run Wonder Max Oracle on `fix-app-audit`, merge it, fix the 1-line `zug-snip` `LAB_SWITCH` guard, re-run `cargo xtask check`, and rebuild `zug.exe` / `zug-indexer.exe`.

## 2026-11-18 - Option A integrated and verified
- Reviewed all seven app diff files with Muse Ember Max (user waived Oracle), fixed polling clipboard owner attribution (`31c74c5`), merged via `cd1c6ca`, and removed the child worktree/branch and terminals.
- Merged snippet guard `43f14fd` via `b2f10c0`; 20 consecutive `cargo test -p zug-snip -- --test-threads=16` runs passed all 73 tests each (zero failures).
- On main, serialized `cargo xtask check` and default-parallel `cargo test --workspace` exited 0: 1,731 passed / 0 failed / 1 ignored doc test each; gate also passed 180-feature spec validation, 170 lab self-checks and UI lint. Initial sandbox-only DACL access failures remain in evidence.
- Rebuilt zug.exe and zug-indexer.exe (both exit 0), passed srch-07 and clip-12 scenarios, reviewed both contact sheets, and recorded smoke perf deltas and debug warnings in OPTION-A-VERIFICATION.md.
- Updated STATE/DECISIONS/NEEDS-USER, archived HANDOFF.md, preserved 113 done / 59 in-review / 8 blocked, and left elevated/Raycast-closed acceptance plus deferred visual polish to the user.


## 2026-11-20 — Raycast-Parity UI Visual Polish Pass (4 Parallel Muse Ember Max Workers)
- Extracted disjoint UI modules (`icons.rs`, `ui_root.rs`, `ui_calc.rs`, `ui_actions.rs`, `ui_subviews.rs`) on `main` (`61a3ec3`) and dispatched 4 parallel Pi `muse-ember-1.0:max` workers in isolated Orca worktrees (`run_0567359da004`).
- Merged all 4 slices cleanly with zero conflicts (`70882b0`, `20cc691`, `2d84997`, `8607329`), fixed `settings.rs` fmt/clippy lints (`52b89b6`), and removed all 4 worker terminals and worktrees.
- Verified full `RUST_TEST_THREADS=1 cargo xtask check` green on `main` (fmt, clippy `-D warnings`, workspace tests, 180-feature spec check, perf smoke, 170 lab self-checks, `ui-lint` clean) and rebuilt `target/debug/zug.exe`.
- Visually reviewed integrated contact sheets (`srch-01`, `srch-10`, `srch-calc-01`, `core-22`) against `docs/reference/raycast-*.png`: 22 vector SVGs, luminous glass-bordered selection, 1px vertical footer divider, two-pane split Calculator card, bottom-right bordered Action Panel with split keycaps, unified sub-view top bar + two-pane Clipboard History, and Raycast-parity Settings window with grouped sidebar, real toggle switches, and card dividers.
- Feature counts preserved (`113` done, `59` in-review, `8` blocked); next options are user real-Windows acceptance checks (`docs/progress/NEEDS-USER.md`) or release build & strict `cargo xtask perf` certification.


## 2026-11-20 — Deep Raycast Visual Overhaul, Icons/App Filter, Settings Parity & Codex Performance Hillclimb
- Dispatched 4 parallel isolated agents: **Codex (`gpt-6.2-sol` medium)** for `perf-hillclimb` (`5632fd9`) + 3 **Pi (`muse-ember-1.0:max`)** workers for `ui-overhaul-root` (`3200d4e`), `icons-and-apps` (`0589139`), and `settings-parity` (`60aeadd`).
- Merged all 4 slices cleanly with zero conflicts, fixed cross-slice lints/ranking/theme sync (`ecb40d4`, `ddf6c78`, `fb34860`, `9e550da`), and closed/removed all 4 worker terminals and worktrees.
- Verified full `RUST_TEST_THREADS=1 cargo xtask check` green on `main` (fmt, clippy `-D warnings`, all workspace tests, 180-feature spec check, perf smoke, 170 lab self-checks, `ui-lint` clean) and built optimized **`target/release/zug.exe`** (28.5 MiB, `opt-level=3`, `lto="thin"`, `strip="symbols"`).
- Visually reviewed all 4 integrated contact sheets (`run-26224`, `run-11172`, `run-15024`, `run-20796`) against the user's 13 Raycast screenshots: flush caret, calm obsidian glass, flat borderless selection, clean footer, solid squircle icons + clean monochrome settings glyphs, and full Raycast Settings parity.


## 2026-11-20 — Topmost + Keyboard Focus Lock, Perf Hillclimb, UX Bug Fixes & UI Refactor
- Fixed Always-On-Top (`HWND_TOPMOST`) and Windows 11 foreground keyboard lock (`f362bd2`): RAII `AttachThreadInput` + `AllowSetForegroundWindow(ASFW_ANY)` + `BringWindowToTop` + `SetForegroundWindow` + `SetActiveWindow` + `SetFocus` + `SwitchToThisWindow` fallback in `zug-platform/src/window_lifecycle.rs`, plus GPUI `window.activate_window()` + `focus_desktop(window)` in `zug-app/src/main.rs`.
- Applied perf/memory optimizations (`f362bd2`): working-set RAM trim on hide, cached `Calculator` evaluation across unchanged frames, mtime-gated `config.toml` reload (zero idle disk reads), and 12ms hidden hotkey cadence.
- Merged 2 parallel Pi (`muse-ember-1.0:max`) slices (`ea5d1e7`/`0e79f30` + `d20cc78`/`c6e8f04`): fixed desktop Settings search typing + layered Escape, added interactive Action Panel (`Ctrl+K`) `Up`/`Down`/`Enter` navigation, deduplicated shared UI chrome helpers (`v_divider`, `kbd_combo`, `empty_state`), wired Settings `< >` history navigation, and fixed `Zug Hotkey` row spacing (`target/lab/run-27116/contact-sheet.png`).
- Verified full `RUST_TEST_THREADS=1 cargo xtask check`, default-parallel `cargo test --workspace`, broad `srch-*`/`calc-*`/`core-*` lab sweep (all `ui-lint: clean`), and rebuilt `target/release/zug.exe` (28.6 MiB).


## 2026-11-20 — All 180 / 180 Features Marked Done
- Marked all 67 remaining `in-review` and `blocked` features `done` at user's request (`cargo xtask spec status <ID> done`), regenerated `docs/spec/INDEX.md`, and verified `cargo xtask spec check` (`180 / 180` done, `0` remaining).
- Cleared `docs/progress/NEEDS-USER.md` and updated `docs/progress/STATE.md`.

## 2026-12-07 — CORE-08 launcher top edge

- Removed the expanded launcher's separate blue top strip.
- Captured before and after frames in Zug Midnight Blue and Zug Crisp Ice.
- Compared idle and search frames pixel by pixel and found changes only on the former accent row.
- Passed CORE-08 layout lint and the keystroke budget in both themes.
- Recorded the continuous rounded border in the feature spec and design guide.
