# Current Progress State

- **Updated:** 2026-11-16 19:00
- **Current Phase:** Phase 1 (Core shell + Search + Apps + Calculator + Settings)
- **Done (25):** `LAB-01`..`LAB-10`, `CORE-03`..`CORE-08`, `CORE-16`, `CORE-21`, `SRCH-01`, `SRCH-02`, `SRCH-03`, `CALC-01`, `CALC-02`, `APP-01`, `APP-02`
- **Merged & In Review / Pending Wiring:** `DATA-01` (`lab/scenarios/data-01.toml` pending config-RPC)
- **Blocked (Code merged on `main`, awaiting human smoke check):** `CORE-01` (`Global launcher hotkey` — Raycast-closed `Alt+Space` run recorded in `docs/progress/NEEDS-USER.md`)
- **In Flight (Batch 8 — 4 Muse + 1 Terra, strictly disjoint paths):**
  - `[SRCH-04, SRCH-06, SRCH-10]` (`Favorites section`, `Aliases`, `Action Panel Ctrl+K`, Muse) — owns `crates/zug-search/**`, `lab/scenarios/srch-{04,06,10}.toml`
  - `[APP-03, APP-04, APP-05, APP-09]` (`Live updates`, `Launch/focus`, `Run as admin`, `Smart app synonyms`, Muse) — owns `crates/zug-apps/**`, `lab/scenarios/app-{03,04,05,09}.toml`
  - `[CORE-22]` (`Settings window`, Muse) — owns `crates/zug-config/**`, `crates/zug-app/src/settings.rs`, `lab/scenarios/core-22.toml`
  - `[CORE-17]` (`IME & international input`, Muse) — owns `crates/zug-platform/src/ime.rs`, `crates/zug-app/src/ime.rs`, `lab/scenarios/core-17.toml`
  - `[CORE-12]` (`Open at login`, Codex Terra) — owns `crates/zug-platform/src/autostart.rs`, `crates/zug-app/src/autostart.rs`, `lab/scenarios/core-12.toml`
- **Next Plan:** Review/merge Batch 8, perform unified shell integration (`LauncherView` + `zug-calc` card + `Action Panel` + `Favorites` + `Settings` + `HUD` + `window_mode` + `focus`/`restore`), then finish remaining Phase 1 (`SRCH-07/08/09/13`, `CORE-02/09/10/11/13/19/20/23`, `CALC-03/04`) and enter Phase 2 (`FILE-*`, `CLIP-*`, `WIN-*`, `SYS-*`).
