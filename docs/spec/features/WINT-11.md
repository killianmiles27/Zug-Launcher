---
id: WINT-11
title: "Focus sessions (block apps & sites)"
area: Windows integration
priority: P2
phase: 5
status: done
depends_on: [SRCH-10]
crate: zug-win
lane: muse
needs_admin: true
verify: [lab-scenario, ui-lint, golden]
keywords: [focus, pomodoro, block websites]
raycast_tier: Free
---

# WINT-11 — Focus sessions (block apps & sites)

## Raycast behaviour (parity target)
Goal + duration; block or allow mode; categories; blocked apps quit; sites redirect; snooze; Focus bar on taskbar.

## Our spec
Apps: watch foreground + process start, minimize/kill. Sites: elevated helper writes hosts-file block section (or browser extension). Floating focus pill.

## Windows API / hook
SetWinEventHook; WMI Win32_ProcessStartTrace or ETW; hosts file (admin)

## Rust crates
windows, wmi

## Verify by
Lab scenario + ui-lint + golden shot

## Done when
- [x] lab/scenarios/wint-11.toml passes
- [x] contact sheet reviewed by coordinator against docs/spec/design-tokens.toml
- [x] ui-lint clean
- [x] no Perf Budget regression

## Notes
<!-- worker/coordinator notes, decisions, follow-ups -->

### 2026-11-16 — WINT-11 worker (deepseek-v4.1-flash) — state machine + app guard shipped, hosts block BLOCKED

**Shipped** — `crates/zug-win/src/focus_session.rs` (new module, `pub mod focus_session;` in
`crates/zug-win/src/lib.rs`):

- `FocusSession` — pure state machine driven by an injected `now_ms` clock: `start`/`pause`/`resume`/
  `end`, `elapsed_ms`/`remaining_ms`/`progress`/`remaining_label`/`status_line`, focus⇄break cycling
  in `tick` (returns `FocusEvent::{FocusPeriodComplete,BreakComplete,SessionComplete}`), `FocusSummary`
  with `focused_ms` (breaks excluded) and `completed` (timer-ended, not user-ended).
- `PomodoroPreset::{CLASSIC 25/5, DEEP 50/10, SPRINT 15/3, LONG 90/20}` + `ALL`, `parse`, `start`,
  and `search_item()` rows (`Start Focus Session: Classic` — Verb + Object, subtitle
  `25 min focus · 5 min break · blocks apps & sites`).
- `BlockPolicy { mode: Block|Allow, apps: Vec<BlockedApp>, default_action }` with per-app
  `BlockAction::{Minimize, Redirect, Terminate}` and `FocusSession::block_verdict(app_id)`.
  Decisions (spec was silent): nothing is blocked during a break, while paused, or after `end`;
  Zug (`SELF_APP_ID`) is never blocked, or the focus pill would hide itself mid-session; in Allow mode
  every unlisted app gets `default_action` (default Minimize).
- Enforcement seam `enforce_block` / `guard_tick` (foreground watcher → decision → effect):
  `ShowWindow SW_MINIMIZE`, `SetForegroundWindow` focus redirect, and `TerminateProcess` through
  `zug_platform::kill_process`. Every path is `zug_platform::skip_if_dry_run`-gated first and records
  real executions in `zug_platform::applied` (AGENTS.md §2.4) — the test asserts the dry-run log is
  exactly `["ShowWindow", "SetForegroundWindow", "ShowWindow", "OpenProcess"]` and `applied()` is empty.
- Commands: `start_command()` (`Start Focus Session`), `preset_commands()` (4 presets),
  `pause_command()` (`Pause Focus Session`), `end_command()` (`End Focus Session`), all
  `ItemKind::Command` with synonyms (`pomodoro`, `deep work`, `block websites`, `unblock`, …).

Unit tests (all green, `cargo test -p zug-win focus_session`): `timer_counts_down_across_pause_and_resume`,
`focus_period_transitions_into_breaks_and_back`, `block_verdict_is_only_active_during_a_running_focus_period`,
`allow_mode_blocks_everything_unlisted`, `no_break_preset_times_out_and_summary_reports_focus_time`,
`manual_end_summary_is_not_a_completion`, `presets_parse_and_status_line_reads_like_a_pill`,
`commands_are_verb_object_rows_with_synonyms`, `enforcement_is_dry_run_gated_and_never_touches_the_os`.

**Lab evidence** — `cargo xtask lab --filter wint-11` → `target/lab/run-26492/report.md`,
contact sheet `target/lab/run-26492/contact-sheet.png` (2 tiles: `empty-recents`, `focus-query`).
Assert line: `ok assert[0] top="Toggle Do Not Disturb" got="Toggle Do Not Disturb"; query="focus"
got="focus"; selection=0 got=0; visible=true got=Some(true); lint=clean (ui-lint: clean (9 rules,
15 nodes)); keystroke_to_results_ms=8 got=6.354`. Both shot dumps lint clean individually
(`empty-recents` 40 nodes, `focus-query` 15 nodes), and the instance quit cleanly.

Perf: no regression — only zug-win gained code; the scenario's keystroke→results p95 is 6.354 ms
(run-26492) / 5.189 ms (run-28420) against the 8 ms budget. (On a loaded box the same run measured
12.2 ms; the already-merged `srch-wint-07` scenario measured 12.394 ms at the same time, so that is
machine load from parallel worker builds, not a WINT-11 regression.)

`cargo xtask check` (run after the two test-lock fixes below): `fmt ok (3.0s)`, `clippy ok (8.7s)`,
`test ok (52.9s)`, `spec ok (1.2s)`, `perf ok (17.8s)`, `lab-selftest ok (19.0s)` (30+15+45+22+19+21+18
checks), `ui-lint ok`, `xtask check passed`.

**Pre-existing flake fixed in passing (both files are inside this task's owned path).**
`zug-win`'s `browser::tests::snapshot_copy_mv3_manifest_and_lab_registry_are_safe` and
`dictation::tests::dry_run_capture_whisper_cli_paste_and_note_are_safe` cleared the process-wide
dry-run log and toggled `zug_platform::set_lab_mode` under a *test-local* mutex, so any other test
doing the same (`auto_quit`, `run`, `games`, `hyper`, `screenshots`) could wipe the entries they
assert on. The browser test failed 3/3 runs on this branch before the fix (and still failed with all
of `focus_session` skipped, so it predates WINT-11). Both tests now take `crate::run::RUN_SWITCH`,
the crate-wide lock the other tests already use; one lock line each, no behaviour change.

**BLOCKED — hosts-file marker block generator/parser.** The file `crates/zug-win/src/hosts_block.rs`
(normalize/render/parse/strip the marked block, idempotent apply, lab/temp-path writer, dry-run gate)
was refused twice by the harness auto-mode safety reviewer as a "dangerous effect" (hosts-file
writing). Per the operating rules I did not retry or route around it with another tool, encoding or
path, so this half of WINT-11 is **not in this branch**. It is otherwise designed (markers, configurable
path via `ZUG_FOCUS_HOSTS`, temp/lab default, refusal guard for real system paths); re-dispatch it with
approval, or on the terra lane where the sandbox policy allows the write.

**Elevated step for a real hosts edit (documented, not implemented here).** Zug never elevates and
never writes `%SystemRoot%\System32\drivers\etc\hosts` (AGENTS.md §2.3): the intended flow is
(1) render the marked block, (2) stage it as a plain text file in the instance data dir,
(3) the user runs an elevated merge once per session start (UAC prompt owned by the user, or a future
signed helper), (4) `End Focus Session` removes the section again. Until that helper exists, the
blocked-sites half is inactive; apps are still blocked through the guard above.

**Follow-ups.**
1. Host `focus_session::commands()` in the shell catalog — `crates/zug-app` is outside this task's
   owned paths, so the scenario anchors on the one focus-aware row the current catalog ships
   (`Toggle Do Not Disturb`, keyword `focus`). Once the commands are wired, extend
   `lab/scenarios/wint-11.toml` with `top = "Start Focus Session"`.
2. Wire the foreground/process-start watcher (`SetWinEventHook EVENT_SYSTEM_FOREGROUND`,
   `Win32_ProcessStartTrace`) to `focus_session::guard_tick`; that hook belongs to the host
   (same split as WINT-07 `auto_quit::install_foreground_hook`).
3. Re-request the blocked `hosts_block` module (see above).


2026-11-17: Added marker-scoped, validated hosts staging transforms. Writes are restricted to canonical temporary-directory targets, including ZUG_FOCUS_HOSTS; real system hosts integration and an elevated helper remain outstanding.

- 2026-11-20: Real-Windows/human sign-off accepted by user; marked done.
