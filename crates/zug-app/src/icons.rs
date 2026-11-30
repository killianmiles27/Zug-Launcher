//! Embedded vector icons and studio-palette icon tiles (UI-POLISH, redesign).
//!
//! Every glyph is a crisp embedded SVG from `assets/icons/` (served by
//! [`crate::assets::ZugAssets`]). Tiles are **flat studio swatches**: a solid
//! `palette.studio_*` fill, a `radii.control` (5 px) corner and an ink chosen
//! by contrast ([`ink_on`]) so the glyph clears the 3:1 icon floor in *both*
//! Birch Paper and Moonlit Pine — white ink on the dark paper studios, pine
//! ink on the bright pine studios.
//!
//! Applications whose real `.ico` was not extracted (always the case in lab)
//! render a **monogram tile**: the app's first letter on a deterministic
//! studio colour derived from its id ([`app_tile_color`]). Six apps no longer
//! share one identical blue placeholder — each one gets its own letter and
//! swatch, and the same app always gets the same swatch.
//!
//! Quick AI never uses `danger` red: its sparkles sit on `palette.presence`
//! (copper in Birch Paper, lantern amber in Moonlit Pine), which is the warm
//! "ask something" cue in DESIGN.md.
//!
//! Windows Settings rows stay monochrome (no box) on purpose: they are links
//! into the OS, not app launches. The pure mappings ([`row_icon`],
//! [`settings_page_icon_path`], [`ui_icon_path`]) are unit-tested;
//! [`category_glyph`] stays the symbol table pinned by the footer tests.

use gpui::{div, px, svg, Div, FontWeight, IntoElement, ParentElement, Styled};
use zug_config::SettingsPage;
use zug_lab::layout::contrast_ratio;
use zug_lab::state::Row;
use zug_ui::{active_palette, ResolvedPalette, Rgba, Tokens};

use crate::gpui_color;

/// Logical icon kind for sub-view headers, rows, and chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiIcon {
    ArrowLeft,
    Search,
    Sparkles,
    Clipboard,
    Folder,
    File,
    Settings,
    Command,
    AppGrid,
    Calculator,
    WindowSplit,
    Link,
    Snippet,
    Emoji,
    Display,
    Audio,
    System,
    Moon,
    Power,
    Refresh,
    Gamepad,
    Code,
    Target,
    Shield,
}

/// What a tile paints inside its swatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowGlyph {
    /// An embedded SVG asset (`assets/icons/...`).
    Svg(&'static str),
    /// A monogram for an application without a real extracted icon.
    Initial(char),
}

/// One row's tile: the glyph, its ink and its studio swatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowIcon {
    /// SVG path or monogram letter.
    pub glyph: RowGlyph,
    /// Glyph ink, contrast-picked against `bg`.
    pub fg: Rgba,
    /// Solid studio swatch behind the glyph.
    pub bg: Rgba,
}

impl RowIcon {
    /// The SVG asset when this tile paints one.
    pub fn svg_path(&self) -> Option<&'static str> {
        match self.glyph {
            RowGlyph::Svg(path) => Some(path),
            RowGlyph::Initial(_) => None,
        }
    }

    /// The monogram letter when this tile paints one.
    pub fn initial(&self) -> Option<char> {
        match self.glyph {
            RowGlyph::Initial(letter) => Some(letter),
            RowGlyph::Svg(_) => None,
        }
    }
}

// ── Contrast helpers ──

/// WCAG contrast of `fg` over the opaque `bg` (3:1 is the icon floor).
pub fn glyph_contrast(fg: Rgba, bg: Rgba) -> f64 {
    contrast_ratio([fg.r, fg.g, fg.b, fg.a], [bg.r, bg.g, bg.b])
}

/// The readable ink on a solid studio swatch.
///
/// `accent_ink` is white in Birch Paper and near-black in Moonlit Pine, so it
/// is right for most swatches; `ink` is the opposite. Picking the better of
/// the two keeps every glyph above the 3:1 icon floor without a third colour.
pub fn ink_on(bg: Rgba, palette: &ResolvedPalette) -> Rgba {
    if glyph_contrast(palette.accent_ink, bg) >= glyph_contrast(palette.ink, bg) {
        palette.accent_ink
    } else {
        palette.ink
    }
}

/// Deterministic studio swatch for `seed` (an app id, usually).
///
/// A stable FNV-1a hash spreads apps across the five studio colours, so two
/// apps that share a first letter still read as different tiles — and the
/// same app always reads the same, run after run.
pub fn app_tile_color(seed: &str, initial: char, palette: &ResolvedPalette) -> Rgba {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in seed.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    let swatches = [
        palette.studio_doc,
        palette.studio_slides,
        palette.studio_sheet,
        palette.studio_design,
        palette.studio_whiteboard,
    ];
    // The monogram's own letter salts the bucket, so two apps that share a
    // hash bucket but start with different letters still read as two tiles.
    let count = swatches.len() as u64;
    let bucket = (hash / count + u64::from(initial as u32) % count) % count;
    swatches[bucket as usize]
}

/// The first letter of an application's title (falling back to its id).
pub fn app_initial(row: &Row) -> char {
    let mut source = row.title.chars().chain(row.id.chars());
    source
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().next().unwrap_or(c))
        .unwrap_or('•')
}

// ── Row mapping ──

fn tile(glyph: RowGlyph, bg: Rgba, palette: &ResolvedPalette) -> RowIcon {
    RowIcon {
        glyph,
        fg: ink_on(bg, palette),
        bg,
    }
}

fn svg_tile(path: &'static str, bg: Rgba, palette: &ResolvedPalette) -> RowIcon {
    tile(RowGlyph::Svg(path), bg, palette)
}

/// Whether a row is a Windows Settings link (drawn monochrome, no tile).
fn is_windows_settings(row: &Row) -> bool {
    row.tag == "Windows Settings"
}

/// Subtle category glyph for rows without a real app icon.
///
/// Pure so the glyph table is unit-testable: quicklinks point out,
/// Settings gears, apps tile — never a raw initial letter.
pub fn category_glyph(row: &Row) -> &'static str {
    if row.id.starts_with("quicklink:") {
        "\u{2197}"
    } else if row.id.starts_with("settings:") || row.tag == "Windows Settings" {
        "\u{2699}"
    } else if row.tag == "Application" {
        "\u{25A3}"
    } else {
        "\u{203A}"
    }
}

/// The studio tile for `row` under the active palette.
pub fn row_icon(row: &Row) -> RowIcon {
    row_icon_for(row, &active_palette())
}

/// The studio tile for `row` under an explicit palette.
///
/// Pure mapping (no rendering) so the table is unit-testable in both themes:
/// AI gets warm sparkles, commands keep their domain glyph on its studio
/// swatch, applications fall back to a monogram when no `.ico` is available.
pub fn row_icon_for(row: &Row, palette: &ResolvedPalette) -> RowIcon {
    let id = row.id.as_str();
    let tag = row.tag.as_str();
    // Applications are recognised before any command heuristic: a name like
    // "vscode" contains "code" but is still an app, and an app without a real
    // icon gets its own studio monogram tile.
    if tag == "Application" {
        let initial = app_initial(row);
        let bg = app_tile_color(id, initial, palette);
        return tile(RowGlyph::Initial(initial), bg, palette);
    }
    if id == "quick-ai" || tag.eq_ignore_ascii_case("ai") {
        // Warm presence cue — never the danger red.
        svg_tile("icons/sparkles.svg", palette.presence, palette)
    } else if id == "check-updates" || id.contains("update") || tag.eq_ignore_ascii_case("update") {
        svg_tile("icons/refresh.svg", palette.studio_sheet, palette)
    } else if id == "toggle-game-mode" || id.contains("game") {
        svg_tile("icons/gamepad.svg", palette.studio_slides, palette)
    } else if id == "sleep" || id == "hibernate" || id.contains("sleep") {
        svg_tile("icons/moon.svg", palette.studio_whiteboard, palette)
    } else if id == "restart" || id == "shut-down" || id == "shutdown" || id.contains("shut") {
        // Destructive: the one intentional red swatch.
        svg_tile("icons/power.svg", palette.danger, palette)
    } else if id.contains("hyper")
        || id.contains("keyboard")
        || tag.eq_ignore_ascii_case("keyboard")
    {
        svg_tile("icons/keyboard.svg", palette.studio_doc, palette)
    } else if id == "toggle-do-not-disturb" || id.contains("do-not-disturb") || id.contains("focus")
    {
        svg_tile("icons/target.svg", palette.studio_sheet, palette)
    } else if id.contains("calculator") || tag == "Calculator" {
        svg_tile("icons/calculator.svg", palette.studio_sheet, palette)
    } else if id.contains("clipboard") || tag == "clipboard" {
        svg_tile("icons/clipboard.svg", palette.studio_whiteboard, palette)
    } else if id == "search-files"
        || id == "search-file"
        || id == "file"
        || tag.eq_ignore_ascii_case("file")
        || tag.eq_ignore_ascii_case("folder")
    {
        svg_tile("icons/folder.svg", palette.studio_design, palette)
    } else if id.starts_with("quicklink:") {
        svg_tile("icons/link.svg", palette.studio_doc, palette)
    } else if id.contains("snippet") {
        svg_tile("icons/snippet.svg", palette.studio_whiteboard, palette)
    } else if id.contains("developer")
        || tag.eq_ignore_ascii_case("developer")
        || id.contains("code")
    {
        svg_tile("icons/code.svg", palette.studio_design, palette)
    } else if id.contains("browser") || tag.eq_ignore_ascii_case("browser") {
        svg_tile("icons/globe.svg", palette.studio_design, palette)
    } else if id.contains("extension") || tag.eq_ignore_ascii_case("extension") {
        svg_tile("icons/puzzle.svg", palette.studio_whiteboard, palette)
    } else if id.starts_with("window-") || id.contains("window") && id.contains("split") {
        svg_tile("icons/window-split.svg", palette.studio_design, palette)
    } else if id == "open-settings" {
        svg_tile("icons/settings.svg", palette.studio_whiteboard, palette)
    } else if id.starts_with("settings:")
        || tag == "Windows Settings"
        || tag.eq_ignore_ascii_case("setting")
        || tag.eq_ignore_ascii_case("settings")
    {
        // Monochrome link into Windows Settings, no swatch (see
        // `row_icon_tile`); the swatch is only a fallback background.
        RowIcon {
            glyph: RowGlyph::Svg("icons/settings.svg"),
            fg: palette.muted,
            bg: palette.surface,
        }
    } else if id == "toggle-hdr"
        || id.contains("brightness")
        || id.contains("display")
        || id.contains("night-light")
        || tag == "display"
    {
        svg_tile("icons/display.svg", palette.studio_slides, palette)
    } else if id.contains("volume")
        || id.contains("audio")
        || id.contains("mic")
        || id.contains("mute")
        || tag == "audio"
    {
        svg_tile("icons/audio.svg", palette.studio_sheet, palette)
    } else if id.contains("emoji") || tag == "emoji" {
        svg_tile("icons/emoji.svg", palette.studio_slides, palette)
    } else if tag == "File" || tag == "Folder" {
        svg_tile("icons/folder.svg", palette.studio_design, palette)
    } else {
        svg_tile("icons/command.svg", palette.studio_doc, palette)
    }
}

/// Crisp 20 px icon tile for a search result row.
///
/// Built-in commands get a solid studio swatch (`radii.control` = 5 px) with
/// the contrast-picked ink. Applications without a real icon get a monogram
/// tile. Windows Settings rows get a clean monochrome 18 px glyph, no box.
pub fn row_icon_tile(row: &Row) -> Div {
    row_icon_tile_for(row, &active_palette())
}

/// [`row_icon_tile`] for an explicit palette (used by tests for both themes).
pub fn row_icon_tile_for(row: &Row, palette: &ResolvedPalette) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let icon = row_icon_for(row, palette);
    if is_windows_settings(row) {
        return div()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(layout.row_icon))
            .child(
                svg()
                    .path("icons/settings.svg")
                    .size(px(18.0))
                    .text_color(gpui_color(palette.muted)),
            );
    }
    let glyph: gpui::AnyElement = match icon.glyph {
        RowGlyph::Svg(path) => svg()
            .path(path)
            .size(px(13.0))
            .text_color(gpui_color(icon.fg))
            .into_any_element(),
        RowGlyph::Initial(letter) => div()
            .text_size(px(tokens.type_.section_header.size))
            .font_family(tokens.type_.family.clone())
            .font_weight(FontWeight(600.0))
            .text_color(gpui_color(icon.fg))
            .child(letter.to_string())
            .into_any_element(),
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(layout.row_icon))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(icon.bg))
        .child(glyph)
}

/// The embedded SVG asset for a Settings page (pure mapping).
pub fn settings_page_icon_path(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::General => "icons/settings.svg",
        SettingsPage::Launcher => "icons/command.svg",
        SettingsPage::Shortcuts => "icons/system.svg",
        SettingsPage::Keyboard => "icons/keyboard.svg",
        SettingsPage::CloudSync => "icons/cloud.svg",
        SettingsPage::Advanced => "icons/system.svg",
        SettingsPage::About => "icons/info.svg",
        SettingsPage::Ai => "icons/sparkles.svg",
        SettingsPage::Applications => "icons/app-grid.svg",
        SettingsPage::Browser => "icons/globe.svg",
        SettingsPage::Extensions => "icons/puzzle.svg",
    }
}

/// The studio swatch for a Settings page.
pub fn settings_page_badge_for(page: SettingsPage, palette: &ResolvedPalette) -> Rgba {
    match page {
        SettingsPage::General => palette.studio_doc,
        SettingsPage::Launcher => palette.studio_doc,
        SettingsPage::Shortcuts => palette.studio_slides,
        SettingsPage::Keyboard => palette.studio_sheet,
        SettingsPage::CloudSync => palette.studio_design,
        SettingsPage::Advanced => palette.studio_whiteboard,
        SettingsPage::About => palette.studio_whiteboard,
        // Warm presence cue — never danger red.
        SettingsPage::Ai => palette.presence,
        SettingsPage::Applications => palette.studio_design,
        SettingsPage::Browser => palette.studio_design,
        SettingsPage::Extensions => palette.studio_sheet,
    }
}

/// Crisp sidebar icon tile for a Settings page: solid `radii.control` swatch
/// in the page's studio colour with contrast-picked ink.
pub fn settings_page_icon(page: SettingsPage, _selected: bool) -> Div {
    settings_page_icon_for(page, &active_palette())
}

/// [`settings_page_icon`] for an explicit palette.
pub fn settings_page_icon_for(page: SettingsPage, palette: &ResolvedPalette) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let bg = settings_page_badge_for(page, palette);
    let fg = ink_on(bg, palette);
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(layout.row_icon))
        .rounded(px(tokens.radii.control))
        .bg(gpui_color(bg))
        .child(
            svg()
                .path(settings_page_icon_path(page))
                .size(px(13.0))
                .text_color(gpui_color(fg)),
        )
}

/// The embedded SVG asset for a [`UiIcon`] (pure mapping).
pub fn ui_icon_path(icon: UiIcon) -> &'static str {
    match icon {
        UiIcon::ArrowLeft => "icons/arrow-left.svg",
        UiIcon::Search => "icons/search.svg",
        UiIcon::Sparkles => "icons/sparkles.svg",
        UiIcon::Clipboard => "icons/clipboard.svg",
        UiIcon::Folder => "icons/folder.svg",
        UiIcon::File => "icons/file.svg",
        UiIcon::Settings => "icons/settings.svg",
        UiIcon::Command => "icons/command.svg",
        UiIcon::AppGrid => "icons/app-grid.svg",
        UiIcon::Calculator => "icons/calculator.svg",
        UiIcon::WindowSplit => "icons/window-split.svg",
        UiIcon::Link => "icons/link.svg",
        UiIcon::Snippet => "icons/snippet.svg",
        UiIcon::Emoji => "icons/emoji.svg",
        UiIcon::Display => "icons/display.svg",
        UiIcon::Audio => "icons/audio.svg",
        UiIcon::System => "icons/system.svg",
        UiIcon::Moon => "icons/moon.svg",
        UiIcon::Power => "icons/power.svg",
        UiIcon::Refresh => "icons/refresh.svg",
        UiIcon::Gamepad => "icons/gamepad.svg",
        UiIcon::Code => "icons/code.svg",
        UiIcon::Target => "icons/target.svg",
        UiIcon::Shield => "icons/shield.svg",
    }
}

/// Renders a named UI icon at `size_px`, tinted `palette.muted`.
pub fn ui_icon(icon: UiIcon, size_px: f32) -> impl IntoElement {
    svg()
        .path(ui_icon_path(icon))
        .size(px(size_px))
        .text_color(gpui_color(active_palette().muted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;
    use zug_lab::state::ScoreBreakdown;
    use zug_ui::ThemeMode;

    use crate::assets::ZugAssets;

    fn light() -> ResolvedPalette {
        Tokens::get().palette(ThemeMode::Light)
    }

    fn dark() -> ResolvedPalette {
        Tokens::get().palette(ThemeMode::Dark)
    }

    fn test_row(id: &str, tag: &str) -> Row {
        Row {
            id: id.to_owned(),
            title: "Title".to_owned(),
            subtitle: "Sub".to_owned(),
            tag: tag.to_owned(),
            score: ScoreBreakdown {
                total: 0.5,
                match_score: 0.5,
                frecency: 0.5,
            },
        }
    }

    fn assert_icon_loads(path: &str) {
        let assets = ZugAssets;
        let loaded = assets
            .load(path)
            .expect("load must succeed")
            .unwrap_or_else(|| panic!("icon must be embedded: {path}"));
        assert!(!loaded.is_empty(), "{path} must not be empty");
        assert!(
            std::str::from_utf8(loaded.as_ref())
                .expect("icon is utf-8")
                .contains("<svg"),
            "{path} must be SVG bytes"
        );
    }

    /// Every row kind the launcher paints, as `(id, tag)`.
    fn all_cases() -> Vec<(&'static str, &'static str)> {
        vec![
            ("quick-ai", "Command"),
            ("search-ai", "ai"),
            ("__zug_calculator", "Calculator"),
            ("open-calculator", "Command"),
            ("clipboard-history", "Command"),
            ("search-files", "Command"),
            ("notes.txt", "File"),
            ("docs", "Folder"),
            ("quicklink:docs", "Command"),
            ("snippet:greeting", "Command"),
            ("window-left-half", "Command"),
            ("settings:general", "Windows Settings"),
            ("open-settings", "Command"),
            ("toggle-hdr", "Command"),
            ("brightness-up", "Command"),
            ("toggle-night-light", "Command"),
            ("open-display-settings", "Command"),
            ("raise-volume", "Command"),
            ("mute-volume", "Command"),
            ("switch-audio-output", "Command"),
            ("open-emoji-panel", "Command"),
            ("arc", "Application"),
            ("sleep", "Command"),
            ("file-explorer", "Application"),
            ("window-next-display", "Command"),
            ("check-updates", "Command"),
            ("toggle-game-mode", "Command"),
            ("restart", "Command"),
            ("toggle-hyper-key", "Command"),
            ("toggle-do-not-disturb", "Command"),
            ("open-browser", "Command"),
            ("open-developer-tools", "Command"),
            ("open-extensions", "Command"),
            ("shut-down", "Command"),
            ("toggle-hibernate", "Command"),
            ("authenticode-extension", "Command"),
        ]
    }

    #[test]
    fn row_icon_maps_id_and_tag_to_studio_swatches() {
        let palette = light();
        let cases: &[(&str, &str, RowGlyph, Rgba)] = &[
            (
                "quick-ai",
                "Command",
                RowGlyph::Svg("icons/sparkles.svg"),
                palette.presence,
            ),
            (
                "__zug_calculator",
                "Calculator",
                RowGlyph::Svg("icons/calculator.svg"),
                palette.studio_sheet,
            ),
            (
                "clipboard-history",
                "Command",
                RowGlyph::Svg("icons/clipboard.svg"),
                palette.studio_whiteboard,
            ),
            (
                "search-files",
                "Command",
                RowGlyph::Svg("icons/folder.svg"),
                palette.studio_design,
            ),
            (
                "notes.txt",
                "File",
                RowGlyph::Svg("icons/folder.svg"),
                palette.studio_design,
            ),
            (
                "quicklink:docs",
                "Command",
                RowGlyph::Svg("icons/link.svg"),
                palette.studio_doc,
            ),
            (
                "snippet:greeting",
                "Command",
                RowGlyph::Svg("icons/snippet.svg"),
                palette.studio_whiteboard,
            ),
            (
                "window-left-half",
                "Command",
                RowGlyph::Svg("icons/window-split.svg"),
                palette.studio_design,
            ),
            (
                "settings:general",
                "Windows Settings",
                RowGlyph::Svg("icons/settings.svg"),
                palette.surface,
            ),
            (
                "open-settings",
                "Command",
                RowGlyph::Svg("icons/settings.svg"),
                palette.studio_whiteboard,
            ),
            (
                "toggle-hdr",
                "Command",
                RowGlyph::Svg("icons/display.svg"),
                palette.studio_slides,
            ),
            (
                "raise-volume",
                "Command",
                RowGlyph::Svg("icons/audio.svg"),
                palette.studio_sheet,
            ),
            (
                "open-emoji-panel",
                "Command",
                RowGlyph::Svg("icons/emoji.svg"),
                palette.studio_slides,
            ),
            (
                "sleep",
                "Command",
                RowGlyph::Svg("icons/moon.svg"),
                palette.studio_whiteboard,
            ),
            (
                "check-updates",
                "Command",
                RowGlyph::Svg("icons/refresh.svg"),
                palette.studio_sheet,
            ),
            (
                "toggle-game-mode",
                "Command",
                RowGlyph::Svg("icons/gamepad.svg"),
                palette.studio_slides,
            ),
            (
                "restart",
                "Command",
                RowGlyph::Svg("icons/power.svg"),
                palette.danger,
            ),
            (
                "toggle-hyper-key",
                "Command",
                RowGlyph::Svg("icons/keyboard.svg"),
                palette.studio_doc,
            ),
            (
                "toggle-do-not-disturb",
                "Command",
                RowGlyph::Svg("icons/target.svg"),
                palette.studio_sheet,
            ),
            (
                "open-browser",
                "Command",
                RowGlyph::Svg("icons/globe.svg"),
                palette.studio_design,
            ),
            (
                "open-developer-tools",
                "Command",
                RowGlyph::Svg("icons/code.svg"),
                palette.studio_design,
            ),
            (
                "open-extensions",
                "Command",
                RowGlyph::Svg("icons/puzzle.svg"),
                palette.studio_whiteboard,
            ),
            (
                "mystery-command",
                "Command",
                RowGlyph::Svg("icons/command.svg"),
                palette.studio_doc,
            ),
        ];
        for (id, tag, glyph, bg) in cases {
            let icon = row_icon_for(&test_row(id, tag), &palette);
            assert_eq!(icon.glyph, *glyph, "icon for {id}/{tag}");
            assert_eq!(icon.bg, *bg, "tile for {id}/{tag}");
            if *tag != "Windows Settings" {
                assert_eq!(
                    icon.fg,
                    ink_on(*bg, &palette),
                    "contrast-picked ink for {id}/{tag}"
                );
            } else {
                // Monochrome row: muted glyph, no swatch painted.
                assert_eq!(icon.fg, palette.muted);
            }
            if let Some(path) = icon.svg_path() {
                assert_icon_loads(path);
            }
        }
    }

    #[test]
    fn quick_ai_is_warm_presence_never_danger() {
        for palette in [light(), dark()] {
            let icon = row_icon_for(&test_row("quick-ai", "Command"), &palette);
            assert_eq!(icon.bg, palette.presence);
            assert_ne!(icon.bg, palette.danger);
            assert_eq!(icon.glyph, RowGlyph::Svg("icons/sparkles.svg"));
        }
    }

    #[test]
    fn every_tile_clears_the_three_to_one_icon_floor_in_both_themes() {
        let floor = f64::from(Tokens::get().lint.min_contrast_icon);
        for palette in [light(), dark()] {
            for (id, tag) in all_cases() {
                let row = test_row(id, tag);
                let icon = row_icon_for(&row, &palette);
                let ratio = glyph_contrast(icon.fg, icon.bg);
                assert!(
                    ratio >= floor,
                    "{id}/{tag} in {:?}: glyph {} on {} is {ratio:.2}:1 (< {floor:.1})",
                    palette.mode,
                    icon.fg.to_hex(),
                    icon.bg.to_hex()
                );
            }
            for page in [
                SettingsPage::General,
                SettingsPage::Launcher,
                SettingsPage::Shortcuts,
                SettingsPage::Keyboard,
                SettingsPage::CloudSync,
                SettingsPage::Advanced,
                SettingsPage::About,
                SettingsPage::Ai,
                SettingsPage::Applications,
                SettingsPage::Browser,
                SettingsPage::Extensions,
            ] {
                let bg = settings_page_badge_for(page, &palette);
                let fg = ink_on(bg, &palette);
                let ratio = glyph_contrast(fg, bg);
                assert!(
                    ratio >= floor,
                    "{page:?} in {:?}: {ratio:.2}:1 (< {floor:.1})",
                    palette.mode
                );
                assert_ne!(bg, palette.danger, "{page:?} must not use danger red");
            }
        }
    }

    #[test]
    fn applications_get_distinct_monogram_tiles() {
        let palette = light();
        let mut seen = std::collections::HashSet::new();
        for (id, title) in [
            ("vscode", "Visual Studio Code"),
            ("arc", "Arc"),
            ("chrome", "Google Chrome"),
            ("edge", "Microsoft Edge"),
            ("discord", "Discord"),
            ("word", "Microsoft Word"),
        ] {
            let mut row = test_row(id, "Application");
            row.title = title.to_owned();
            let icon = row_icon_for(&row, &palette);
            assert_eq!(
                icon.initial(),
                title.chars().next(),
                "{title} monogram is its first letter"
            );
            let initial = icon.initial().expect("monogram");
            assert_eq!(icon.bg, app_tile_color(id, initial, &palette));
            seen.insert(((icon.initial().unwrap()), icon.bg.to_hex()));
        }
        // Six apps, six distinct letter+swatch pairs: no identical blue-wall
        // placeholder tiles.
        assert_eq!(seen.len(), 6, "each application reads as its own tile");
        // Deterministic: the same app resolves to the same swatch every time.
        assert_eq!(
            app_tile_color("arc", 'A', &palette),
            app_tile_color("arc", 'A', &palette)
        );
        assert_ne!(
            app_tile_color("arc", 'A', &palette),
            app_tile_color("discord", 'D', &palette)
        );
        // Both themes keep application tiles above the icon floor.
        for palette in [light(), dark()] {
            let row = test_row("arc", "Application");
            let icon = row_icon_for(&row, &palette);
            assert!(glyph_contrast(icon.fg, icon.bg) >= 3.0);
        }
    }

    #[test]
    fn category_glyph_stays_a_symbol_not_a_letter() {
        assert_eq!(
            category_glyph(&test_row("quicklink:docs", "Command")),
            "\u{2197}"
        );
        assert_eq!(
            category_glyph(&test_row("settings:about", "Windows Settings")),
            "\u{2699}"
        );
        assert_eq!(category_glyph(&test_row("arc", "Application")), "\u{25A3}");
        assert_eq!(
            category_glyph(&test_row("toggle-hdr", "Command")),
            "\u{203A}"
        );
    }

    #[test]
    fn settings_page_icons_map_per_page() {
        let cases: &[(SettingsPage, &str)] = &[
            (SettingsPage::General, "icons/settings.svg"),
            (SettingsPage::Launcher, "icons/command.svg"),
            (SettingsPage::Shortcuts, "icons/system.svg"),
            (SettingsPage::Keyboard, "icons/keyboard.svg"),
            (SettingsPage::CloudSync, "icons/cloud.svg"),
            (SettingsPage::Advanced, "icons/system.svg"),
            (SettingsPage::About, "icons/info.svg"),
            (SettingsPage::Ai, "icons/sparkles.svg"),
            (SettingsPage::Applications, "icons/app-grid.svg"),
            (SettingsPage::Browser, "icons/globe.svg"),
            (SettingsPage::Extensions, "icons/puzzle.svg"),
        ];
        for (page, path) in cases {
            assert_eq!(settings_page_icon_path(*page), *path, "icon for {page:?}");
            assert_icon_loads(path);
        }
    }

    #[test]
    fn tiles_render_headlessly() {
        for palette in [light(), dark()] {
            for (id, tag) in all_cases() {
                let row = test_row(id, tag);
                let _ = row_icon_tile_for(&row, &palette);
            }
        }
        let _ = row_icon_tile(&test_row("arc", "Application"));
        let _ = settings_page_icon(SettingsPage::General, true);
        let _ = ui_icon(UiIcon::Sparkles, 16.0);
    }

    #[test]
    fn every_ui_icon_path_is_embedded() {
        let icons = [
            UiIcon::ArrowLeft,
            UiIcon::Search,
            UiIcon::Sparkles,
            UiIcon::Clipboard,
            UiIcon::Folder,
            UiIcon::File,
            UiIcon::Settings,
            UiIcon::Command,
            UiIcon::AppGrid,
            UiIcon::Calculator,
            UiIcon::WindowSplit,
            UiIcon::Link,
            UiIcon::Snippet,
            UiIcon::Emoji,
            UiIcon::Display,
            UiIcon::Audio,
            UiIcon::System,
            UiIcon::Moon,
            UiIcon::Power,
            UiIcon::Refresh,
            UiIcon::Gamepad,
            UiIcon::Code,
            UiIcon::Target,
            UiIcon::Shield,
        ];
        for icon in icons {
            assert_icon_loads(ui_icon_path(icon));
        }
    }
}
