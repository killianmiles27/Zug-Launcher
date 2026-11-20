//! Embedded vector icons and category/settings/subview icon helpers (UI-POLISH).
//!
//! Every tile paints a crisp embedded SVG from `assets/icons/` (served by
//! [`crate::assets::ZugAssets`]) at ~14 px inside a token-pure 20 px
//! rounded tile, tinted with colours from `zug_ui::Tokens::get()` — never
//! a hard-coded hex. The pure mappings ([`row_icon`],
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

/// The embedded SVG + token tint for `row`, chosen by `row.id` / `row.tag`.
///
/// Pure mapping (no rendering) so the table is unit-testable: AI gets
/// sparkles, commands keep their domain glyph, apps fall back to the
/// grid when no `.ico` is available.
pub fn row_icon(row: &Row) -> RowIcon {
    let colors = &Tokens::get().color;
    let id = row.id.as_str();
    let tag = row.tag.as_str();
    if id == "quick-ai" || tag.eq_ignore_ascii_case("ai") {
        RowIcon {
            path: "icons/sparkles.svg",
            fg: colors.accent,
            bg: colors.tag_bg,
        }
    } else if id.contains("calculator") || tag == "Calculator" {
        RowIcon {
            path: "icons/calculator.svg",
            fg: colors.accent,
            bg: colors.tag_bg,
        }
    } else if id.contains("clipboard") || tag == "clipboard" {
        RowIcon {
            path: "icons/clipboard.svg",
            fg: colors.tag_text,
            bg: colors.tag_bg,
        }
    } else if id == "search-files"
        || id == "search-file"
        || id == "file"
        || tag.eq_ignore_ascii_case("file")
        || tag.eq_ignore_ascii_case("folder")
    {
        RowIcon {
            path: "icons/folder.svg",
            fg: colors.accent,
            bg: colors.tag_bg,
        }
    } else if id.starts_with("quicklink:") {
        RowIcon {
            path: "icons/link.svg",
            fg: colors.accent,
            bg: colors.tag_bg,
        }
    } else if id.contains("snippet") {
        RowIcon {
            path: "icons/snippet.svg",
            fg: colors.tag_text,
            bg: colors.tag_bg,
        }
    } else if id.starts_with("window-") {
        RowIcon {
            path: "icons/window-split.svg",
            fg: colors.tag_text,
            bg: colors.tag_bg,
        }
    } else if id.starts_with("settings:")
        || id == "open-settings"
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
            fg: colors.warning,
            bg: colors.kbd_bg,
        }
    } else if id.contains("volume")
        || id.contains("audio")
        || id.contains("mic")
        || id.contains("mute")
        || tag == "audio"
    {
        RowIcon {
            path: "icons/audio.svg",
            fg: colors.success,
            bg: colors.kbd_bg,
        }
    } else if id.contains("emoji") || tag == "emoji" {
        RowIcon {
            path: "icons/emoji.svg",
            fg: colors.warning,
            bg: colors.kbd_bg,
        }
    } else if tag == "Application" {
        RowIcon {
            path: "icons/app-grid.svg",
            fg: colors.tag_text,
            bg: colors.tag_bg,
        }
    } else {
        RowIcon {
            path: "icons/command.svg",
            fg: colors.text_secondary,
            bg: colors.kbd_bg,
        }
    }
}

/// Crisp 20 px icon tile for a search result row (used when no live `.ico`
/// image is available): the row's embedded SVG at 14 px, centred on the
/// mapped token background.
pub fn row_icon_tile(row: &Row) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let icon = row_icon(row);
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(layout.row_icon))
        .rounded(px(6.0))
        .bg(gpui_color(icon.bg))
        .child(
            svg()
                .path(icon.path)
                .size(px(14.0))
                .text_color(gpui_color(icon.fg)),
        )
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

/// Crisp sidebar icon tile for a Settings page: the page's embedded SVG
/// at 14 px, accent-on-`tag_bg` when selected, secondary-on-`kbd_bg`
/// otherwise.
pub fn settings_page_icon(page: SettingsPage, selected: bool) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let (fg, bg) = if selected {
        (tokens.color.accent, tokens.color.tag_bg)
    } else {
        (tokens.color.text_secondary, tokens.color.kbd_bg)
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(layout.row_icon))
        .rounded(px(6.0))
        .bg(gpui_color(bg))
        .child(
            svg()
                .path(settings_page_icon_path(page))
                .size(px(14.0))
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
                colors.accent,
                colors.tag_bg,
            ),
            (
                "search-ai",
                "ai",
                "icons/sparkles.svg",
                colors.accent,
                colors.tag_bg,
            ),
            (
                "__zug_calculator",
                "Calculator",
                "icons/calculator.svg",
                colors.accent,
                colors.tag_bg,
            ),
            (
                "open-calculator",
                "Command",
                "icons/calculator.svg",
                colors.accent,
                colors.tag_bg,
            ),
            (
                "clipboard-history",
                "Command",
                "icons/clipboard.svg",
                colors.tag_text,
                colors.tag_bg,
            ),
            (
                "search-files",
                "Command",
                "icons/folder.svg",
                colors.accent,
                colors.tag_bg,
            ),
            (
                "notes.txt",
                "File",
                "icons/folder.svg",
                colors.accent,
                colors.tag_bg,
            ),
            (
                "docs",
                "Folder",
                "icons/folder.svg",
                colors.accent,
                colors.tag_bg,
            ),
            (
                "quicklink:docs",
                "Command",
                "icons/link.svg",
                colors.accent,
                colors.tag_bg,
            ),
            (
                "snippet:greeting",
                "Command",
                "icons/snippet.svg",
                colors.tag_text,
                colors.tag_bg,
            ),
            (
                "window-left-half",
                "Command",
                "icons/window-split.svg",
                colors.tag_text,
                colors.tag_bg,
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
                colors.text_secondary,
                colors.kbd_bg,
            ),
            (
                "toggle-hdr",
                "Command",
                "icons/display.svg",
                colors.warning,
                colors.kbd_bg,
            ),
            (
                "brightness-up",
                "Command",
                "icons/display.svg",
                colors.warning,
                colors.kbd_bg,
            ),
            (
                "toggle-night-light",
                "Command",
                "icons/display.svg",
                colors.warning,
                colors.kbd_bg,
            ),
            (
                "open-display-settings",
                "Command",
                "icons/display.svg",
                colors.warning,
                colors.kbd_bg,
            ),
            (
                "raise-volume",
                "Command",
                "icons/audio.svg",
                colors.success,
                colors.kbd_bg,
            ),
            (
                "mute-volume",
                "Command",
                "icons/audio.svg",
                colors.success,
                colors.kbd_bg,
            ),
            (
                "switch-audio-output",
                "Command",
                "icons/audio.svg",
                colors.success,
                colors.kbd_bg,
            ),
            (
                "open-emoji-panel",
                "Command",
                "icons/emoji.svg",
                colors.warning,
                colors.kbd_bg,
            ),
            (
                "arc",
                "Application",
                "icons/app-grid.svg",
                colors.tag_text,
                colors.tag_bg,
            ),
            (
                "sleep",
                "Command",
                "icons/command.svg",
                colors.text_secondary,
                colors.kbd_bg,
            ),
            (
                "file-explorer",
                "Application",
                "icons/app-grid.svg",
                colors.tag_text,
                colors.tag_bg,
            ),
            (
                "window-next-display",
                "Command",
                "icons/window-split.svg",
                colors.tag_text,
                colors.tag_bg,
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
        ];
        for icon in icons {
            assert_icon_loads(ui_icon_path(icon));
        }
    }
}
