# Current Progress State

- **Updated:** 2026-11-16 20:42
- **Current Phase:** Phase 2 (`CLIP-*`, `APP-*`, `FILE-*`, `WIN-*`, `SYS-*`)
- **Done (53):** `LAB-01`..`LAB-10`, `CORE-03`..`CORE-11`, `CORE-13`, `CORE-16`, `CORE-17`, `CORE-20`, `CORE-21`, `CORE-23`, `SRCH-01`..`SRCH-03`, `SRCH-05`, `SRCH-11`, `SRCH-12`, `SRCH-14`..`SRCH-17`, `CALC-01`..`CALC-04`, `APP-01`..`APP-09`, `CLIP-01`..`CLIP-03`, `CLIP-05`, `CLIP-06`
- **Merged & In Review / Pending Shell Wiring:** `DATA-01` (`lab/scenarios/data-01.toml` pending config-RPC), `CORE-12`, `CORE-22`, `SRCH-04`, `SRCH-06`, `SRCH-08`, `SRCH-09`, `SRCH-10`, `SRCH-13` (code merged on `main`, `shell-wire` completing GPUI wiring)
- **Blocked (Code merged on `main`, awaiting human smoke check):** `CORE-01`, `SRCH-07` (`Alt+Space` / per-command hotkeys — Raycast-closed real-Windows verification recorded in `docs/progress/NEEDS-USER.md`)
- **In Flight (Batch 10 closeout + Batch 12 — 4 Muse Ember Max, strictly disjoint paths):**
  - `[CORE-12, CORE-22, SRCH-04, SRCH-06, SRCH-10, SHELL-WIRE]` (`LauncherView` overlays/cards/Settings opening, Muse) — running `cargo xtask check` in `shell-wire`
  - `[CLIP-04, CLIP-07, CLIP-08, CLIP-09, CLIP-10, CLIP-11]` (`Clipboard History view`, `Sequential paste`, `Pin/rename/edit/delete`, `OCR`, `QR`, `Save as snippet/AI`, Muse) — owns `crates/zug-clip/**`
  - `[APP-10]` (`Browser profiles as separate entries`, Muse) — owns `crates/zug-apps/**`
  - `[CALC-05]` (`Weather / flights / travel time`, Muse) — owns `crates/zug-calc/**`
- **Next Plan:** Close `shell-wire` (`-> 58+ done`) and Batch 12 (`-> 66+ done`), scaffold `zug-win` + `zug-sys` + `zug-index`, and drive Phase 2 (`WIN-*`, `SYS-*`, `FILE-*`, `CLIP-12`, `CORE-02`, `CORE-14`, `CORE-15`, `CORE-19`).
