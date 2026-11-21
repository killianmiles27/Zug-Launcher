//! Embedded vector icons and category/settings/subview icon helpers (UI-POLISH).
//!
//! Every tile paints a crisp embedded SVG from `assets/icons/` (served by
//! [`crate::assets::ZugAssets`]). Built-in commands and Settings categories
//! get a solid 20x20 rounded-5px squircle badge in a category fill with a
//! bright white glyph inside; Windows Settings rows get a clean monochrome
//! glyph with no box. The pure mappings ([`row_icon`],
//! [`settings_page_icon_path`], [`ui_icon_path`]) are unit-tested;
//! [`category_glyph`] stays the symbol table pinned by the footer tests.

use gpui::{div, px, svg, Div, IntoElement, ParentElement, Styled};
use zug_config::SettingsPage;
use zug_lab::state::Row;
use zug_ui::{Rgba, Tokens};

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

/// One row's icon: the embedded asset path plus the token foreground
/// (glyph tint) and background (tile) colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowIcon {
    pub path: &'static str,
    pub fg: Rgba,
    pub bg: Rgba,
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

fn is_windows_settings(row: &Row) -> bool {
    row.tag == "Windows Settings"
}

/// The embedded SVG + token tint for `row`, chosen by `row.id` / `row.tag`.
///
/// Pure mapping (no rendering) so the table is unit-testable: AI gets
/// sparkles, commands keep their domain glyph, apps fall back to the
/// grid when no `.ico` is available. Built-in commands get solid squircle
/// badges (white glyph on a category fill); Windows Settings rows are
/// rendered monochrome without a box by [`row_icon_tile`].
pub fn row_icon(row: &Row) -> RowIcon {
    let colors = &Tokens::get().color;
    let id = row.id.as_str();
    let tag = row.tag.as_str();
    let fg = colors.text_primary;
    if id == "quick-ai" || tag.eq_ignore_ascii_case("ai") {
        RowIcon {
            path: "icons/sparkles.svg",
            fg,
            bg: colors.danger,
        }
    } else if id == "check-updates" || id.contains("update") || tag.eq_ignore_ascii_case("update") {
        RowIcon {
            path: "icons/refresh.svg",
            fg,
            bg: colors.success,
        }
    } else if id == "toggle-game-mode" || id.contains("game") {
        RowIcon {
            path: "icons/gamepad.svg",
            fg,
            bg: colors.accent,
        }
    } else if id == "sleep" || id == "hibernate" || id.contains("sleep") {
        RowIcon {
            path: "icons/moon.svg",
            fg,
            bg: colors.text_secondary,
        }
    } else if id == "restart" || id == "shut-down" || id == "shutdown" || id.contains("shut") {
        RowIcon {
            path: "icons/power.svg",
            fg,
            bg: colors.danger,
        }
    } else if id.contains("hyper")
        || id.contains("keyboard")
        || tag.eq_ignore_ascii_case("keyboard")
    {
        RowIcon {
            path: "icons/keyboard.svg",
            fg,
            bg: colors.accent_strong,
        }
    } else if id == "toggle-do-not-disturb" || id.contains("do-not-disturb") || id.contains("focus")
    {
        RowIcon {
            path: "icons/target.svg",
            fg,
            bg: colors.success,
        }
    } else if id.contains("calculator") || tag == "Calculator" {
        RowIcon {
            path: "icons/calculator.svg",
            fg,
            bg: colors.warning,
        }
    } else if id.contains("clipboard") || tag == "clipboard" {
        RowIcon {
            path: "icons/clipboard.svg",
            fg,
            bg: colors.warning,
        }
    } else if id == "search-files"
        || id == "search-file"
        || id == "file"
        || tag.eq_ignore_ascii_case("file")
        || tag.eq_ignore_ascii_case("folder")
    {
        RowIcon {
            path: "icons/folder.svg",
            fg,
            bg: colors.accent,
        }
    } else if id.starts_with("quicklink:") {
        RowIcon {
            path: "icons/link.svg",
            fg,
            bg: colors.accent_strong,
        }
    } else if id.contains("snippet") {
        RowIcon {
            path: "icons/snippet.svg",
            fg,
            bg: colors.accent_strong,
        }
    } else if id.contains("developer")
        || tag.eq_ignore_ascii_case("developer")
        || id.contains("code")
    {
        RowIcon {
            path: "icons/code.svg",
            fg,
            bg: colors.accent_strong,
        }
    } else if id.contains("browser") || tag.eq_ignore_ascii_case("browser") {
        RowIcon {
            path: "icons/globe.svg",
            fg,
            bg: colors.accent,
        }
    } else if id.contains("extension") || tag.eq_ignore_ascii_case("extension") {
        RowIcon {
            path: "icons/puzzle.svg",
            fg,
            bg: colors.tag_text,
        }
    } else if id.starts_with("window-") || id.contains("window") && id.contains("split") {
        RowIcon {
            path: "icons/window-split.svg",
            fg,
            bg: colors.accent,
        }
    } else if id == "open-settings" {
        RowIcon {
            path: "icons/settings.svg",
            fg: colors.text_primary,
            bg: colors.text_tertiary,
        }
    } else if id.starts_with("settings:")
        || tag == "Windows Settings"
        || tag.eq_ignore_ascii_case("setting")
        || tag.eq_ignore_ascii_case("settings")
    {
        RowIcon {
            path: "icons/settings.svg",
            fg: colors.text_secondary,
            bg: colors.kbd_bg,
        }
    } else if id == "toggle-hdr"
        || id.contains("brightness")
        || id.contains("display")
        || id.contains("night-light")
        || tag == "display"
    {
        RowIcon {
            path: "icons/display.svg",
            fg,
            bg: colors.accent,
        }
    } else if id.contains("volume")
        || id.contains("audio")
        || id.contains("mic")
        || id.contains("mute")
        || tag == "audio"
    {
        RowIcon {
            path: "icons/audio.svg",
            fg,
            bg: colors.success,
        }
    } else if id.contains("emoji") || tag == "emoji" {
        RowIcon {
            path: "icons/emoji.svg",
            fg,
            bg: colors.warning,
        }
    } else if tag == "Application" {
        RowIcon {
            path: "icons/app-grid.svg",
            fg,
            bg: colors.text_secondary,
        }
    } else if tag == "File" || tag == "Folder" {
        RowIcon {
            path: "icons/folder.svg",
            fg,
            bg: colors.accent,
        }
    } else {
        RowIcon {
            path: "icons/command.svg",
            fg,
            bg: colors.text_secondary,
        }
    }
}

/// Crisp 20 px icon tile for a search result row.
///
/// Built-in commands get a solid 20x20 rounded-5px squircle badge
/// (category fill + white 13 px glyph). Windows Settings rows get a
/// clean monochrome 18 px glyph with no box.
pub fn row_icon_tile(row: &Row) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let icon = row_icon(row);
    if is_windows_settings(row) {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(layout.row_icon))
            .child(
                svg()
                    .path(icon.path)
                    .size(px(18.0))
                    .text_color(gpui_color(tokens.color.text_secondary)),
            )
    } else {
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(layout.row_icon))
            .rounded(px(5.0))
            .bg(gpui_color(icon.bg))
            .child(
                svg()
                    .path(icon.path)
                    .size(px(13.0))
                    .text_color(gpui_color(icon.fg)),
            )
    }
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

fn settings_page_badge(page: SettingsPage) -> Rgba {
    let colors = &Tokens::get().color;
    match page {
        SettingsPage::General => colors.accent,
        SettingsPage::Launcher => colors.accent_strong,
        SettingsPage::Shortcuts => colors.warning,
        SettingsPage::Keyboard => colors.accent,
        SettingsPage::CloudSync => colors.tag_text,
        SettingsPage::Advanced => colors.text_secondary,
        SettingsPage::About => colors.text_secondary,
        SettingsPage::Ai => colors.danger,
        SettingsPage::Applications => colors.accent,
        SettingsPage::Browser => colors.accent,
        SettingsPage::Extensions => colors.success,
    }
}

/// Crisp sidebar icon tile for a Settings page: solid 20x20 rounded-5px
/// squircle badge (category fill + white 13 px glyph) for every page.
pub fn settings_page_icon(page: SettingsPage, _selected: bool) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let bg = settings_page_badge(page);
    let _fg = tokens.color.text_primary;
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(layout.row_icon))
        .rounded(px(5.0))
        .bg(gpui_color(bg))
        .child(
            svg()
                .path(settings_page_icon_path(page))
                .size(px(13.0))
                .text_color(gpui_color(colors_white())),
        )
}

fn colors_white() -> Rgba {
    Tokens::get().color.text_primary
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

/// Renders a named UI icon at `size_px`, tinted `text_secondary`.
pub fn ui_icon(icon: UiIcon, size_px: f32) -> impl IntoElement {
    let tokens = Tokens::get();
    svg()
        .path(ui_icon_path(icon))
        .size(px(size_px))
        .text_color(gpui_color(tokens.color.text_secondary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;
    use zug_lab::state::ScoreBreakdown;

    use crate::assets::ZugAssets;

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

    #[test]
    fn row_icon_maps_id_and_tag_to_svg_and_token_tint() {
        let colors = &Tokens::get().color;
        let cases: &[(&str, &str, &str, Rgba, Rgba)] = &[
            (
                "quick-ai",
                "Command",
                "icons/sparkles.svg",
                colors.text_primary,
                colors.danger,
            ),
            (
                "search-ai",
                "ai",
                "icons/sparkles.svg",
                colors.text_primary,
                colors.danger,
            ),
            (
                "__zug_calculator",
                "Calculator",
                "icons/calculator.svg",
                colors.text_primary,
                colors.warning,
            ),
            (
                "open-calculator",
                "Command",
                "icons/calculator.svg",
                colors.text_primary,
                colors.warning,
            ),
            (
                "clipboard-history",
                "Command",
                "icons/clipboard.svg",
                colors.text_primary,
                colors.warning,
            ),
            (
                "search-files",
                "Command",
                "icons/folder.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "notes.txt",
                "File",
                "icons/folder.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "docs",
                "Folder",
                "icons/folder.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "quicklink:docs",
                "Command",
                "icons/link.svg",
                colors.text_primary,
                colors.accent_strong,
            ),
            (
                "snippet:greeting",
                "Command",
                "icons/snippet.svg",
                colors.text_primary,
                colors.accent_strong,
            ),
            (
                "window-left-half",
                "Command",
                "icons/window-split.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "settings:general",
                "Windows Settings",
                "icons/settings.svg",
                colors.text_secondary,
                colors.kbd_bg,
            ),
            (
                "open-settings",
                "Command",
                "icons/settings.svg",
                colors.text_primary,
                colors.text_tertiary,
            ),
            (
                "toggle-hdr",
                "Command",
                "icons/display.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "brightness-up",
                "Command",
                "icons/display.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "toggle-night-light",
                "Command",
                "icons/display.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "open-display-settings",
                "Command",
                "icons/display.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "raise-volume",
                "Command",
                "icons/audio.svg",
                colors.text_primary,
                colors.success,
            ),
            (
                "mute-volume",
                "Command",
                "icons/audio.svg",
                colors.text_primary,
                colors.success,
            ),
            (
                "switch-audio-output",
                "Command",
                "icons/audio.svg",
                colors.text_primary,
                colors.success,
            ),
            (
                "open-emoji-panel",
                "Command",
                "icons/emoji.svg",
                colors.text_primary,
                colors.warning,
            ),
            (
                "arc",
                "Application",
                "icons/app-grid.svg",
                colors.text_primary,
                colors.text_secondary,
            ),
            (
                "sleep",
                "Command",
                "icons/moon.svg",
                colors.text_primary,
                colors.text_secondary,
            ),
            (
                "file-explorer",
                "Application",
                "icons/app-grid.svg",
                colors.text_primary,
                colors.text_secondary,
            ),
            (
                "window-next-display",
                "Command",
                "icons/window-split.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "check-updates",
                "Command",
                "icons/refresh.svg",
                colors.text_primary,
                colors.success,
            ),
            (
                "toggle-game-mode",
                "Command",
                "icons/gamepad.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "restart",
                "Command",
                "icons/power.svg",
                colors.text_primary,
                colors.danger,
            ),
            (
                "toggle-hyper-key",
                "Command",
                "icons/keyboard.svg",
                colors.text_primary,
                colors.accent_strong,
            ),
            (
                "toggle-do-not-disturb",
                "Command",
                "icons/target.svg",
                colors.text_primary,
                colors.success,
            ),
            (
                "open-browser",
                "Command",
                "icons/globe.svg",
                colors.text_primary,
                colors.accent,
            ),
            (
                "open-developer-tools",
                "Command",
                "icons/code.svg",
                colors.text_primary,
                colors.accent_strong,
            ),
            (
                "open-extensions",
                "Command",
                "icons/puzzle.svg",
                colors.text_primary,
                colors.tag_text,
            ),
        ];
        for (id, tag, path, fg, bg) in cases {
            let icon = row_icon(&test_row(id, tag));
            assert_eq!(icon.path, *path, "icon for {id}/{tag}");
            assert_eq!(icon.fg, *fg, "tint for {id}/{tag}");
            assert_eq!(icon.bg, *bg, "tile for {id}/{tag}");
            assert_icon_loads(icon.path);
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
