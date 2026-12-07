# Zug Launcher vs. Raycast — Deep Evaluation & Fix Backlog

> **Audited Commit:** `b4fcfa7` (`main`, 2026-12-06 — *Merge feat/blue-raycast-overhaul*)  
> **Audit Date:** 2026-12-07  
> **Purpose:** Comprehensive, citation-backed gap analysis of Zug Launcher vs. Raycast across Speed, UI/Glass, Icons, Smoothness/Motion, Ergonomics, Features, and QA — structured as an actionable master backlog for future coding agents.  
> **Detailed Raw Audit Reports (local gitignored):** `.herdr-evidence/eval-ui-icons-motion.md`, `.herdr-evidence/eval-speed-perf.md`, `.herdr-evidence/eval-features-wiring.md`, `.herdr-evidence/eval-qa-harness.md`

---

## 1. Executive Scorecard

Zug at `b4fcfa7` has a **credible Windows search-and-launch core (~18 genuinely working features)**, surrounded by **~39,850 lines (~23% of the 171k-line workspace) of built, unit-tested Rust that no user action can reach**, several **broken or misleading UI surfaces**, and a **QA gate (`cargo xtask check`) that cannot see the real desktop app**.

| Domain | Score vs. Raycast | Summary |
|---|---|---|
| **Speed & Latency** | **5 / 10** | Fast core engine, undermined by 12 ms hidden poll loop (83 wake-ups/s), `DwmFlush()` inside show path, working-set trim on hide, and ranker bypassing `PreparedCatalog` every keystroke. |
| **UI, Glass & Windowing** | **5.5 / 10** | Blue Raycast palette restored, but `glass_root` paints an opaque canvas over DWM Acrylic (no translucency, no drop shadow); **Compact Mode is broken** (region cleared 1 tick after show); `zug-ui` has **0 components** and 353 raw `px()` leaks. |
| **Icons** | **4.5 / 10** | Real `.ico`/MSIX icons work for standard desktop apps only; browser profiles are stuck as monograms; **all files show a folder icon** (`file_icon` has 0 callers); all clipboard rows share 1 glyph; all Windows Settings rows share 1 gear; Action Panel glyphs misfire. |
| **Smoothness & Ergonomics** | **3.5 / 10** | `animations.rs` is ~95% dead code (only 1 inline 110 ms open fade). Action Panel & all 5 sub-views have **0 click handlers**. Clicking a selected root row **does nothing and shows a fake `"Launched: X"` toast**. Search bar is painted `div`s (no ←/→, Home/End, Ctrl+A, IME, or scroll-to-selection). |
| **Features ("Things You Can Do")** | **4 / 10** | Strong launcher tier (apps, 64 system commands, ~109 WM snaps, 212 Settings deep links, calc, Quick AI streaming, basic clipboard). Missing/unwired: Extensions & Store (`zug-ext`), Window Switcher (advertised row runs dry-run stub), AI Chat history/tools/MCP, Notes/Snippets CRUD, whole-disk file search, and 13 `zug-win` modules. |
| **QA & Self-Verification** | **3 / 10** | `180/180 done` and green `cargo xtask check` are structurally blind: lab runs with `desktop: None`, `ui-lint` lints a synthetic 40-node tree (even on Settings), perf times RPC mutex locks instead of Win32 show, and `lab/golden/` is empty. |

---

## 2. Track 1 — P0 Outright Bugs, Lying UI & Broken Core Interactions (Fix First)

These are high-impact bugs where the app actively misleads the user or breaks basic interactions.

### 1.1 Root Row Click-to-Launch Lies & Does Nothing
- **Bug:** Clicking an already-selected root row calls `state.press_key("enter")` (`crates/zug-app/src/ui_root.rs:616-618`), which hits the lab state machine (`crates/zug-lab/src/state.rs:389-403`) and pushes a fake `"Launched: <Title>"` toast without calling `desktop_exec`.
- **Fix:** Route desktop row click-on-selected directly to `LauncherView::activate_selected_row` (same path as desktop `Enter`).
- **Verify:** Clicking a selected app/command in desktop mode actually launches/executes it and hides the launcher.

### 1.2 Compact Mode Clipping Is Undone 1 Tick After Show
- **Bug:** Pre-show `SetWindowRgn` clips to 64 px (`crates/zug-app/src/main.rs:186-195, 719-727`), then on the very first visible poll tick (8–12 ms later) `visible_clip_height()` requires `snapshot.view == "root"` (`crates/zug-app/src/lib.rs:589-609`), while `LabAppState` only emits `"launcher"` or `"actions"` (`crates/zug-lab/src/state.rs:503-514`). That clears `SetWindowRgn` back to 474 px (`main.rs:925-933`), exposing a 418 px Acrylic rectangle below the compact bar.
- **Secondary compact bugs:**
  - Favorites are force-enabled in compact mode (`lib.rs:225-231, 579-585`), making `ui_root::compact_shell` 101 px tall (`56 + 1 + 44`, `ui_root.rs:84-92`) against a 64 px clip target.
  - `CreateRectRgn` (`crates/zug-platform/src/window_lifecycle.rs:424-437`) clips the 12 px rounded bottom corners flat — use `CreateRoundRectRgn`.
  - `Ctrl+K` in compact mode renders `root_shell`, but `visible_clip_height()` ignores `actions_open`.
  - Delete dead duplicate `window_mode::compact_shell` / `favorites_strip` (`window_mode.rs:511-579`).
- **Fix:** Match `"launcher"` (or unify view string to `"root"`), compute clip height from the actual painted compact card height (respecting `show_favorites_in_compact` and `actions_open`), and use a rounded region matching `window_radius`.

### 1.3 "Switch Windows" Advertised Row Is a Dry-Run Stub
- **Bug:** `Switch Windows` is searchable in root (`desktop_catalog.rs:688-706`, `zug-wm/src/commands.rs:615-623`), but pressing Enter hits `WmAction::OpenSwitcher => Ok(ApplyOutcome::dry_run(...))` (`commands.rs:1944-1946`), toasts `"Dry run: Switch Windows"`, and hides the launcher — while 431 lines of working MRU fuzzy switcher (`crates/zug-wm/src/switcher.rs`) have 0 callers.
- **Fix:** Wire `OpenSwitcher` to a real Switch Windows sub-view backed by `zug_wm::switcher` (live window list, app icons, fuzzy filter, Enter to focus, `Ctrl+K` for Minimize/Close/Fullscreen).

### 1.4 Action Panel (`Ctrl+K`) Has 13 Dead-End Actions & Zero Mouse Support
- **Bug:** `lib.rs:969-1048` only dispatches `"copy"`, `"toggle-favorite"`, `"copy-*"`, and primary/`"run"`. All other 13+ actions (`open-new-window`, `reveal`, `quit`, `open-with*`, `move-to-bin`, `rename`, `edit-command`, `open-setting`, `reset-setting`, `convert-eur/gbp/usd`, `open-calculator`) fall through to `"Action '...' isn't available here yet"` (`lib.rs:1043-1047`).
- **Also:** `ui_actions.rs` has **0 `on_click` handlers**, `overflow_hidden` with a 12-row cap, and `"Copy ›"` executes the first child instead of opening a submenu (`lib.rs:972-994`).
- **Also:** `Ctrl+K` is completely swallowed in all 5 sub-views (`lib.rs:1630-1662`).
- **Fix:**
  - Wire dead action IDs to their already-built engines: `quit` → `zug_apps::quit`, `uninstall` → `zug_apps::uninstall`, `open-new-window` / `run-as-admin` → `zug_apps::launch::{launch_new_instance, run_as_admin}`, `reveal` / `open-with*` / `move-to-bin` / `rename` → `zug_index::actions::ACTION_*`, `convert-*` → `zug-calc`.
  - Wire `is_secondary_activate` (`Ctrl+Enter` / `Ctrl+Shift+Enter`) in `desktop_shell.rs:1963-1967` before `Activate`.
  - Add `on_click`, hover-select, scroll support, working submenu drill-in, and route `Ctrl+K` into every sub-view.

### 1.5 Notes & Snippets: False `"Press Ctrl+N"` Hints, Split-Brain Store & Copy-Instead-of-Paste
- **Bug:** Notes (`ui_subviews.rs:1158`, `desktop_shell.rs:1100`) and Snippets (`ui_subviews.rs:1289`) tell users `"Press Ctrl+N to create..."`, but `Ctrl+N` is not mapped in `map_key_down` (`desktop_shell.rs:1963-1998`). Both views are read-only.
- **Bug:** Snippets view reads only `%LOCALAPPDATA%\Zug\snippets.db` (`desktop_shell.rs:1146-1152`), while the expander reads `snippets.db` + `snippets.toml` (`desktop_hooks.rs:2464-2494`).
- **Bug:** Pressing `Enter` in Emoji (`lib.rs:1285-1312`), Snippets (`lib.rs:1420-1445`), and Notes (`lib.rs:1353-1380`) copies to clipboard instead of pasting into `target_hwnd` (despite `desktop_exec::paste_clipboard_item` already existing).
- **Fix:** Implement in-app Create/Edit/Delete for Notes & Snippets (using existing `SnippetStore::create` and notes dir writes), unify Snippets view + expander storage, and paste-on-Enter for Emoji and Snippets.

### 1.6 Clipboard History: Decorative Filter Bar, No Management Verbs, Unbounded DB
- **Bug:** `clipboard_filter_bar` (`ui_subviews.rs:374-392`) has 0 click handlers, and `desktop_shell.rs:1270` hard-codes `KindFilter::All`.
- **Bug:** No pin, delete, clear-all, rename, paste-as-plain-text, image preview, OCR, or QR (`zug_clip::{edit, ocr, qr, retention, sequence, snippet_ai}` all have 0 callers).
- **Bug:** `ClipboardStore::prune_older_than` (`zug-clip/src/store.rs:262`) is never called in production — the DPAPI-encrypted DB grows forever.
- **Fix:** Make filter pills interactive (click + keyboard shortcut), wire `Ctrl+K` actions (Paste, Paste Plain, Copy, Pin, Delete, Clear, OCR), render real image thumbnails (`gpui::img`), and schedule `prune_older_than` in the capture thread.

---

## 3. Track 2 — Speed, Latency & Startup Performance

### Current Measured State (`cargo xtask perf`, debug, ephemeral lab)
- `hotkey_to_visible_ms_p95`: `0.028 ms` (budget `16 ms`) — **FAKE**: times RPC mutex lock (`crates/zug-lab/src/rpc.rs:170-181`), never `ShowWindow`/`DwmFlush`. Real derived p95: **~27–30 ms @ 60 Hz**.
- `keystroke_to_results_ms_p95_10k`: `0.014 ms` (budget `8 ms`) — **FAKE**: `n=1`, fixture catalog over pipe, skips desktop ranker bugs.
- `idle_ram_mb_total` (private): **`94.85 MiB`** (budget `60 MiB`) — **OVER BUDGET**.
- `cold_start_ms`: **`419.25 ms`** (budget `200 ms`) — **OVER BUDGET** (and lab skips synchronous desktop app discovery).

### Actionable Perf Fixes
1. **Delete the 12 ms hidden / 8 ms visible poll loop** (`crates/zug-app/src/main.rs:44-45, 497-522, 588-629`):
   - Replace polling with event-driven wakeup (`WaitForMultipleObjects` / async channel `recv` for hotkey, tray, hooks, focus-loss via `SetWinEventHook`). Eliminates 83 wake-ups/s idle and ~11 ms p95 queue delay.
   - Replace the 2 s `config.toml` `metadata()` poll (`main.rs:646-651`) with the already-built `zug_config::watcher::ConfigWatcher`.
   - Revisit `HIDE_TOGGLE_DEBOUNCE = 80 ms` (`main.rs:55, 607-610`) so fast Alt+Space toggles don't feel sticky.
2. **Remove `DwmFlush()` from the show critical path** (`crates/zug-platform/src/window_lifecycle.rs:350-390`):
   - Let the pre-warmed frame present naturally; keep `DwmFlush` only as an out-of-band measurement probe.
   - Cache window bounds across shows instead of calling `place_and_resize` + `SetWindowPos` × 2 on every show when monitor/rect is unchanged (`main.rs:135-158`).
3. **Stop trimming the working set on every hide** (`crates/zug-platform/src/window_lifecycle.rs:144-154`):
   - Remove `SetProcessWorkingSetSize(-1, -1)` — it causes page-in faults on next show while doing nothing for `private_mb`.
4. **Fix desktop ranking hot path** (`crates/zug-app/src/desktop_catalog.rs:397-405`, `crates/zug-search/src/rank.rs:128-130`):
   - Add `PreparedCatalog::rank_with_store(query, limit, store, now)` so `prepared: Some(&self.fields)` and `limit: budget` (30) are used instead of `prepared: None, limit: usize::MAX`.
   - Use `rusqlite::CachedStatement` in `crates/zug-search/src/store.rs:272-320`, add an index on `frecency_uses(item_id)` + retention pruning, and wrap `record_pick` (`store.rs:195-220`) in a single SQLite transaction (off the UI thread).
   - Avoid double-scoring in `frizbee_gate` (`rank.rs:198-212, 558`) or reuse buffer allocations.
5. **Move app discovery off the startup critical path + wire live app watcher**:
   - In `main.rs:339-418`, register the hotkey and open the pre-warmed window immediately with built-in commands, populate apps asynchronously, and wire `zug_apps::watcher` (`crates/zug-apps/src/watcher.rs`) for live install/uninstall updates.
6. **Replace per-keystroke OS thread spawn for file search** (`desktop_shell.rs:1587-1600`):
   - Use a single reusable debounced background worker thread with generation cancellation.
7. **Fix `xtask perf` to measure the real product**:
   - Instrument real `WM_HOTKEY` → `Present` QPC latency on the desktop show path, and make `perf --smoke` (`xtask/src/perf.rs:82-100`) fail on RAM and cold-start overruns instead of downgrading them to warnings.

---

## 4. Track 3 — Visual Polish, Glass, Icons, Motion & Ergonomics

### 4.1 Real Translucent Blue Glass & Design Source-of-Truth
- **Bug:** `glass::glass_root` (`crates/zug-app/src/glass.rs:124-141`) paints an opaque `palette.bg` canvas with no shadow, no top blue specular rim, no sheen, and no grain — hiding Win11 DWM Acrylic completely.
- **Bug:** `DESIGN.md:1-12` and 6 source file headers still describe Birch Paper / Moonlit Pine ("no blur, no fake glass"), contradicting `docs/spec/design-tokens.toml` and `AGENTS.md §8`.
- **Fix:** Paint translucent `window_tint` alpha over DWM Acrylic/Mica, add the subtle top blue specular rim + outer drop shadow, and update `DESIGN.md` and stale headers to Zug Midnight Blue / Crisp Ice. Remove dead Newsreader TTF assets (`assets/fonts/Newsreader-*.ttf`, 4 files unused).

### 4.2 Icons Overhaul (Match Raycast Quality)
- **Wire `app_icons::file_icon`** (`crates/zug-app/src/app_icons.rs:180-209`, currently 0 callers) into root file rows and File Search rows so files show real Windows file-type icons instead of `folder.svg` (`icons.rs:236-247`).
- **Fix browser-profile app icons:** Key `app_icons::get` on the executable path / AUMID rather than the row ID containing `--profile-directory=...` (`zug-apps/src/index.rs:293-299`, `app_icons.rs:122-127`).
- **Round & size app icons properly:** Draw app icons at `22–24 px` with rounded corner clipping (`overflow_hidden` + radius) so square `.ico` bitmaps don't show hard corners (`ui_root.rs:687-697`).
- **Fix Action Panel icon mapping** (`ui_actions.rs:165-190`): stop mapping `open`/`run`/`open-new-window` to a magnifier and `delete`/`move-to-bin` to a file icon.
- **Per-type Clipboard icons & image thumbnails** (`ui_subviews.rs:494-512`) instead of the same clipboard SVG on every row.
- **Per-category Windows Settings icons** (`icons.rs:266-272`) instead of the same gear on all 212 rows, and reconcile the two divergent settings icon maps (`icons.rs:348` vs `settings.rs:903`).
- **Lab fixture icons:** Stop skipping real/fixture icons in lab mode (`ui_root.rs:683-686`) so QA screenshots test real icon rendering rather than letter monograms.

### 4.3 Smoothness & Real Animations
- **Bug:** `animations.rs` (~500 lines dead) and `window_mode::HeightAnimator` have 0 production callers; only a 110 ms open fade and two 90 ms pop-ins exist inline in `lib.rs:1984-2026`.
- **Fix:** Wire one display-refresh-paced motion driver (not hard-coded 60 Hz steps) into `LauncherView::render` for:
  - Open scale (`0.97 → 1.0`) + fade (`110 ms`) without empty-glass first frame flash.
  - Close fade (`80 ms`) before `ShowWindow(SW_HIDE)`.
  - Smooth selection highlight glide (`80 ms`).
  - Compact ↔ Expanded height spring (`180 ms`).
  - Caret blink (`ui_root.rs:177-190`) and scheduled repaint on toast expiry (`hud.rs:267-279`, `lib.rs:2135`).
  - Respect `reduced_motion` everywhere.

### 4.4 Mouse, Keyboard, Scroll & Text Input Parity
- **Add `on_click` + hover-select** to Action Panel (`ui_actions.rs`), all 5 sub-views (`ui_subviews.rs`, including `back_chip()`), root footer pills (`ui_root.rs:935-1020`), and Calculator card (`ui_calc.rs`). Make hover move selection so hover and keyboard selection never coexist on two different rows.
- **Add `ScrollHandle` + `scroll_to` on selection change** in the root list (`ui_root.rs:363-380`, `DESKTOP_DISPLAY_ROWS = 30`) so Down arrow never walks off-screen.
- **Upgrade search bar to a real text input** (`ui_root.rs:218-300`): support `←`/`→`, `Home`/`End`, `PageUp`/`PageDown`, `Ctrl+A`/`C`/`X`/`Z`, mouse caret placement/selection, `Ctrl+N`/`Ctrl+P` list nav, and wire `ime.rs` (831 lines, 0 callers) + `a11y.rs` (456 lines, 0 callers).
- **Fix Settings keyboard bugs:** Stop `Tab` in Settings from opening Quick AI (`lib.rs:1663-1672`) and make `Enter` activate focused Settings controls (`lib.rs:1697-1701`).
- **Wire `scale.rs` (463 lines, 0 callers)** so **Interface Size** scales typography and layout metrics instead of only resizing the physical window frame (`main.rs:120-126`).
- **Wire `placement::on_dpi_changed` / `relayout_for_dpi`** (`placement.rs:242-252`), pass configured monitor/scale into `prewarm_window_options` (`window_lifecycle.rs:374`), obtain raw `HWND` directly from GPUI instead of a one-shot title lookup (`main.rs:398`), and wire `window_gap_px`.

### 4.5 Extract `zug-ui` Component Library & Break Up Monoliths
- Extract `ListRow`, `SearchBar`, `Footer`, `Keycap`, `Hairline`, `Caret`, `ActionPanel`, `SplitPane`, `SettingsCard`, `EmptyState`, `Toast` into `crates/zug-ui/src/`.
- Eliminate the **353 raw `px()` literals** (193 in `ui_quick_ai.rs` alone) and duplicate `hairline`/`mono_keycap`/`caret` implementations.
- Split `settings.rs` (2,932 L), `lib.rs` (2,781 L), `desktop_shell.rs` (2,723 L), `desktop_hooks.rs` (3,118 L), `desktop_exec.rs` (2,066 L), `ui_quick_ai.rs` (1,632 L), and `ui_subviews.rs` (1,566 L) into focused `≤600`-line modules.

---

## 5. Track 4 — Wiring the ~40,000 Lines of Dead / Unwired Features (Raycast Parity)

Nearly 23% of the workspace is implemented and unit-tested in crates but has **0 callers in `zug-app`**. Wire in priority order (or explicitly prune/reopen specs for anything intentionally deferred):

| Priority | Unwired Crate / Modules | Lines | User-Facing Raycast Capability Missing Today |
|---|---|---:|---|
| **P0** | `zug-wm::switcher` | 431 | **Switch Windows** (MRU fuzzy window switcher; currently a dry-run stub). |
| **P0** | `zug-apps::{quit, uninstall, file_location, watcher}` | 1,876 | **Quit App / Uninstall / Show in Explorer / Live app refresh** on install. |
| **P0** | `zug-index::actions` (14/15 actions) + `preview` | 1,483 | **File actions** (Reveal, Recycle, Rename, Open With, Terminal/VS Code) + **Quick Look preview**. |
| **P0** | `zug-index` (`zug-indexer.exe`) + `zug-setup` | 6,940 | **Whole-disk instant MFT/USN file search** (currently 3-folder depth-5 60s walk) + real installer. Also fix prefix-only `LIKE 'x%'` query limitation in `zug-index/src/protocol.rs:248-280`. |
| **P1** | `zug-search::{recent, suggestions, fallbacks, management, args, urls, colors, folder_browser, history}` | 3,437 | **Empty-state Suggestions/Recents**, **Fallback web search** (`Search Google for...`), **Command enable/disable & arguments**, **Inline folder browse**, **URL & Color detection**. |
| **P1** | `zug-ai::{chat_store, markdown, usage, picker, quick_fix, screen_intent, agent, tools, mcp}` | 5,701 | **Persistent AI Chat history**, full markdown rendering, **AI Commands / Quick Fix on selected text**, usage meter, **Tools / Agent / MCP**. |
| **P1** | `zug-win::{selection, run, scripts, browser}` + `zug-links::{favicon, tabs}` | 2,700 | **Selected-text & Explorer selection**, **Run (`Win+R`)**, **Script Commands (`@raycast`)**, **Browser tab search**, quicklink favicons. |
| **P1** | `zug-config::{sync, raycast_import, theme, watcher}` | 2,440 | **Working Cloud Sync** (toggle currently no-op), **Import from Raycast**, **Custom themes**, live config watcher. |
| **P1** | `zug-clip::{retention, ocr, qr, edit, sequence, snippet_ai}` + `zug-snip::import_export` | 1,981 | **Clipboard retention pruning**, OCR, QR, rename, paste sequentially, **Snippet import/export**. |
| **P1/P2** | `zug-ext` (entire crate — 9 modules) | 9,503 | **Extensions runtime, Raycast compat layer, OAuth, Extension Store** (add to `zug-app/Cargo.toml` or honestly remove Settings stub & reopen `EXT-*` specs). |
| **P2** | `zug-win::{games, calendar, translator, dictation, screenshots, focus_session, auto_quit, hosts_block}` | 4,408 | **Games launcher, Calendar, Translator, Dictation, Screenshots OCR, Focus sessions, Auto-quit, Hosts blocker**. |
| **P2** | `zug-wm::{grid, custom, config}` + `execute_session` | 815 | **Window grid overlay**, custom layouts/gaps, and refreshing real virtual-desktop state before switching (`commands.rs:2142-2168`). |

Also wire **Update apply/restart** (`desktop_exec.rs:1304-1331` currently checks only) and clean up **Settings** (remove the 20 hidden empty `FeaturePage` placeholders and dead `"Managed outside this window"` stubs until backed by real UI).

---

## 6. Track 5 — Fix the QA & Lab Harness (Prevent False Green Gates)

Without fixing the gate, regressions and dead features will continue to pass `cargo xtask check`:

1. **Unify Lab & Desktop Shell (`desktop: None` → injected `Platform` trait):**
   - Stop instantiating `LauncherView::with_app_state` with `desktop: None` (`crates/zug-app/src/lab.rs:196`, `lib.rs:249`). Mount the real desktop view, desktop catalog (with fixture backend), all sub-views, Quick AI, Action Panel, real/fixture icons, and key/click handlers inside lab mode.
2. **Make `xtask ui-lint` inspect real GPUI rendered bounds:**
   - Replace the synthetic 40-node constant projection (`crates/zug-lab/src/layout.rs:207`, `xtask/src/ui_lint.rs:726`) with real GPUI element/hit-box/bounds export.
   - Lint **both dark (`[color_dark]`) and light (`[color]`)** palettes (currently `[color_dark]` is never checked).
   - Ensure Settings, Action Panel, Compact Mode, and every sub-view export their own real trees (never the root search tree).
3. **Tie capture staleness to `LabAppState::version`:**
   - Bump `DIRTY_GEN` (`crates/zug-app/src/capture.rs:78`) on every state mutation (`open`, `type`, `key`, `action`, `close`) so `shot` cannot return a cached previous frame with `ok: true`.
   - Assert distinct frame pixel hashes across state transitions and bless real goldens in `lab/golden/` (currently empty).
4. **Make `cargo xtask check` exercise real surfaces:**
   - Run scenarios covering root, compact mode, Action Panel, Settings (all visible tabs), Clipboard, Files, Emoji, Notes, Snippets, Quick AI, and Switch Windows in both dark and light themes at 100% and 150% DPI.
   - Honestly update `docs/spec/INDEX.md` / feature statuses to reflect what is actually wired and verified end-to-end.

---

## 7. Verification Gate for Agents Executing This Backlog

Before claiming any track or task is done:
1. Run `RUST_TEST_THREADS=1 cargo xtask check` and confirm exit 0 with **fresh output**.
2. For UI/icon/motion/compact changes, capture **fresh** post-change dark + light screenshots of every touched surface (root, compact, Action Panel, sub-views, Settings) and verify with a cross-family visual QA critic (`codex-terra` / `claude-sonnet`) against `docs/reference/raycast-hq/`.
3. For speed/perf changes, run `cargo xtask perf` and verify real (non-synthetic) latency, RAM, and cold-start numbers.
4. For feature wiring, verify the full dispatch graph from user input (keyboard + mouse) → `zug-app` handler → crate engine → real Win32/dry-run side effect (no `"isn't available here yet"` or `"Dry run:"` stubs).
