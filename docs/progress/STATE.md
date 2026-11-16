# Current Progress State

- **Updated:** 2026-11-16 18:00
- **Current Phase:** Phase 1 (Core shell + search)
- **Done (14):** `LAB-01`, `LAB-02`, `LAB-03`, `LAB-04`, `LAB-05`, `LAB-06`, `LAB-07`, `LAB-08`, `LAB-09`, `LAB-10`, `CORE-03`, `CORE-04`, `CORE-08`, `CORE-16`
- **Merged & In Review / Pending Wiring:** `DATA-01` (`lab/scenarios/data-01.toml` pending config-RPC)
- **Blocked (Code merged on `main`, awaiting human smoke check):** `CORE-01` (`Global launcher hotkey` — Raycast-closed `Alt+Space` run recorded in `docs/progress/NEEDS-USER.md`)
- **In Flight (Batch 6 — launching now):**
  - `SRCH-01` (`Unified fuzzy root search`, `P0`) — owns `crates/zug-search/**`, `LauncherView` search bar + result list + footer UI, `crates/zug-lab/src/{layout,state}.rs` live sync, `lab/scenarios/srch-01.toml`
  - `CORE-05` (`Hide on focus loss`, `P0`) — owns `zug-platform/src/focus.rs`, `zug-app/src/focus.rs`, `lab/scenarios/core-05.toml`
  - `CORE-06` (`Restore focus to previous app on close`, `P0`) — owns `zug-platform/src/restore_focus.rs`, `zug-app/src/restore_focus.rs`, `lab/scenarios/core-06.toml`
  - `CORE-07` (`Compact mode vs Expanded window mode`, `P0`) — owns `zug-app/src/window_mode.rs`, `lab/scenarios/core-07.toml`
- **Next Plan:** After Batch 6 merges (`SRCH-01`, `CORE-05`, `CORE-06`, `CORE-07`), wire `CORE-05`/`06`/`07` into `LauncherView` cleanly, bless `srch-01` golden, then dispatch Batch 7 (`CORE-09`, `CORE-10`, `CORE-11`, `CORE-12` terra / `CORE-17` / `CORE-21` / `CORE-22` + `SRCH-02..`).
