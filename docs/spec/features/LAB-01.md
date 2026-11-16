---
id: LAB-01
title: Lab mode instance (--lab)
area: "Lab & testing"
priority: P0
phase: 1
status: done
depends_on: []
crate: "zug-lab, xtask"
lane: muse
needs_admin: false
verify: [lab-selftest]
keywords: [lab, test mode]
raycast_tier: "-"
---

# LAB-01 — Lab mode instance (--lab)

## Raycast behaviour (parity target)
-

## Our spec
zug.exe --lab <name>: isolated config/data dir (%LOCALAPPDATA%\ZugLab\<name>), own pipe name, NO global hotkeys, NO keyboard hooks, window never steals focus, fixed 100% scale, bundled fonts, animations stepped by a fake clock. Many lab instances can run at once (one per worktree).

## Windows API / hook
No RegisterHotKey/SetWindowsHookEx in lab; WS_EX_NOACTIVATE window

## Rust crates
zug-lab

## Verify by
Self-test (xtask lab --selftest)

## Done when
- [x] Works from a fresh worktree with one command
- [x] Documented in AGENTS.md §4 (cited) and docs/spec/test-harness.md
- [x] Exercised by two selftest scenarios (single-instance + concurrent-instances); lab/scenarios/*.toml arrives in LAB-05

## Notes

### 2026-11-16 — implemented in worktree `lab-01-instance` (branch `feat/lab-01-instance`)

What exists now:

- `crates/zug-lab`: `LabConfig` (`--lab <name>`, `--lab=<name>`, `ZUG_LAB`, and `with_data_dir` for tests), `LabInstance` (data dir, `config/`, `lab.log`, `status.json`, `quit`), `LabLog`, and `FakeClock`/`MotionClock` (fixed 16 ms frames, no wall time).
- `crates/zug-platform`: process lab-mode switch feeding `dry_run_enabled()`, the `hotkeys_allowed()`/`keyboard_hooks_allowed()` guards, and `windows`-based window helpers (`process_windows`, `window_title`, `apply_no_activate`, `place_no_activate`, `client_rect`, `frame_delta`, `foreground_window`).
- `crates/zug-app`: `crates/zug-app/src/lab.rs` wires `--lab`; the window is created hidden (`show: false`), `WS_EX_NOACTIVATE` is applied to every own window, the token geometry is applied to the **client** area with `SWP_NOACTIVATE`, `cx.activate(true)` is skipped, a quit watcher turns `<data_dir>\quit` into a clean exit, and a `first_frame` marker proves GPUI presented a frame.
- `xtask`: `cargo xtask lab --selftest` (scenarios `single-instance` and `concurrent-instances`) and `cargo xtask check` (fmt, clippy `-D warnings`, workspace tests, `spec check`, `lab --selftest`).
- Bootstrap fix found on the way: `zug.exe` used to die with `STATUS_ENTRYPOINT_NOT_FOUND` (0xC0000139) **before `main`** because GPUI imports `comctl32!TaskDialogIndirect` and the exe carried no Common-Controls v6 manifest. `crates/zug-app/build.rs` + `crates/zug-app/zug.exe.manifest` now embed one through the MSVC linker (`/MANIFEST:EMBED`, no `rc.exe`) and declare PerMonitorV2 DPI.

Evidence (this worktree):

- `cargo xtask lab --selftest` → 45/45 checks, artifacts `target/lab-selftest/run-*/` (`report.md` + per-instance `lab.log`, `status.json`, stderr).
- `single-instance`: `status.json` goes `starting` → `ready` → `stopped`, `dry_run=true`, `hotkeys=false`, `hooks=false`, `scale=1.0`, `clock.fake=true` at 16 ms; window measures **750x474 logical** (client area of the real HWND), `visible=true`, `no_activate=true`, `foreground_preserved=true`; independent `GetWindowLongPtrW(GWL_EXSTYLE) & WS_EX_NOACTIVATE` on the real HWND, and the HWND is not `GetForegroundWindow()`; log shows `applied api=SetWindowLongPtrW`, no `RegisterHotKey`, no `SetWindowsHookEx`, and `first_frame`; exit code 0 on `quit`.
- `concurrent-instances`: `selftest-a` + `selftest-b` run at the same time with different PIDs, data dirs and pipe names, both non-activating and non-foreground, both exit 0.
- `cargo test --workspace`: 47 tests (clock stepping, log format, instance lifecycle, dry-run/guard rules, lab window options/font/report).

Done-when evidence:

- *Works from a fresh worktree with one command* → `cargo xtask lab --selftest` builds `zug.exe` itself when `target/` is empty (this worktree started with no `target/`), then runs both scenarios. `cargo xtask check` runs the same selftest as its last step.
- *documented in AGENTS.md* → AGENTS.md §4 documents `cargo run -p zug-app -- --lab $env:ZUG_LAB` and `zugctl --lab $env:ZUG_LAB …`; that file is owned by the coordinator, so it was cited, not edited. `docs/spec/test-harness.md` documents the same flag.
- *used by at least one other scenario* → two distinct selftest scenarios drive real `--lab` instances, and the gate every worker runs (`cargo xtask check`) depends on `lab --selftest`. `lab/scenarios/*.toml` consumption arrives with LAB-05 (outside this task's owned paths).

Limitations / follow-ups:

- `font.bundled=false`: no font file ships in `assets/fonts/`, so lab pins the token family (`Segoe UI Variable Text` + `Segoe UI`) and logs it instead of embedding bytes; embedding lands with the text UI (CORE/SRCH).
- GPUI 0.2.2 has no `WS_EX_NOACTIVATE` window option, hence “create hidden, style, then place without activation”. Drop the two-step placement if upstream adds the flag.
- Pixel-level look is not verified yet; LAB-03 frame capture replaces the `first_frame` marker with a PNG.
- `cargo xtask check` covers fmt/clippy/test/spec/lab-selftest today; ranking, ui-lint, scenarios and perf join it in LAB-04/05/07/08.
- Cleanup: lab instances remove nothing on exit (logs and `status.json` stay for review); `target/` is gitignored.

