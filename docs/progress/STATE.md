# Current Progress State

- **Updated:** 2026-11-16 19:59
- **Current Phase:** Phase 1 closeout + Phase 2 (`CLIP-01`, `FILE-*`) entry
- **Done (35):** `LAB-01`..`LAB-10`, `CORE-03`..`CORE-08`, `CORE-16`, `CORE-17`, `CORE-21`, `SRCH-01`, `SRCH-02`, `SRCH-03`, `CALC-01`..`CALC-04`, `APP-01`..`APP-09`
- **Merged & In Review / Pending Consolidation:** `DATA-01` (`lab/scenarios/data-01.toml` pending config-RPC), `CORE-12`, `CORE-22`, `SRCH-04`, `SRCH-06`, `SRCH-08`, `SRCH-09`, `SRCH-10`, `SRCH-13` (code merged on `main`, awaiting Batch 10 `shell-wire` GPUI LauncherView/Settings UI wiring)
- **Blocked (Code merged on `main`, awaiting human smoke check):** `CORE-01`, `SRCH-07` (`Alt+Space` / per-command hotkeys — Raycast-closed real-Windows verification recorded in `docs/progress/NEEDS-USER.md`)
- **In Flight (Batch 10 — 4 Muse Ember Max, strictly disjoint paths):**
  - `[CLIP-01]` (`Clipboard capture all formats`, Muse -> Sol Oracle review) — owns `crates/zug-clip/**`, `lab/scenarios/clip-01.toml`
  - `[SRCH-05, SRCH-11, SRCH-12, SRCH-16]` (`Suggestions`, `Search history`, `Quick-select Ctrl+1..9`, `Command management`, Muse) — owns `crates/zug-search/**`, `lab/scenarios/srch-{05,11,12,16}.toml`
  - `[CORE-12, CORE-22, SRCH-04, SRCH-06, SRCH-10, SHELL-WIRE]` (`LauncherView` overlays/cards/Settings opening + datetime search detect, Muse) — owns `crates/zug-app/src/{lib,main,lab,search,settings,window_lifecycle}.rs`, `lab/scenarios/{core-12,core-22,srch-04,srch-06,srch-10}.toml`
  - `[CORE-09, CORE-10, CORE-11, CORE-13, CORE-20, CORE-23]` (`Animations`, `Appearance`, `Interface size`, `Tray`, `Watchdog`, `Inactivity pop-to-root`, Muse) — owns `crates/zug-platform/src/{appearance,tray,watchdog}.rs`, `crates/zug-app/src/{animations,appearance,scale,tray,watchdog,inactivity}.rs`, `lab/scenarios/core-{09,10,11,13,20,23}.toml`
- **Next Plan:** Review/merge Batch 10 (oracle-review `CLIP-01`), close out Phase 1 Core/Search/Settings/Calc (`CORE-02`, `CORE-14`, `CORE-15`, `CORE-19` next), and scale Phase 2 (`FILE-*`, `CLIP-02+`, `WIN-*`, `SYS-*`).
