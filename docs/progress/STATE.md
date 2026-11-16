# Current Progress State

- **Updated:** 2026-11-16 19:31
- **Current Phase:** Phase 1 closeout + Batch 9 / Phase 2 (`CLIP-01`, `APP-08`) entry
- **Done (29):** `LAB-01`..`LAB-10`, `CORE-03`..`CORE-08`, `CORE-16`, `CORE-17`, `CORE-21`, `SRCH-01`, `SRCH-02`, `SRCH-03`, `CALC-01`, `CALC-02`, `APP-01`, `APP-02`, `APP-03`, `APP-05`, `APP-09`
- **Merged & In Review / Pending Consolidation:** `DATA-01` (`lab/scenarios/data-01.toml` pending config-RPC), plus Batch 8 code merged on `main` awaiting Consolidation (`[CORE-12, CORE-22, SRCH-04, SRCH-06, SRCH-10, APP-04]`)
- **Blocked (Code merged on `main`, awaiting human smoke check):** `CORE-01` (`Global launcher hotkey` — Raycast-closed `Alt+Space` run recorded in `docs/progress/NEEDS-USER.md`)
- **In Flight (Batch 9 + Batch 8 Consolidation — 4 Muse + 1 Terra, strictly disjoint paths):**
  - `[SRCH-07, SRCH-08, SRCH-09, SRCH-13]` (`Per-command hotkeys`, `Command arguments`, `Fallback commands`, `URL detection`, Muse) — owns `crates/zug-search/**`, `lab/scenarios/srch-{07,08,09,13}.toml`
  - `[CALC-03, CALC-04]` (`Currency conversion`, `Time zones & dates`, Muse) — owns `crates/zug-calc/**`, `lab/scenarios/calc-{03,04}.toml`
  - `[APP-06, APP-07, APP-08]` (`File location/properties`, `Uninstall`, `Quit/force quit/restart`, Muse) — owns `crates/zug-apps/**`, `lab/scenarios/app-{06,07,08}.toml`
  - `[CLIP-01]` (`Clipboard capture all formats`, Muse -> Sol Oracle review) — owns `crates/zug-clip/**`, `lab/scenarios/clip-01.toml`
  - `[CORE-12, CORE-22, SRCH-04, SRCH-06, SRCH-10, APP-04]` (`Batch 8 Consolidation`, Codex Terra) — owns `crates/zug-platform/src/autostart.rs`, `crates/zug-lab/src/state.rs`, `crates/zug-app/src/{lib,main,lab,search,settings,window_lifecycle}.rs`, plus those 6 scenarios/specs
- **Next Plan:** Merge Consolidation + close 6 Batch 8 features (`-> 35 done`), merge Batch 9 + run `zug-oracle` review on `CLIP-01`, then dispatch remaining Phase 1 (`CORE-02`, `CORE-09/10/11/13/14/19/20/23`, `SRCH-05/11/12/16`) and advance Phase 2 (`FILE-*`, `CLIP-02+`, `WIN-*`, `SYS-*`).
