# Coordinator Decisions Log

One line per non-obvious decision: `date | ID | decision | why`.

- `2026-11-16` | `BOOTSTRAP` | Use `gpui = "0.2.2"` (`default-features = false`) + `/MANIFEST:EMBED` Common-Controls v6 in `crates/zug-app/build.rs` | Published crate avoids Zed git checkout and `rc.exe`; v6 manifest fixes `STATUS_ENTRYPOINT_NOT_FOUND` on `comctl32!TaskDialogIndirect`.
- `2026-11-16` | `LAB-01` | Pin token font family (`Segoe UI Variable Text`) with `font.bundled=false` for now | No font binary ships in `assets/fonts/` yet; embedding lands with text UI features.
- `2026-11-16` | `LAB-07, LAB-09` | Set `LAB-09` `depends_on: [LAB-01]` and `LAB-07` `depends_on: [LAB-01, LAB-10]` | Ensures bootstrap order (skeleton → `LAB-01` → `LAB-09`/`LAB-10` → `LAB-07`) and lets `LAB-07` reuse `LAB-10` fixtures.
- `2026-11-16` | `MUSE-FIX` | Include `Pi model: muse/muse-ember-1.0:max` in every Muse task spec (and update `AGENTS.md` §6.4) | `C:\Pi\Pi-Windows\data\agent\extensions\orca-worker-model.ts` intercepts Orca's first-turn worker preamble and switches to `opencode-go/deepseek-v4.1-flash:max` unless `Pi model: <provider>/<id>:<thinking>` is present; Muse subscription quota is at 0% used.
- `2026-11-16` | `LAB-09` | Switched `LAB-09` from Pi (`muse-ember-1.0`) to Codex (`gpt-6.1-terra` medium) | Pi's Auto Mode blocked writing real Win32 `TerminateProcess`/`RegSetValueExW`/`SendInput` wrappers (`dangerous effects`); Codex Terra completed them cleanly.
- `2026-11-16` | `LAB-09, DATA-01` | Keep `LAB-09` and `DATA-01` at `in-review` after merging to `main` | `LAB-09` awaits `zug-lab`/`xtask lab --selftest` dry-run hook wiring (Batch 3); `DATA-01` awaits `LAB-05` scenario runner to execute `lab/scenarios/data-01.toml`.
