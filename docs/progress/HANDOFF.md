# >>> LATEST PICKUP (2026-11-17 15:00) � read this first, supersedes sections below where they conflict

- **fix-app-audit** now @ `d05d571` (3 new commits on top of `efcdbb6`, all by Claude Haiku High, each with fmt/clippy/`cargo test -p zug-app`/`RUST_TEST_THREADS=1 cargo xtask check` green):
  - Wonder Max Oracle round 1 -> REQUEST_CHANGES (2xP1, 3xP2) -> fixed in `b6b31dc` (self-write capture suppression via new `clipboard_self_write.rs`, restore-on-write-failure, hold-release, hotkey conflict resolution, serialized+joined paste workers). zug-app tests 320 passed.
  - Oracle round 2 -> REQUEST_CHANGES (1xP2 hold Show/Hide ordering) -> fixed in `d05d571` (single ordered trigger queue). zug-app tests 323 passed.
  - **Oracle round 3 IN FLIGHT** in Orca terminal `term_0e77e8db-9593-4549-9e47-4b7dc0e11e72` (Pi Wonder Max, started 14:59). Verdict will be written to `<worktree>/.localwork-tmp/oracle-verdict.md`; prompt/diffs/previous verdicts are in that same `.localwork-tmp/` (untracked, never stage it; delete before handoff).
  - If APPROVE: merge to main, `orca terminal close` the oracle terminal, `Remove-Item -Recurse -Force .localwork-tmp` in the worktree, then `orca worktree rm --worktree "path:C:/Users/Thepr/orca/workspaces/Zug-Launcher/fix-app-audit" --delete-branch`. If REQUEST_CHANGES: same loop (Claude Haiku High fixer via `orca agent launch --agent claude ... --model claude-haiku-5-5 --effort high`, brief in .localwork-tmp, then fresh Wonder oracle).
- **zug-snip race fixed** on local branch `fix/snip-lab-switch-race` @ `43f14fd` (adds `LAB_SWITCH` guard to `helpers_are_inert_off_windows_and_never_panic`). Verified: `cargo test -p zug-snip --lib` 100 consecutive parallel runs, 0 failures (73 passed each); fmt + `clippy -D warnings` clean. Not yet merged � merge after fix-app-audit.
- **Remaining:** steps 4-5 below (full `RUST_TEST_THREADS=1 cargo xtask check` + parallel `cargo test --workspace` on main, update STATE/LOG/DECISIONS, archive this HANDOFF, rebuild `zug.exe` + `zug-indexer.exe`, hand NEEDS-USER checks to user).
# Coordinator Handoff — Zug Launcher

- **Updated:** 2026-11-17 14:01 (`main` @ `109c458`)
- **Orca Run ID:** `run_29f89561110d`
- **Spec Totals (`docs/spec/INDEX.md`):** `180 features` · `done 113` · `in review 59` · `in progress 0` · `blocked 8` · `not started 0` · `ready now 0`

---

## 1. Exact State of In-Flight Work

### Merged & Verified on `main`
- **`killianmiles27/fix-indexer-stop`** — **Wonder Max Oracle `APPROVE`**, merged (`109c458`), worktree removed.
  - Replaced `PIPE_THREAD_HANDLE` / `CancelSynchronousIo` / `FlushFileBuffers` in `crates/zug-index/src/bin/zug-indexer.rs` with RAII `OverlappedPipe` (`FILE_FLAG_OVERLAPPED`), process-wide manual-reset level-triggered `STOP_EVENT`, `WaitForMultipleObjects`, `CancelIoEx` + `GetOverlappedResult(bWait=true)`, and a bounded 2 s STOP-cancellable client-EOF drain.
  - Fixed `crates/zug-index/src/protocol.rs` client pipe access mask (`PIPE_CLIENT_ACCESS_MASK = 0x0012_018B` via `OpenOptionsExt::access_mode`), eliminating non-elevated `ERROR_ACCESS_DENIED (5)` caused by `OpenOptions::read(true).write(true)` requesting `FILE_APPEND_DATA (0x4) == FILE_CREATE_PIPE_INSTANCE`.
  - Verified on `main`: `cargo test -p zug-index` (`111` lib + `22` bin passed), `cargo clippy -p zug-index --all-targets -- -D warnings` clean.
- **`CORE-01` marked `done`** (`6b6ebec`): User verified live `Alt+Space` global toggle and borderless `750x474` window / `Tab` Quick AI / basic search+WM+SYS flows on desktop; requested a dedicated **UI visual polish pass later** (`"we def have to do another ui pass another time"`).

### Ready for Final Oracle Audit & Merge (**1 branch still open**)
- **Branch:** `killianmiles27/fix-app-audit` (clean working tree, `.localwork-tmp/` removed)
- **Worktree path:** `C:/Users/Thepr/orca/workspaces/Zug-Launcher/fix-app-audit`
- **Commits on branch vs `main` (`bcd9eed`..`efcdbb6`):**
  1. `8e3a13d` — Initial 9 `zug-oracle` P1/P2 fixes (`CLIP-03` DPAPI encryption, `SequenceTracker`, lock outside Win32, `desktop_exec` target check, async file search, config reload).
  2. `fbcd91f` — Codex Terra checkpoint: bounded `500 ms` `close()` thread join wait, pre-`SendInput` live foreground focus check + async `paste_results` error reporting in `desktop_exec.rs`/`lib.rs`, pending file-search `hits.clear()` + `Activate` guard in `desktop_shell.rs`/`lib.rs`.
  3. `efcdbb6` — Pi DeepSeek + Claude Haiku High finish:
     - `crates/zug-app/src/desktop_hooks.rs`: dedicated hidden `HWND_MESSAGE` `WM_CLIPBOARDUPDATE` listener (`ClipboardListener`) + immediate `GetClipboardOwner()` exe attribution (fallback `foreground_app_name()`), `[command_hotkeys]` TOML config parser (`parse_command_hotkeys_toml`), `HoldToShow` / `DoubleTapModifier` optional `WH_KEYBOARD_LL` runner (`skip_if_dry_run` gated), and bounded join helper tests.
     - `crates/zug-app/src/desktop_exec.rs`: extracted `pre_inject_gate` and `finish_paste` + 3 focused unit tests (`focus_shift_after_the_clipboard_write_skips_the_injection`, `injection_error_restores_the_clipboard_and_reports_the_error`, `successful_injection_settles_then_restores_and_reports_pasted`).
- **Verification on `fix-app-audit`:** `cargo fmt --all` clean, `cargo clippy -p zug-app --all-targets -- -D warnings` clean, `cargo xtask check` exited `0` (verified by Claude Haiku High before committing `efcdbb6`). **Needs strict independent Oracle audit before merging!**

---

## 2. Exact Next Steps (In Order)

1. **Oracle audit `killianmiles27/fix-app-audit` (MUST `APPROVE` before merging):**
   - Run a strict read-only Oracle audit on `git diff main...HEAD` and the full modified files in `C:/Users/Thepr/orca/workspaces/Zug-Launcher/fix-app-audit` (`crates/zug-app/{Cargo.toml,src/{desktop_exec,desktop_hooks,desktop_shell,lib,main}.rs}`).
   - **Which model to use:**
     - If before 16:00 or Codex quota is low, use **Wonder Max** inside an interactive Orca terminal (`orca terminal create --worktree "path:C:/Users/Thepr/orca/workspaces/Zug-Launcher/fix-app-audit" --title "Pi: Oracle fix-app-audit" --command "pi --provider muse --model muse-wonder-1.0 --thinking max --no-session" --json`), wait `tui-idle`, send prompt via `orca terminal send`.
     - After 16:00 (4:00 PM) when Codex resets, `codex exec --profile zug-oracle -C ... -` also works.
   - Audit checklist for `fix-app-audit`:
     1. `WM_CLIPBOARDUPDATE` `HWND_MESSAGE` window proc / `GetClipboardOwner()` / `OpenProcess` / `QueryFullProcessImageNameW` handle cleanup, thread-safe shutdown (`WM_CLOSE`/`WM_QUIT`, bounded join), no `ClipboardStore` mutex held across Win32 calls.
     2. `SRCH-07` `[command_hotkeys]` parser + `HoldToShow` / `DoubleTapModifier` `WH_KEYBOARD_LL` hook lifecycle, dry-run suppression (`ZUG_DRY_RUN=1`), no key leaks/panics, modifier state safety.
     3. `desktop_exec.rs` `run_background_paste`: pre-`SendInput` `GetForegroundWindow() == target`, UIPI/error clipboard restore, async `paste_results` race/error reporting, dry-run behavior.
     4. `desktop_shell.rs` + `lib.rs`: `FileSearchState::refresh` clearing stale hits, `pending` guard on `Activate`, no panics or UI regressions.
     5. Inspect `crates/zug-app/src/{desktop_exec,desktop_hooks,desktop_shell,lib,main}.rs` directly for anything subtle the audit catches; if `REQUEST_CHANGES`, fix via **Claude Haiku High** (`orca agent launch --agent claude --worktree "path:..." --model claude-haiku-5-5 --effort high --surface terminal --json`), re-test, and re-audit until `APPROVE`.

2. **Merge `killianmiles27/fix-app-audit` onto `main` & clean up:**
   - Close Oracle terminal, `git merge --no-ff killianmiles27/fix-app-audit`, and remove the worktree:
     `orca worktree rm --worktree "path:C:/Users/Thepr/orca/workspaces/Zug-Launcher/fix-app-audit" --delete-branch`

3. **Fix the verified `zug-snip` parallel test race on `main`:**
   - **Root cause found in `crates/zug-snip/src/hook.rs:1108-1114`:** `helpers_are_inert_off_windows_and_never_panic` calls `drain_expansions()` without acquiring `LAB_SWITCH`, so in parallel `cargo test` it races with `shared_expansions_drain_from_calling_thread` (`hook.rs:1081-1096`), draining `SHARED_EXPANSIONS` mid-test and causing `assert_eq!(drained.len(), 1)` to fail intermittently (which aborts downstream workspace crates under fail-fast).
   - Note: `cargo test --workspace --no-fail-fast` on `main` (`109c458` base check before `zug-index` merge) ran all 19 workspace test binaries (`xtask` 71, `zug-ai` 128, `zug-app` 293, `zug-apps` 47, `zug-calc` 78, `zug-clip` 77, `zug-config` 32+15, `zug-ext` 109, `zug-index` 110+16, `zug-lab` 98, `zug-links` 44, `zug-platform` 121, `zug-search` 118+3, `zug-snip` 73, `zug-sys` 77, `zug-ui` 10, `zug-win` 82, `zug-wm` 88, `zugctl` 2) with **0 failures**, confirming no hidden broken test cluster outside that race.
   - **Fix:** Guard `helpers_are_inert_off_windows_and_never_panic` with `let _guard = LAB_SWITCH.lock().expect("lab switch lock");` (delegate via a tiny worker edit or clean 1-line patch per review), then run `cargo test -p zug-snip` repeatedly in parallel (`10x-20x`) to confirm zero flake.

4. **Final full verification + rebuild live binaries on `main`:**
   - Run `RUST_TEST_THREADS=1 cargo xtask check` (and parallel `cargo test --workspace`) on `main` after all edits/merges.
   - Rebuild: `cargo build -p zug-app` (`target/debug/zug.exe`) and `cargo build -p zug-index --bin zug-indexer` (`target/debug/zug-indexer.exe`).
   - Update `docs/progress/{STATE,LOG,DECISIONS}.md` cleanly and commit docs on `main`.
   - Present user with final real-Windows & elevated admin verification steps (`docs/progress/NEEDS-USER.md`: install/start `zug-indexer` elevated for `FILE-01`, test live clipboard capture + Win+V + Start Menu + Hyper + Snippets + Clipboard Paste + File Search with Raycast closed, plus note the deferred Raycast-parity UI polish pass).

---

## 3. Workflow & Lessons Learned (Read Before Spawning Agents!)

1. **Current Agent/Quota Routing:**
   - Codex (`gpt-6.1-sol` / `gpt-6.1-terra`) hit its **5-hour usage limit** (resets at **4:00 PM / 16:00**).
   - Per user instruction: use **Claude Code CLI (`--agent claude --model claude-haiku-5-5 --effort high`)** for anything you would use Codex Terra for until Codex limits reset.
   - Use **Wonder Max (`pi --provider muse --model muse-wonder-1.0 --thinking max --no-session`)** as the read-only **Oracle**.
   - **Codex Windows sandbox caveat:** Do not expect sandboxed Codex to run `orca orchestration send` (denied reading `orca-runtime.json`); monitor interactive Codex with `orca terminal wait` / `read`.
2. **Pi CLI Operational Gotchas:**
   - **NEVER run `pi -p ...` non-interactively via `run_command`** — it buffers / stalls indefinitely with 0 output (`task-5072` hung 6m). ALWAYS launch Pi via `orca terminal create`, wait `tui-idle`, send via `orca terminal send`, and read `--screen`.
   - **Pi `AUTONOMOUS` Auto Mode blocks mutating bash commands** (`cargo fmt`, direct `cargo test` in some patterns, `git commit -F -` / heredocs, `rm`). Don't ask Pi to hand-format diffs (`sed`/manual formatting wastes 10+ minutes); if Pi hits Auto Mode blocks on `cargo fmt`/`cargo test`/`git commit`, immediately hand off the clean dirty worktree to **Claude Haiku High** (`orca agent launch --agent claude --worktree "path:..." --model claude-haiku-5-5 --effort high --surface terminal --json`).
   - **Pi hang after `worker_done`:** DeepSeek in Pi sometimes sticks on `"Crafting..."` after committing & sending `worker_done` (`term_7824a516`). Check inbox + `git status`/`git log` before assuming it's still coding.
   - **Orca `worker_done` rule:** `orca orchestration send --type worker_done` requires `--task-id <id>` (create an orchestration task via `orca orchestration task-create` first if spawning via `orca agent launch` rather than `dispatch`).
3. **Technical Gotchas Learned on This Repo:**
   - **Never call `OpenOptions::new().read(true).write(true)` on hardened Windows named pipes:** Rust maps `.write(true)` -> `GENERIC_WRITE`, which demands `FILE_APPEND_DATA (0x4) == FILE_CREATE_PIPE_INSTANCE` and fails with `ERROR_ACCESS_DENIED (5)` for non-elevated `Authenticated Users` clients when AU mask is `0x0012018b`. Always use `OpenOptionsExt::access_mode(0x0012_018B)`.
   - **`CancelSynchronousIo` is edge-triggered:** Cannot protect `ConnectNamedPipe` -> `ReadFile` gaps, and `FlushFileBuffers` blocks uncancellably. Use `FILE_FLAG_OVERLAPPED` + manual-reset `STOP_EVENT` + `CancelIoEx`/`GetOverlappedResult(bWait=true)` + bounded EOF drain.
   - **Keep `.localwork-tmp/` out of commits:** Put temporary task prompts in `<worktree>/.localwork-tmp/` and remind workers to `Remove-Item -Recurse -Force .localwork-tmp` before `git commit`.
