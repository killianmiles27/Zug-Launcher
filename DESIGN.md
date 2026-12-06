# Zug Launcher — Design System (`Birch Paper` & `Moonlit Pine`)

## 1. Visual Identity & Aesthetic Direction

Zug Launcher is a quiet, architectural desktop instrument for Windows — tactile paper-and-ink clarity in daylight (**Birch Paper**, recommended default) and calm, high-contrast forest twilight at night (**Moonlit Pine**).

- **No blur, no bokeh, no fake glass.** `glassBlur = 0px`, `backdrop = none`. Surfaces are solid, crisp, and separated by intentional tonal steps (`bg` → `rail` → `surface` → `card`) and clean `1px` hairlines (`composer rim clean`).
- **Brand mark:** Geometric **Saturn** emblem (`assets/zug-glyph.svg`) — planet sphere + tilted orbital ring, rendered in pine-green (light) or mint-emerald (dark).
- **Editorial warmth meets precision:** **Archivo** carries fast scannable UI lists and controls; **Newsreader** gives page titles, Quick AI prose, calculator display answers, and empty-state guidance an unmistakable editorial voice; **JetBrains Mono** anchors keycaps, expressions, paths, code, and diagnostics.

---

## 2. Color Tokens

### Light Theme — **Birch Paper** (Default)

| Role | Token | Hex | Usage |
|---|---|---|---|
| Window canvas | `bg` / `window_tint` | `#F5F7F3` | Main launcher & settings canvas (opaque) |
| Compact bar | `window_tint_compact` | `#FFFFFF` | Compact search bar surface |
| Rail / sidebar / footer | `rail` / `footer_bg` | `#E9EFE9` | Settings sidebar, footer bar, secondary chrome |
| Surface-2 / hover | `surface` / `row_hover` | `#EDF2EC` | Hover wash, subtle input wells, inset chips |
| Elevated card / popover | `card` | `#FFFFFF` | Settings cards, Action Panel, Calculator card, previews |
| Primary ink | `ink` / `text_primary` | `#18211E` | Primary titles, search input, active labels |
| Muted ink | `muted` / `text_secondary` | `#5E7169` | Subtitles, descriptions, section headers, hints |
| Subtle ink | `text_tertiary` | `#5E7169` | Guaranteed >= 4.9:1 contrast on `#F5F7F3` and `#FFFFFF` |
| Hairline border / divider | `border` / `divider` | `#D5DFD5` | Crisp 1px window rim, card borders, horizontal rules |
| Accent (Pine-green) | `accent` | `#236F58` | Primary brand accent, active toggles, Saturn mark |
| Accent hover | `accent_hover` | `#1B5946` | Hovered primary buttons |
| Accent active | `accent_active` | `#144738` | Pressed primary buttons |
| Accent focus | `accent_focus` | `#2A8C6E` | Focus rings, caret |
| Accent ink | `accent_ink` | `#FFFFFF` | Text/icons on solid `accent` fills |
| Accent soft (selection) | `accent_soft` | `#236F581A` | Selected row fill (paired with 1px `#236F5840` border) |
| Copper (presence) | `presence` | `#D4843E` | Presence indicators, Quick AI warm highlight |
| Keycap bg / border | `kbd_bg` / `kbd_border` | `#E3EBE3` / `#C9D6C9` | Tactile mechanical keycaps |
| Studio: Doc | `studio_doc` | `#236F58` | Commands / docs / core actions |
| Studio: Slides | `studio_slides` | `#B86622` | Presentations / media / display |
| Studio: Sheet | `studio_sheet` | `#2F7D4A` | Calculator / data / utilities |
| Studio: Design | `studio_design` | `#495E8A` | Apps / files / window management |
| Studio: Whiteboard | `studio_whiteboard` | `#6E5B43` | Notes / snippets / clipboard |
| Danger / Success / Warning | `danger` / `success` / `warning` | `#C43232` / `#1E7A4C` / `#B86622` | Semantic toasts, destructive buttons, status dots |

### Dark Theme — **Moonlit Pine**

| Role | Token | Hex | Usage |
|---|---|---|---|
| Window canvas | `bg` / `window_tint` | `#0B1110` | Main launcher & settings canvas (opaque) |
| Compact bar | `window_tint_compact` | `#0F1614` | Compact search bar surface |
| Rail / sidebar / footer | `rail` / `footer_bg` | `#0F1614` | Settings sidebar, footer bar |
| Surface-2 / card | `surface` / `card` | `#141F1C` | Cards, Action Panel, Calculator card, hover (`#192723`) |
| Primary ink | `ink` / `text_primary` | `#ECF3F0` | Primary titles, search input |
| Muted ink | `muted` / `text_secondary` / `text_tertiary` | `#7D948B` | Subtitles, descriptions, section headers |
| Hairline border / divider | `border` / `divider` | `#1E2E2A` | Crisp 1px window rim, card borders, rules |
| Accent (Mint-emerald) | `accent` | `#4CC9A0` | Brand accent, caret, Saturn mark, focus |
| Accent button | `accent_btn` / `accent_strong` | `#2F9675` | Solid primary buttons & active toggles |
| Accent ink | `accent_ink` | `#071410` | High-contrast ink on mint-emerald surfaces |
| Accent soft (selection) | `accent_soft` | `#4CC9A01F` | Selected row fill (paired with 1px `#4CC9A045` border) |
| Lantern amber (presence) | `presence` / `warning` / `studio_slides` | `#E8A054` | Presence, slides, warnings, Quick AI highlight |
| Keycap bg / border | `kbd_bg` / `kbd_border` | `#192622` / `#283C36` | Keycaps |
| Studio: Doc / Sheet / Design / Whiteboard | `studio_*` | `#4CC9A0` / `#67D48C` / `#8FA9E0` / `#C9B08A` | Category icon tiles & accents |
| Danger / Success | `danger` / `success` | `#F47878` / `#4CC9A0` | Semantic toasts & destructive actions |

---

## 3. Typography (Self-Hosted in `assets/fonts/`)

| Role | Family | Size | Weight | Notes |
|---|---|---|---|---|
| Search input | `Archivo` | `17px` | `500` | Clean placeholder in `muted`, no fake `|` pipe hack |
| Row title | `Archivo` | `14px` | `600` | Constant weight on selection (zero width jitter) |
| Row subtitle | `Archivo` | `12.5px` | `400` | `muted` ink, clear separation from title |
| Section header | `Archivo` | `11.5px` | `600` | `muted` ink, sentence case (never ALL-CAPS) |
| Type tag | `Archivo` | `12px` | `400` | Hidden when identical to the section header |
| Page H1 / Editorial / Calc Answer | `Newsreader` | `20px–28px` | `500–600` | Settings titles, Quick AI prose, Calculator result |
| Keycaps / Mono / Code / Paths | `JetBrains Mono` | `11px–12.5px` | `500` | Crisp `Enter` / `Ctrl` / `K` / `Tab` badges |

---

## 4. Shape, Radii & Layout Rules

- **Blur:** `0px` (`backdrop = none`). Clean `1px` composer rim around the outer window (`border`).
- **Radii:**
  - `radius_control = 5px` (inputs, buttons, keycaps, small chips, icon tiles)
  - `radius_card = 8px` (list rows, settings cards, calculator card, preview panes)
  - `radius_modal = 10px` (outer window, Action Panel popover, modals)
  - `radius_pill = 999px` (toggle switches, status dots, presence pills)
- **Spacing grid:** `4 / 8 / 12 / 16 / 24 px`. No ad-hoc off-grid literals outside `zug-ui`.
- **Window geometry:**
  - Expanded launcher: `750 × 474` (search bar `56px`, scrollable list viewport, footer `40px`).
  - Compact mode: bar-only height (`64px` or `108px` with favorites) — **never** paints a 474 px empty rectangle underneath.
  - Settings: consistent `Newsreader` H1 on every page, scrollable right pane with bottom inset (`24px`) so no card or heading is ever guillotined by the footer.
- **Interaction & Contrast Floor:**
  - Text contrast `>= 4.5:1`, icon contrast `>= 3.0:1` in BOTH Birch Paper (Light) and Moonlit Pine (Dark).
  - Selected row uses `accent_soft` + crisp full `1px` accent border (never a one-sided bar, never indistinguishable grey-on-grey).
  - Every interactive-looking control (rows, footer primary/actions, Action Panel rows, Back `←`, Quick AI `Tab` chip, Favorites chips, Settings controls) has real click + keyboard support.
  - Empty states omit section headers, disable/hide primary `"Open ↵"` when 0 rows exist, and show helpful `Newsreader` guidance.
