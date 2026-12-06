# Zug Launcher — Full Overhaul Master Plan (`OVERHAUL.md`)

> **Date:** 2026-12-06  
> **Audited Candidate:** branch `feat/redesign-birch-pine-qa` (`5c7c452` + uncommitted desktop wiring edits)  
> **Goal:** Make Zug Launcher look, feel, animate, and work **as good as Raycast** — crisp, fast, smooth, native Windows 11 — **with a luminous dark-blue Raycast glass scheme** (and clean light blue-slate option), backed by real daily-driver features and honest, end-to-end visual QA on every single menu and sub-view.

---

## 1. Executive Diagnosis — Why Zug Feels Horrible & Far Behind Raycast

Despite `docs/progress/STATE.md` claiming **180 / 180 features `done`**, a full-surface UI QA pass, cross-family visual critic (`codex-terra`), and a 4-seat adversarial Roundtable (**GPT 6.2 Sol**, **Claude Opus 5.5**, **Gemini 4 Neon**, **MiniMax M4**) exposed five root failures:

1. **Wrong Aesthetic Identity (Brand Hijack):** `feat/redesign-birch-pine-qa` replaced the dark-blue translucent Raycast glass vision with flat, zero-blur (`blur_px = 0.0`) **Birch Paper (beige light default)** and **Moonlit Pine (flat dark green)**, complete with Newsreader editorial serifs, boxy 1 px mint row borders, a green Saturn logo, and pastel letter-monogram tiles (`[V][A][G][M][D]`). It looks like a flat notes app, not Raycast in blue.
2. **Broken First-Launch Placement & Mixed-DPI Rendering:** Zug opens in the wrong place and at the wrong scale because:
   - `main.rs:106, 373, 597` hard-code `MonitorTarget::Cursor`, ignoring the saved `Show Zug on` setting.
   - `main.rs:305, 319` look up the HWND by window title (`discover_main_hwnd().unwrap_or(0)`) and silently swallow placement errors (`let _ = place_on_target(...)`).
   - `placement.rs:160` (`on_dpi_changed` / `relayout_for_dpi`) is **dead code**, so GPUI 0.2.2 (`events.rs:775`) and Zug's `SetWindowPos` fight over `WM_DPICHANGED`, producing zoomed, clipped UI on 150%/200% displays (caught live in `qa/full-audit/contact-dark-root.png`).
   - `placement.rs:207` / `monitor.rs:153` test `rcWork` instead of `MonitorFromPoint`, snapping to the primary monitor whenever the cursor is over a secondary taskbar.
3. **"180/180 Done" Masks Massive Unwired & Stubbed Features:**
   - `zug-ext` (130 KB `raycast_compat.rs`, 82 KB `oauth.rs`) has **zero callers** in `zug-app` — Extensions & Store do not exist in the app.
   - `zug-ai` (`chat_store`, `agent`, `mcp`, `presets`, `usage`), `zug-wm::switcher`, and `zug-search::recent` have **zero callers** in `zug-app`.
   - Sub-views (`Clipboard History`, `File Search`, `Markdown Notes`, `Snippets`, `Emoji & Symbols`) are **Enter-only read-only lists** with `Ctrl+K` disabled, no create/edit flows, no split-pane previews (Files), no thumbnails/filters (Clipboard), and no mouse click handlers.
   - Settings hides **20 empty `FeaturePage` placeholders**, ships dead-end `"Managed outside this window"` pages (`Browser`, `Extensions`), clips bottom cards (`AI`, `Launcher`, `Applications`), and saves `Interface Size` and `Zug Hotkey` with **zero live desktop effect**.
4. **Zero Real Animations & Clunky Ergonomics:** `animations.rs` (`open_scale`, `close_alpha`, `SelectionAnimator`, `HeightAnimator`) is **dead code outside unit tests**. Selection jumps abruptly, compact→expanded snaps rigidly, the Action Panel (`Ctrl+K`) has no inline search (typing mutates the root query underneath!), no icons, no mouse clicks, and its `"Copy ›"` submenu is a dead end.
5. **QA & Lab Harness Blind Spots (False Green Gate):**
   - Lab constructs `LauncherView` with `desktop: None` (`lib.rs:205, 1874`), so **none** of the desktop sub-views, real app icons, animations, or desktop catalog commands are ever rendered in QA.
   - `xtask ui-lint` lints a **synthetic projected layout tree** (`crates/zug-app/src/layout.rs:23`, always 40 nodes even on Settings!), not real GPUI bounds — reporting "clean" while rows are visibly chopped in half.
   - `capture.rs:317` returns `OK` on stale swapchain frames (`36 / 37` dark full-audit PNGs had identical MD5 `2efbbf6c…`).

---

## 2. Official High-Resolution Raycast Reference Library

**29 verified high-resolution official Raycast screenshots** (up to `2498×2232`, from raycast.com Press Kit, Manual, v2 Launch, and Changelog) were downloaded and indexed in [`docs/reference/raycast-hq/INDEX.md`](docs/reference/raycast-hq/INDEX.md) with a visual overview at [`docs/reference/raycast-hq/contact-sheet.png`](docs/reference/raycast-hq/contact-sheet.png), supplementing the existing Raycast for Windows captures in [`docs/reference/raycast-01.png`](docs/reference/raycast-01.png)–[`raycast-09.png`](docs/reference/raycast-09.png).

Key visual north stars to match (recolored to Zug Blue):
- **Root Launcher:** `docs/reference/raycast-hq/01-root-search-dark.png` + `docs/reference/raycast-01.png` + `docs/reference/raycast-06.png`
- **Compact Mode:** `docs/reference/raycast-hq/02-compact-mode.png` + `docs/reference/raycast-05.png`
- **Action Panel (`Ctrl+K`):** `docs/reference/raycast-hq/05-action-panel.png` (floating glass card, per-action icons, dividers, semantic red destructive items, inline `Search for actions...` input)
- **Clipboard History:** `docs/reference/raycast-hq/06-clipboard-history-dark.png` (42/58 split pane, `All Types ▾` filter, date headers, real image preview, structured `Information` metadata table, floating bottom pills)
- **File Search:** `docs/reference/raycast-hq/07-file-search-dark.png` + `03-root-file-search-results.png` (split pane preview + metadata)
- **Window Switcher:** `docs/reference/raycast-hq/04-switch-windows.png`
- **Quick AI & AI Chat:** `docs/reference/raycast-hq/08-quick-ai-dark.png`, `09-quick-ai-v2.png`, `10-ai-chat.png`, `11-ai-chat-folders.png`
- **Floating Notes:** `docs/reference/raycast-hq/12-notes-dark.png`
- **Extension Store:** `docs/reference/raycast-hq/13-extension-store-dark.png`
- **Settings & Hotkey Recorder:** `docs/reference/raycast-hq/14-settings-launcher.png`, `15-settings-themes-dark.png`, `16-settings-ai.png`, `17-settings-emoji-symbols.png`, `18-hotkey-recorder.png`, `docs/reference/raycast-02.png`

---

## 3. Full Menu & Surface Visual QA Audit

### Evidence Artifacts
- **Cross-family Visual QA Critic (`codex-terra`) Verdict: `FAIL`** — [`qa/full-audit/critic-report.md`](qa/full-audit/critic-report.md)
- **Dark & Light Current UI Contact Sheets:** [`qa/shots/after/dark/contact-sheet.png`](qa/shots/after/dark/contact-sheet.png), [`qa/shots/after/light/contact-sheet.png`](qa/shots/after/light/contact-sheet.png)
- **All 11 Settings Pages Contact Sheet:** [`qa/full-audit/contact-settings-all-11-tabs.png`](qa/full-audit/contact-settings-all-11-tabs.png)
- **Live DPI Clipping & Stale Frame Evidence:** [`qa/full-audit/contact-dark-root.png`](qa/full-audit/contact-dark-root.png), [`qa/full-audit/contact-dark-menus.png`](qa/full-audit/contact-dark-menus.png)

### Every Menu / Surface Status Matrix

| Surface / Menu | Reachable in Lab? | Critic / Audit Verdict | Primary Defects Observed |
|---|---|---|---|
| **Root Launcher (Empty & Search)** | Yes | **FAIL (P0/P1)** | DPI zoom/clipping chops placeholder (`"Search for apps and com"`) & cuts 3rd row under footer in live captures; generic letter tiles instead of real icons; right-side `Application`/`Command` tags stripped; wrong pine-green/beige theme; no Suggestions/Recents on empty query. |
| **Compact Mode** | Partial | **FAIL (P0/P1)** | 418 px solid black void below bar in captures; `SetWindowRgn` applied late after show & failed updates cached; `Ctrl+K` in empty compact mode opens invisible action state. |
| **Action Panel (`Ctrl+K`)** | Yes (root only) | **FAIL (P0/P1)** | No inline `Search for actions…` (typing mutates root search underneath!); no icons, no dividers, no red destructive styling, no mouse `on_click`, capped at 12 rows; `"Copy ›"` submenu is a dead end; completely disabled in all sub-views. |
| **Calculator Card** | Yes | **WARN (P1)** | Works visually, but currency rates are stale hardcoded offline values with no `"as of"` date; lacks Raycast's copy feedback & history/sub-actions. |
| **Quick AI** | **NO (`desktop: None`)** | **UNTESTED / GAP** | Unreachable in lab QA; serif prose clashes with launcher chrome; no AI Chat window, chat history folders, presets, MCP, or usage stats wired despite existing in `zug-ai`. |
| **Clipboard History** | **NO (`desktop: None`)** | **FAIL (P0/P1)** | Unreachable in lab QA; no `All Types` dropdown, no date groupings, no image thumbnails, no Dimensions/Size/Copied metadata, no `Ctrl+K` actions (pin/delete/OCR/paste-plain), no mouse click. |
| **File Search** | **NO (`desktop: None`)** | **FAIL (P1)** | Unreachable in lab QA; flat single-column list (no 42/58 split preview or metadata pane), no `Ctrl+K` actions (Reveal in Explorer, Copy Path, Open With). |
| **Emoji & Symbols** | **NO (`desktop: None`)** | **FAIL (P1/P2)** | Unreachable in lab QA; copies instead of pasting into frontmost app; no skin-tone picker or `Ctrl+K` actions. |
| **Snippets** | **NO (`desktop: None`)** | **FAIL (P0/P1)** | Read-only viewer; permanently empty on fresh install; tells user to edit SQLite manually; no Create/Edit/Delete form; copies instead of pasting. |
| **Markdown Notes** | **NO (`desktop: None`)** | **FAIL (P0/P1)** | Read-only viewer; permanently empty on fresh install (`%LOCALAPPDATA%\Zug\notes` never created); no Create/Edit/Floating window/Send-to-AI. |
| **Switch Windows** | **NO** | **MISSING (P0)** | `zug-wm/src/switcher.rs` has 0 callers in `zug-app`; no Window Switcher view. |
| **Extension Store / Extensions** | **NO** | **MISSING (P0)** | `zug-ext` has 0 callers in `zug-app`; Settings→Extensions is a `"Managed outside this window"` stub. |
| **Settings — General** | Yes | **FAIL (P1)** | Missing Appearance/Theme/Interface Size controls (or clipped below fold); `Zug Hotkey` edits save to config but startup still registers hardcoded `Alt+Space`; no window `— ×` chrome. |
| **Settings — Launcher** | Yes | **FAIL (P1)** | `"Customize Search"` clipped at bottom behind footer with no visible scrollbar; `Show Zug on` monitor setting is ignored by `main.rs`; no Fallback Commands UI. |
| **Settings — AI** | Yes | **FAIL (P1)** | `"Keep Quick AI Chat Open"` pills clipped at bottom; provider/API key/model controls hidden below fold with no visible scrollbar. |
| **Settings — Shortcuts / Keyboard** | Yes | **FAIL (P1)** | Redundant duplicate pages (`Open Zug` + `Actions menu` repeated on both); no interactive Hotkey Recorder UI. |
| **Settings — Applications** | Yes | **WARN (P1)** | Bottom search scopes clipped at footer; no per-app alias/hotkey/disable table like Raycast. |
| **Settings — Browser** | Yes (hidden) | **FAIL (P1)** | Dead stub: `"Managed outside this window — [Back to General]"`. |
| **Settings — Extensions** | Yes (hidden) | **FAIL (P0)** | Dead stub: `"Managed outside this window — [Back to General]"`. |
| **Settings — Cloud Sync** | Yes | **WARN (P2)** | Toggle + static `"Not set"` button; no real folder picker or sync status. |
| **Settings — Advanced** | Yes | **FAIL (P1)** | `Interface size` saves to config but has **zero effect** on desktop rendering/bounds. |
| **Settings — About** | Yes | **WARN (P2)** | Exposes raw developer diagnostics (`96.1 MB virtual set`, `Lab mode`) instead of clean About + collapsible diagnostics. |
| **Settings — 20 Feature Pages** | Hidden | **MISSING (P1)** | 20 empty `FeaturePage` enum placeholders hidden by `VISIBLE_SETTINGS_PAGES` (`settings.rs:98-111`). |

---

## 4. 4-Seat Roundtable Synthesis

**Panel:** All 4 core seats answered cold from the frozen packet (`.herdr-evidence/roundtable-packet.md`):
- **Sol** (`oracle-sol`, GPT 6.2 Sol medium) — `.herdr-evidence/rt-sol.md`
- **Opus** (`oracle-opus`, Claude Opus 5.5 medium) — `.herdr-evidence/rt-opus.md`
- **Neon** (`oracle-neon`, Gemini 4 Neon medium, fresh seat) — `.herdr-evidence/rt-neon.md`
- **MiniMax** (`oracle-minimax`, MiniMax M4 max) — `.herdr-evidence/rt-minimax.md`

### Consensus Table (Verified in Repo)

| # | Finding | Seats | Repo Evidence | Action |
|---|---|---|---|---|
| **C1** | **Split lab vs desktop shell hides real app from QA** (`desktop: None` bypasses sub-views, icons, animations, desktop catalog) | Sol, Opus, Neon, MiniMax (4/4) | `lib.rs:205, 1874, 1897`; `main.rs:233`; `lab.rs:196` | Unify into ONE `LauncherView` with an injected `Platform` trait (real vs dry-run) so lab captures and lints the real desktop UI. |
| **C2** | **First-launch placement & mixed-DPI geometry are broken** (hardcoded `Cursor` target, `hwnd=0` silent no-op, dead `WM_DPICHANGED` handler, secondary taskbar fallback) | Sol, Opus, Neon, MiniMax (4/4) | `main.rs:106, 305, 319, 597`; `placement.rs:160, 207`; `window_lifecycle.rs:340`; `contact-dark-root.png` | Use raw HWND from `open_window`, resolve configured `MonitorTarget` via `MonitorFromPoint`, handle `WM_DPICHANGED` + GPUI scale cleanly, log & retry failures. |
| **C3** | **Birch Paper / Moonlit Pine deleted the dark-blue Raycast glass identity** | Sol, Opus, Neon, MiniMax (4/4) | `docs/spec/design-tokens.toml:6-90`; `zug-ui/src/tokens.rs:277, 765`; `glass.rs:1-25` | Restore **Zug Midnight Blue** translucent glass as the default theme (plus crisp Light Blue-Slate theme) and lock brand defaults in tests. |
| **C4** | **Extensions (`zug-ext`) & major `zug-ai`/`zug-wm`/`zug-search` modules have 0 callers in `zug-app`** | Sol, Opus, MiniMax (3/4) | `grep zug_ext:: crates/zug-app` → 0; `chat_store`/`switcher`/`recent` → 0 | Audit every crate against a live-entrypoint matrix; honestly reopen unwired spec IDs; wire Switch Windows, Recents/Suggestions, AI Chat, and a real extension path. |
| **C5** | **Action Panel (`Ctrl+K`) is broken & missing core Raycast UX** (no inline search, typing mutates root query, no icons/dividers/destructive red, no click, `"Copy ›"` dead end, disabled in all sub-views) | Sol, Neon, MiniMax (3/4) | `ui_actions.rs:176-335`; `lib.rs:994, 1073-1382, 1789` | Rebuild Action Panel to match `05-action-panel.png`: bottom `Search for actions…`, icons, dividers, red danger items, working submenus, click handlers, and per-sub-view actions. |
| **C6** | **Sub-views (Clipboard, Files, Notes, Snippets, Emoji) are read-only shells far behind Raycast** | Sol, Neon, MiniMax (3/4) | `ui_subviews.rs:454-1080`; `desktop_shell.rs:1019-1110` | Add split-pane previews & metadata (Clipboard + Files), in-app CRUD editors (Notes + Snippets), auto-paste into `target_hwnd` (Emoji/Notes/Snippets), and mouse clicks. |
| **C7** | **Settings is clipped, redundant, stubbed, and partly disconnected** (`Browser`/`Extensions` stubs, 20 hidden placeholders, `Interface Size` & `Zug Hotkey` no-op on desktop) | Sol, Opus, Neon, MiniMax (4/4) | `settings.rs:98-111, 1242, 1877, 2065`; `main.rs:320`; `contact-settings-all-11-tabs.png` | Wire `Interface Size` & custom hotkey to live desktop, add scrollbars + bottom padding, merge `Shortcuts`/`Keyboard`, add Appearance/Themes + Hotkey Recorder, remove or implement stubs. |
| **C8** | **Animations are dead code** (`open_scale`, `close_alpha`, `SelectionAnimator`, `HeightAnimator` unused outside tests) | Opus, Neon (2/4 + verified) | `animations.rs:164-324`; `window_mode.rs:343`; `lib.rs:1978` | Build one unified `motion` driver wired to GPUI frames (open/close scale+fade, smooth selection glide, compact↔expanded height spring, reduced-motion aware). |
| **C9** | **`ui-lint` & lab capture give false green passes** (synthetic projected layout tree; stale swapchain frames return OK) | Sol, Opus, Neon, MiniMax (4/4) | `xtask/src/check.rs:65`; `layout.rs:23`; `capture.rs:317`; `contact-dark-root.png` | Measure real GPUI rendered bounds/clipping in `ui-lint`, fail `zugctl shot` on stale frame generation, and assert distinct frame hashes in QA scripts. |
| **C10** | **Monolithic `zug-app` files + component-less `zug-ui`** (262 raw `px(`/`rgb(` sites; 2700-line monoliths) | Opus (1/4 + verified) | `lib.rs` 2739 L, `settings.rs` 2702 L, `desktop_shell.rs` 2658 L; `crates/zug-ui/src` has 0 components | Extract `zug-ui` component library (`ListRow`, `SearchBar`, `Footer`, `Keycap`, `ActionPanel`, `SplitPane`, `SettingsCard`) and split `zug-app` views into ≤600-line modules. |
| **C11** | **Compact mode has late clipping, cached failed regions, and invisible `Ctrl+K` state** | Sol, Neon (2/4 + verified) | `main.rs:379, 608, 764`; `window_lifecycle.rs:399`; `lib.rs:586, 2091` | Apply route-aware window region/size BEFORE `ShowWindow`, clear on hide, only cache successful updates, and auto-expand when `Ctrl+K` opens. |
| **C12** | **Root rows lack real app icons, right-aligned type tags, and mouse click-to-open** | Neon, MiniMax, QA Critic (3/4) | `ui_root.rs:581-612, 669-714`; `icons.rs:125-209` | Extract/cache real `.ico`/MSIX icons (with fixture icons in lab), restore right-aligned `Application`/`Command` tags, and support click-to-select + double-click/click-selected-to-run. |

### Disagreement Table (Resolved by Repo Evidence)

| # | Question | Position A | Position B | Orchestrator's Call | Why (Repo Evidence) |
|---|---|---|---|---|---|
| **D1** | Are Window Management commands (`window left`) missing from root search? | **Neon:** Missing — `window left` returns `"No results"` in `contact-sheet.png`. | **MiniMax:** Present in `desktop_catalog.rs:162`, only missing in lab mode. | **Missing in Lab, present in Desktop** | Verified `desktop_catalog.rs` registers WM commands, while lab fixture catalog (`desktop: None`) omits them. Unifying lab + desktop (C1) fixes this. |
| **D2** | Is the 418 px black area in `compact-empty.png` a live desktop bug or a capture artifact? | **Neon:** P0 UI defect — `glass_root_compact` paints a solid black box. | **QA Critic / Sol:** In lab it is pre-composition capture void (`UNKNOWN` from stills), but desktop `main.rs:379, 608` STILL applies `SetWindowRgn` late and caches failed updates. | **Both real — fix desktop timing AND lab capture** | Desktop needs pre-show region/resize sync; lab needs transparent/resized compact capture so QA actually verifies compact geometry. |
| **D3** | Should `Browser` and `Extensions` Settings tabs be built out or removed? | **Opus:** Delete placeholder stubs and reopen spec IDs honestly until real runtime lands. | **MiniMax:** Build real Store+runtime UI, or delete the tab and say so honestly. | **Remove dead stubs immediately in Phase 0/2; restore `Extensions` only when real `zug-ext` wiring lands in Phase 4** | Never ship `"Managed outside this window"` dead-end UI. |

---

## 5. Target Design System — Zug Blue Raycast Aesthetic

Replace Birch Paper / Moonlit Pine with a **Raycast-grade Dark-Blue Translucent Glass** design system (`DESIGN.md` + `docs/spec/design-tokens.toml`), matching `docs/reference/raycast-01.png` and `docs/reference/raycast-hq/01-root-search-dark.png` recolored to Zug Blue:

| Token / Dimension | Target Value (Zug Midnight Blue — Default) | Target Value (Zug Crisp Ice — Light Option) |
|---|---|---|
| **Surface / Material** | Deep obsidian-navy translucent glass (`#0B1220` @ 84% alpha) + Win11 DWM Acrylic/Mica backdrop + subtle top blue specular rim (`rgba(120,180,255,0.16)`) | Frosted cool alabaster (`#F4F7FC` @ 90% alpha) + subtle hairline border (`rgba(15,35,70,0.10)`) |
| **Window Frame** | `750 × 474` logical px (expanded), `750 × 64` (compact); outer radius `12 px`; `1 px` crisp rim border (`rgba(148,187,255,0.14)`) + soft drop shadow | Same geometry & radii |
| **Primary Accent** | Electric Cobalt / Azure (`#3B82F6` primary, `#60A5FA` highlight, `rgba(59,130,246,0.18)` soft selection tint) | Royal Blue (`#2563EB` primary, `rgba(37,99,235,0.12)` soft selection tint) |
| **Selected Row** | **Borderless** soft translucent blue-tinted pill (`rgba(96,165,250,0.14)`, radius `8 px`) — NO harsh 1 px neon box | Soft translucent blue pill (`rgba(37,99,235,0.10)`, radius `8 px`) |
| **Typography** | **Clean system/UI sans everywhere** (`Segoe UI Variable` / `Inter` — **remove Newsreader serif** from launcher & Settings!); `JetBrains Mono` strictly for keycaps, math expressions, paths, and code | Same |
| **Row Anatomy (40 px)** | `20×20` real app icon or crisp filled squircle command badge · `14 px` Medium title (`#F1F5F9`) · `13 px` muted subtitle (`#94A3B8`) · **right-aligned** type/shortcut tag (`Application`, `Command`, `12 px` `#64748B`) | Same proportions, high-contrast slate ink (`#0F172A` / `#475569`) |
| **Footer (40 px)** | Subtle `1 px` top divider (`rgba(148,187,255,0.10)`), left context pill / toast, right primary action `Open Command [↵]  |  Actions [Ctrl][K]` with clean mono keycaps | Same |
| **Motion (60/120 fps)** | Open: `110 ms` ease-out scale (`0.97 → 1.0`) + fade (`0 → 1`); Selection highlight: `80 ms` smooth vertical glide; Compact↔Expanded: `180 ms` spring height; Action Panel: `120 ms` fade+slide-up; all disabled under `reduced_motion` | Same |

---

## 6. Phased Overhaul Roadmap

### Phase 0 — Stop the Bleeding (First-Launch, DPI, Hotkey & QA Truth) [P0]
*Goal: Zug opens in the exact right spot at the exact right DPI every time, and QA tests the REAL app.*
1. **Fix First-Launch Placement & Mixed-DPI:**
   - Obtain raw `HWND` directly from GPUI's `open_window` (no racy title lookup; no `let _ =` error swallowing).
   - Resolve the user's configured `Show Zug on` (`Cursor` / `Primary` / `ActiveWindow`) using `MonitorFromPoint` / `MonitorFromWindow` (fixing secondary taskbar fallback).
   - Compute initial `WindowBounds` at 22% upper-third BEFORE showing, and wire `WM_DPICHANGED` → `relayout_for_dpi` + GPUI scale refresh cleanly.
   - Verify on 100%, 125%, 150%, and 200% multi-monitor setups.
2. **Fix Compact Mode Windowing:** Apply route-aware `SetWindowRgn` / height resize BEFORE `ShowWindow`, clear on hide, only cache successful region updates, and auto-expand when `Ctrl+K` is pressed.
3. **Wire Live Settings That Currently No-Op:** Make `Zug Hotkey` register the actual configured chord on startup & live reload, and route `Interface Size` into live scale/layout bounds.
4. **Unify Lab & Desktop Shell + Honest QA:**
   - Replace `desktop: None` with an injected `Platform` trait (real Win32 vs dry-run fixture backend) so lab mode mounts the **exact same** `LauncherView`, `DesktopShell`, sub-views, animations (via `FakeClock`), and icon pipeline.
   - Fix `capture.rs` to **fail loudly** on stale swapchain frames and verify distinct frame hashes.
   - Upgrade `xtask ui-lint` to measure **real GPUI rendered bounds & clipping** across root, Action Panel, all sub-views, and all Settings tabs at 100% and 150% DPI.

### Phase 1 — Architectural Spine & Blue Raycast Visual Overhaul [P0]
*Goal: Look and feel unmistakably like Raycast in luminous dark blue, with smooth animations.*
1. **Extract `zug-ui` Component Library & Split Monoliths:**
   - Build reusable components in `crates/zug-ui`: `GlassShell`, `SearchBar`, `ListRow`, `Keycap`, `FooterBar`, `ActionPanel`, `SplitPane`, `SettingsCard`, `EmptyState`, `Toast`.
   - Split `lib.rs` (2739 L), `settings.rs` (2702 L), and `desktop_shell.rs` (2658 L) into focused `≤600`-line modules.
2. **Switch Default Aesthetic to Zug Midnight Blue Glass:**
   - Rewrite `docs/spec/design-tokens.toml` and `DESIGN.md` to the Blue Raycast palette (dark default + crisp light option), remove `Newsreader` serif from UI chrome, restore Win11 DWM Acrylic/Mica backdrop + subtle blue specular rim, and lock brand defaults in tests.
3. **Real Icons & Balanced Row Rhythm:**
   - Render real extracted `.ico`/MSIX app icons (with realistic bundled PNGs in lab fixtures) + crisp filled Raycast-style squircle command badges; eliminate pastel letter monograms.
   - Restore right-aligned type/shortcut tags (`Application`, `Command`, hotkeys) on every root row.
   - Support mouse click-to-select + click-selected/double-click-to-run across root, sub-views, and Action Panel.
4. **Wire Real Animations (`motion` driver):**
   - Connect `open_scale` + `open_alpha`, `SelectionAnimator`, `HeightAnimator`, and Action Panel transition into `LauncherView::render` via GPUI animation frames (respecting `reduced_motion`).

### Phase 2 — Overhaul Every Menu, Action Panel & Settings [P0/P1]
*Goal: Zero dead ends, zero clipped cards, every menu feels complete and keyboard+mouse native.*
1. **Raycast-Grade Action Panel (`Ctrl+K`):**
   - Add focused bottom `Search for actions…` input (route typing to action filter while open, never to root query!).
   - Add per-action SVG icons, section dividers, semantic red destructive styling, mouse click handlers, scroll support past 12 items, and working submenu drill-in (`Copy ›` → Copy Name/Exe/Path/Deep Link).
   - Add missing Windows daily-driver actions: **Run as Administrator** (wiring existing `LaunchAction::RunAs`), **Assign Shortcut**, **Create Quicklink**, **Reveal in Explorer**.
   - Route `Ctrl+K` into **every** sub-view with context-specific action sets.
2. **Settings Overhaul (Zero Stubs, Zero Clipping):**
   - Add visible subtle scrollbars + bottom scroll padding on every tab; add `— ×` window controls in top-right header.
   - Put **Appearance (Theme picker: Midnight Blue / Crisp Ice, Backdrop, Interface Size)** directly in **General** (matching `raycast-02.png`).
   - Merge redundant `Shortcuts` & `Keyboard` into one clean page with an interactive **Hotkey Recorder** (matching `18-hotkey-recorder.png`).
   - Add **Fallback Commands** to **Launcher**, real folder picker to **Cloud Sync**, and clean **About** (diagnostics behind a collapsible toggle).
   - Delete the 20 empty `FeaturePage` placeholders and remove `"Managed outside this window"` dead stubs (`Browser`, `Extensions`) until real features back them.
3. **First-Run Onboarding & Recents/Suggestions:**
   - Wire `zug-search::recent::merge_recent` + a **Suggestions** section on empty query so day-1 launch isn't raw Start Menu alphabetical order.
   - Add clean first-run notice when `Alt+Space` conflicts (e.g., Raycast running) + tray balloon + autostart prompt.

### Phase 3 — Sub-Views to Raycast Parity [P1]
*Goal: Every built-in Raycast workflow is genuinely usable day-to-day.*
1. **Clipboard History (`06-clipboard-history-dark.png`):** 42/58 split pane, `All Types ▾` filter dropdown, date section headers, real image thumbnail previews (`gpui::img`), structured `Information` metadata table (`Type`, `Dimensions`, `Size`, `Copied`), and full `Ctrl+K` actions (Paste, Paste Plain, Copy, Pin, Delete, Clear, OCR).
2. **File Search (`07-file-search-dark.png`):** 42/58 split pane with live text/code/image preview + size/modified/path metadata + `Ctrl+K` actions (Open, Reveal in Explorer, Copy Path, Open With, Move to Trash).
3. **Snippets & Floating Markdown Notes (`12-notes-dark.png`):** Auto-create storage on first enter, add in-app **Create / Edit / Delete** forms + folders + dynamic placeholders + floating note window + Send to AI; auto-paste picked snippets/notes/emojis directly into `target_hwnd`.
4. **Switch Windows (`04-switch-windows.png`):** Wire `zug-wm/src/switcher.rs` as a first-class root command + dedicated Switch Windows sub-view with live window list, app icons, and `Ctrl+K` (Switch, Minimize, Close, Fullscreen).
5. **Calculator Polish:** Label offline currency rates with `"as of <date>"` or fetch live cached rates; add calculation history and copy-answer feedback.

### Phase 4 — AI Chat & Real Extension Ecosystem [P1/P2]
*Goal: Close the remaining headline Raycast Pro / Store feature gaps.*
1. **AI Chat & Presets (`08-quick-ai-dark.png`–`11-ai-chat-folders.png`):** Wire existing `zug-ai` (`chat_store`, `presets`, `mcp`, `usage`) into a real multi-turn AI Chat view with conversation history sidebar, model switcher, and BYOK provider setup directly visible in Settings→AI.
2. **Extensions & Store (`13-extension-store-dark.png`):** Wire one clean end-to-end `zug-ext` path (manifest discovery → root command indexing → command execution → Settings→Extensions enable/alias/hotkey management → Store browser) before re-marking `EXT-*` specs as done.

---

## 7. Verification Gate for Every Overhaul Phase

No phase is complete until ALL of the following pass:
1. `cargo xtask check` green (including real GPUI-measured `ui-lint` at 100% and 150% DPI).
2. Automated dark + light captures of **every** root state, compact mode, Action Panel, **every** sub-view (Quick AI, Clipboard, Files, Emoji, Snippets, Notes, Switch Windows), and **every** Settings tab — with distinct-frame hash verification (zero stale captures).
3. Fresh cross-family `qa-critic` (`codex-terra` / `claude-sonnet`) grades all contact sheets `PASS` against `QA.md` and `docs/reference/raycast-hq/`.
4. Real-Windows cold-launch verification on multi-monitor mixed-DPI (100% + 150%) confirming exact upper-third placement, crisp glass, smooth animations, and zero focus/clipping glitches.
