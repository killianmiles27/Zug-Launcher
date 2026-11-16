# Current Progress State

- **Updated:** 2026-11-16 18:30
- **Current Phase:** Phase 1 (Core shell + Search + Apps + Calculator)
- **Done (18):** `LAB-01`, `LAB-02`, `LAB-03`, `LAB-04`, `LAB-05`, `LAB-06`, `LAB-07`, `LAB-08`, `LAB-09`, `LAB-10`, `CORE-03`, `CORE-04`, `CORE-05`, `CORE-06`, `CORE-07`, `CORE-08`, `CORE-16`, `SRCH-01`
- **Merged & In Review / Pending Wiring:** `DATA-01` (`lab/scenarios/data-01.toml` pending config-RPC)
- **Blocked (Code merged on `main`, awaiting human smoke check):** `CORE-01` (`Global launcher hotkey` — Raycast-closed `Alt+Space` run recorded in `docs/progress/NEEDS-USER.md`)
- **In Flight (Batch 7 — 4 Muse + 1 Terra, strictly disjoint paths):**
  - `[SRCH-02, SRCH-03]` (`Learned frecency + search sensitivity`, Muse) — owns `crates/zug-search/**`, `lab/scenarios/srch-02.toml`, `lab/scenarios/srch-03.toml`
  - `[CALC-01, CALC-02]` (`Inline calculator + unit conversions`, Muse) — owns `crates/zug-calc/**`, `lab/scenarios/calc-01.toml`, `lab/scenarios/calc-02.toml`
  - `[APP-01, APP-02]` (`Win32+MSIX app indexer + 64px cached icons`, Muse) — owns `crates/zug-apps/**`, `lab/scenarios/app-01.toml`, `lab/scenarios/app-02.toml`
  - `[CORE-21]` (`Toasts & HUD`, Muse) — owns `crates/zug-platform/src/hud.rs`, `crates/zug-app/src/hud.rs`, `lab/scenarios/core-21.toml`
  - `[CORE-12]` (`Open at login`, Terra) — owns `crates/zug-platform/src/autostart.rs`, `crates/zug-app/src/autostart.rs`, `lab/scenarios/core-12.toml`
- **Next Plan:** Review/merge Batch 7, wire `CALC`/`APPS`/`HUD`/`CORE-05/06/07` integrations into `zug-app`, then dispatch Batch 8 (`SRCH-04/05/10` Action Panel + Favorites + `CORE-17/22/09/10/11`).
