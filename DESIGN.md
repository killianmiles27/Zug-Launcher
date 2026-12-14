# Zug Launcher — Design System (`Zug Midnight Blue` & `Zug Crisp Ice`)

> The single source of truth for every colour, size, radius and duration is
> `docs/spec/design-tokens.toml`. `zug-ui` embeds that exact file and exposes it
> as `Tokens::get()` / `active_palette()`; no view may hard-code a value. This
> document is the human-readable counterpart of those tokens, not a second set
> of numbers.

## 1. Visual Identity & Aesthetic Direction

Zug Launcher is Raycast-grade glass for Windows 11: a floating, translucent,
dark-blue instrument that reads instantly at a glance.

- **Two themes.** **Zug Midnight Blue** (dark, **default**) is obsidian-navy
  glass with an electric-azure accent. **Zug Crisp Ice** (light) is frosted
  alabaster with a royal-blue accent. Both are the same design language, not
  two different looks.
- **Real Win11 glass, not a fake texture.** The window is a DWM Acrylic/Mica
  backdrop (`[glass].blur_px = 24 px`, `DWMSBT_TRANSIENTWINDOW`, applied by
  `zug_platform::glass::apply_glass`) seen *through* a translucent canvas tint
  (`glass::window_tint_translucent`: alpha `0.82` dark / `0.88` light, so text
  contrast survives any wallpaper). A single `1 px` `palette.border` hairline
  follows the rounded window. DWM draws the shadow outside the frame and GPUI
  paints the in-window falloff from the shadow tokens (`glass::glass_shadows`).
- **Brand mark:** geometric **Saturn** emblem (`assets/zug-glyph.svg`) — planet
  sphere + tilted orbital ring — in electric azure (dark) or royal blue (light).
- **Type:** **Archivo** carries all launcher chrome (titles, rows, controls,
  settings headings); **JetBrains Mono** anchors keycaps, expressions, paths
  and code. The old Newsreader editorial serif is not used in launcher chrome.

---

## 2. Colour Tokens

Values mirror `docs/spec/design-tokens.toml` (`[color]` + `[color_light]` for
Crisp Ice, `[color_dark]` + `[studio_dark]` for Midnight Blue). Resolve them
through `zug_ui::active_palette()` / `Tokens::palette(mode)`.

### Dark — **Zug Midnight Blue** (default)

| Role | Token | Hex | Usage |
|---|---|---|---|
| Window tint (translucent) | `bg` / `window_tint` | `#0B1220` @ `0.82` | Launcher & Settings canvas over DWM Acrylic |
| Compact bar | `compact_bg` | `#0E172A` | Compact search bar surface |
| Rail / footer | `rail` / `footer_bg` | `#0E172A` | Settings sidebar, footer bar |
| Surface / card | `surface` / `card` | `#131E33` | Cards, Action Panel, Calc card, wells |
| Hover wash | `row_hover` | `#18253D` | Row hover, subtle input wells |
| Primary ink | `ink` | `#F1F5F9` | Titles, search input, active labels |
| Muted ink | `muted` | `#94A3B8` | Subtitles, descriptions, section headers |
| Hairline | `border` / `divider` | `#223352` / `#1E2E4A` | 1 px window rim, card borders, rules |
| Accent | `accent` | `#60A5FA` | Brand accent, caret, focus, specular rim |
| Accent button | `accent_btn` / `accent_hover` / `accent_active` | `#2563EB` / `#5294F8` / `#4686F0` | Solid primary buttons, toggles |
| Accent ink | `accent_ink` | `#061022` | Ink on luminous azure fills |
| Accent soft (selection) | `accent_soft` / `accent_border` | `#60A5FA24` / `#60A5FA38` | Selected row fill + subtle rim |
| Presence (Quick AI) | `presence` | `#38BDF8` | Quick AI sparkles, presence dots |
| Keycaps | `kbd_bg` / `kbd_border` | `#18253D` / `#2B3F63` | `Enter` / `Ctrl` / `K` badges |
| Tag chip | `tag_bg` / `tag_text` | `#60A5FA1F` / `#60A5FA` | Type tags, alias badges |
| Studio: doc / slides / sheet / design / whiteboard | `studio_*` | `#60A5FA` / `#FBBF24` / `#34D399` / `#818CF8` / `#C084FC` | Icon-tile swatches by category |
| Danger / Success / Warning | `danger` / `success` / `warning` | `#F87171` / `#34D399` / `#FBBF24` | Destructive actions, toasts, status |

### Light — **Zug Crisp Ice**

| Role | Token | Hex | Usage |
|---|---|---|---|
| Window tint (translucent) | `window_tint` | `#F4F7FC` @ `0.88` | Launcher & Settings canvas over Mica |
| Compact bar | `window_tint_compact` | `#FFFFFF` | Compact search bar surface |
| Rail / footer | `rail` / `footer_bg` | `#EBF0F8` | Settings sidebar, footer bar |
| Surface | `surface` / `row_hover` | `#E6EDF7` | Hover wash, inset chips, wells |
| Card | `card` | `#FFFFFF` | Settings cards, Action Panel, Calc card |
| Primary ink | `text_primary` | `#0F172A` | Titles, search input |
| Muted ink | `text_secondary` / `text_tertiary` | `#475569` | Subtitles, descriptions, section headers |
| Hairline | `glass_border` / `divider` | `#D3DFEE` | 1 px window rim, card borders, rules |
| Accent | `accent` | `#1D4ED8` | Brand accent, caret, focus, specular rim |
| Accent button | `accent_hover` / `accent_active` | `#1E40AF` / `#1E3A8A` | Hovered/pressed primary buttons |
| Accent ink | `accent_ink` | `#FFFFFF` | Ink/icons on solid accent fills |
| Accent soft (selection) | `accent_soft` / `accent_border` | `#2563EB18` / `#2563EB33` | Selected row fill + subtle rim |
| Presence (Quick AI) | `presence` | `#0284C7` | Quick AI sparkles, presence dots |
| Keycaps | `kbd_bg` / `kbd_border` | `#E4ECF7` / `#C4D4EA` | Keycap badges |
| Tag chip | `tag_bg` / `tag_text` | `#E4ECF7` / `#1D4ED8` | Type tags, alias badges |
| Studio: doc / slides / sheet / design / whiteboard | `studio_*` | `#1D4ED8` / `#B45309` / `#15803D` / `#4F46E5` / `#7C3AED` | Icon-tile swatches by category |
| Danger / Success / Warning | `danger` / `success` / `warning` | `#C81E1E` / `#15803D` / `#B45309` | Destructive actions, toasts, status |

### Contrast floor

Text `>= 4.5:1`, icons `>= 3:1`, in **both** themes. `cargo xtask ui-lint`
enforces it; `zug-ui` tests pin it. Selection is `accent_soft` with a full `1 px`
`accent_border` rim — never a one-sided bar, never grey-on-grey.

---

## 3. Typography (self-hosted in `assets/fonts/`)

| Role | Family | Size | Weight | Notes |
|---|---|---|---|---|
| Search input | `Archivo` | `17 px` | `500` | Placeholder in `muted`, no fake pipe caret |
| Row title | `Archivo` | `14 px` | `600` | Constant weight on selection (zero width jitter) |
| Row subtitle | `Archivo` | `12.5 px` | `400` | `muted` ink, clearly separated from the title |
| Section header | `Archivo` | `11.5 px` | `600` | `muted`, sentence case (never ALL-CAPS) |
| Type tag | `Archivo` | `12 px` | `400` | Omit categories already clear from the title |
| Keycaps / paths / code / expressions | `JetBrains Mono` | `11–12.5 px` | `500` | `Enter`, `Ctrl`, `K`, `Tab`, file paths, results |

No editorial serif in launcher chrome: `family_serif` resolves to `Archivo`.

---

## 4. Shape, Radii & Layout

### Search results

Keep the icon and title aligned at the same positions on every row. Let the title carry a command on its own when the subtitle just restates the action. Keep useful details such as a file path or a description of what gets searched. Reserve the right column for a category that adds information. For example, **Toggle HDR** keeps **Display**, while **Search Files** already tells the reader the category.

The footer shows the number of visible results and the selected action. A toast takes precedence over the count. Keep the **Enter** and **Ctrl+K** hints aligned as selection changes.

- **Blur:** `24 px` Win11 DWM Acrylic/Mica (`[glass].blur_px`). The canvas is
  translucent, so the backdrop is real; nothing in the app fakes refraction or
  samples desktop pixels (lab stays deterministic).
- **Radii:** `control = 5 px` (inputs, buttons, keycaps, chips, icon tiles),
  `card = 8 px` (rows, settings cards, previews), `modal = 12 px` (window, Action
  Panel, modals), `pill = 999 px` (toggles, dots).
- **Spacing grid:** `4 / 8 / 12 / 16 / 24 px`, minimum hit target `24 px`. No
  off-grid literals outside `zug-ui`.
- **Window geometry:** expanded `750 × 474` — search bar `56 px`, rows `40 px`,
  row icon `20 px`, footer `40 px`. Compact `64 px` (plus a `44 px` favorites
  strip when enabled); the window top sits at `22%` of the work area.
- **Compact mode** paints **only** the compact card — never a 474 px tinted
  rectangle underneath.
- **Settings** uses an Archivo H1 per page, a scrollable right pane with a
  `24 px` bottom inset, and cards on `card` with `divider` hairlines.
- **Every interactive surface** (rows, footer primary/actions, Action Panel
  rows, Back `←`, Quick AI `Tab` chip, favorites chips, Settings controls) has
  real mouse **and** keyboard support. Empty states drop section headers, hide
  the primary `Open ↵` hint when there are no rows, and show guidance copy.

---

## 5. Iconography

- **Source:** 24×24 `currentColor` line SVGs from `assets/icons/`, embedded in
  `zug-app/src/assets.rs` and tinted from the palette (`zug-app/src/icons.rs`).
  No raster placeholders, no raw emoji in chrome.
- **Command tiles:** `20 px` tile, `5 px` radius, solid `studio_*` swatch and a
  contrast-picked ink (`ink_on`: white on cobalt/violet, `accent_ink` on azure).
- **Applications:** the real Windows `.ico` extracted at high DPI
  (`zug_apps::icons::extract_shell`), 20–24 px, clipped to the tile radius. Only
  when extraction genuinely fails does the app get a **monogram tile** (first
  letter + deterministic studio swatch from `app_tile_color`). Browser profile
  rows strip their CLI launch arguments (`app_icons::icon_target`) so
  Chrome/Edge/Brave/Arc profiles show the browser icon, not a monogram.
- **Windows Settings rows (`win-setting:*`):** monochrome, no swatch — they are
  OS links, not app launches — but each category gets its own glyph from
  `icons::settings_row_icon_path` (Display, Audio, Network, Bluetooth, Printers,
  Input devices, Gaming, Privacy/security, Apps, Power, Personalization, Time &
  language, Updates, Accessibility, Accounts, Recovery, System info, Storage,
  Multitasking, Clipboard, Developer, Notifications, Search). Unrecognised rows
  keep the gear.
- **Files vs folders:** file rows use `icons/file.svg`, folder rows
  `icons/folder.svg`; the Search Files command keeps the folder glyph.
- **Clipboard history:** per-kind glyphs via
  `icons::clipboard_kind_icon` — Image (`display`), Link (`link`), File (`file`),
  Color (`sparkles`), Text (`clipboard`).
- **Settings sidebar:** one badge per page (`settings_page_icon_path` +
  `settings_page_badge_for`), matching the search-row glyphs.

---

## 6. Motion

- Open: `110 ms` fade + scale `0.97 → 1.0`; close: `80 ms` fade before hide.
- Selection highlight glides; compact ↔ expanded springs `180 ms`
  (stiffness `500`, damping `40`); the one-time rim sweep runs `450 ms` at
  `0.08` opacity.
- All motion is disabled under reduced motion and in lab (fake clock). Nothing
  animates on a timer that outlives its view.
