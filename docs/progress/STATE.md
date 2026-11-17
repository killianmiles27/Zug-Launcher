# Current Progress State

- **Updated:** 2026-11-17 14:01
- **Current Phase:** Post-build Live Desktop Wiring & Oracle Hardening (Option A — see `docs/progress/HANDOFF.md` for full pickup instructions)
- **Feature Totals (180 / 180):** `done: 113` · `in-review: 59` · `blocked: 8` · `in-progress: 0` · `not started: 0` · `ready now: 0`
- **Merged & Oracle-Approved on `main` (`109c458`):**
  - `CORE-01` verified live by user (`Alt+Space` toggle, `750x474` borderless popup, `Tab` Quick AI, search/WM/SYS) and marked `done` (`6b6ebec`). Deferred dedicated UI visual polish pass requested by user.
  - `DESK-01..03`, `DESK-04B` (hooks + hyper release hardening, oracle-approved), `DESK-04A` (`zug-indexer` SCM service binary).
  - `fix-indexer-stop` (`109c458`, Wonder Max Oracle `APPROVE`): race-free `OverlappedPipe` + manual-reset `STOP_EVENT` cancellation in `zug-indexer.rs` + `PIPE_CLIENT_ACCESS_MASK = 0x0012_018B` in `protocol.rs` (fixes non-elevated `ERROR_ACCESS_DENIED (5)` against AU DACL). Verified on `main` (`zug-index` 111 lib + 22 bin passed, `clippy -D warnings` clean).
- **In Flight (Ready for Final Oracle Audit & Merge):**
  - `killianmiles27/fix-app-audit` @ `efcdbb6` (`C:/Users/Thepr/orca/workspaces/Zug-Launcher/fix-app-audit`, clean working tree, `cargo xtask check` exit `0` — awaiting final **Wonder Max** / `zug-oracle` audit before merge).
- **Known Test Issue to Fix After `fix-app-audit` Merge:**
  - `crates/zug-snip/src/hook.rs:1108-1114` (`helpers_are_inert_off_windows_and_never_panic`) calls `drain_expansions()` without `LAB_SWITCH` mutex, racing with `shared_expansions_drain_from_calling_thread` under parallel `cargo test`. (`cargo test --workspace --no-fail-fast` passed `0 failed` across all 19 workspace binaries.)
- **Blocked (8 — merged on `main`, awaiting human real-Windows w/ Raycast closed or elevated admin run; see `docs/progress/NEEDS-USER.md`):**
  - `CORE-02`, `CORE-15`, `SRCH-07`, `WINT-04`, `CLIP-12`, `SNIP-01` (safe real-Windows hook/hotkey checks with Raycast closed)
  - `WINT-11` (user elevated `hosts` merge), `FILE-01` (user elevated `zug-indexer` SCM install + live C: MFT/USN timing check)
- **Next Plan:**
  1. Audit `killianmiles27/fix-app-audit` (`main...HEAD`) with Wonder Max Oracle (or `zug-oracle` after Codex quota resets at 4:00 PM) until `APPROVE`.
  2. Merge `fix-app-audit` onto `main`, remove child worktree, fix `zug-snip` `LAB_SWITCH` guard in `crates/zug-snip/src/hook.rs`.
  3. Run `RUST_TEST_THREADS=1 cargo xtask check` + `cargo test --workspace`, rebuild `zug.exe` + `zug-indexer.exe`, and hand final real-Windows/admin checks back to user.
