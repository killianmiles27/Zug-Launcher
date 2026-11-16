# Current Progress State

- **Updated:** 2026-11-16 18:57
- **Current Phase:** Phase 1 (Core shell + Search + Apps + Calculator)
- **Done (23):** `LAB-01`..`LAB-10`, `CORE-03`..`CORE-08`, `CORE-16`, `CORE-21`, `SRCH-01`, `SRCH-02`, `SRCH-03`, `CALC-01`, `CALC-02`
- **Merged & In Review / Pending Wiring:** `DATA-01` (`lab/scenarios/data-01.toml` pending config-RPC)
- **Blocked (Code merged on `main`, awaiting human smoke check):** `CORE-01` (`Global launcher hotkey` — Raycast-closed `Alt+Space` run recorded in `docs/progress/NEEDS-USER.md`)
- **In Flight (Finishing Batch 7):**
  - `[APP-01, APP-02]` (`Win32+MSIX app indexer + 64px cached icons`) — Codex Terra (`term_7335d244`) in `app-01-indexer`, finishing `cargo xtask check`
- **Next Plan:** Merge `[APP-01, APP-02]`, wire live `zug-calc` card + `CORE-05/06/07/21` hooks into `zug-app`, then dispatch Batch 8 (`SRCH-10` Action Panel + `SRCH-04` Favorites + `CORE-17` IME + `CORE-22` Settings / `CORE-12` autostart).
