# Coordinator Decisions Log

One line per non-obvious decision: `date | ID | decision | why`.

- `2026-11-16` | `BOOTSTRAP` | Use `gpui = "0.2.2"` (`default-features = false`) + `/MANIFEST:EMBED` Common-Controls v6 in `crates/zug-app/build.rs` | Published crate avoids Zed git checkout and `rc.exe`; v6 manifest fixes `STATUS_ENTRYPOINT_NOT_FOUND` on `comctl32!TaskDialogIndirect`.
- `2026-11-16` | `LAB-01` | Pin token font family (`Segoe UI Variable Text`) with `font.bundled=false` for now | No font binary ships in `assets/fonts/` yet; embedding lands with text UI features.
- `2026-11-16` | `LAB-07, LAB-09` | Set `LAB-09` `depends_on: [LAB-01]` and `LAB-07` `depends_on: [LAB-01, LAB-10]` | Ensures bootstrap order (skeleton → `LAB-01` → `LAB-09`/`LAB-10` → `LAB-07`) and lets `LAB-07` reuse `LAB-10` fixtures.
