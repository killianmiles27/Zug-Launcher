//! Embedded vector icons and category/settings/subview icon helpers (UI-POLISH).
//!
//! All colours and sizes come from `zug_ui::Tokens::get()`. Worker `ui-icons`
//! replaces these placeholder tiles with crisp embedded SVGs served through
//! [`crate::assets::ZugAssets`].

use gpui::{div, px, Div, FontWeight, IntoElement, ParentElement, Styled};
use zug_config::SettingsPage;
use zug_lab::state::Row;
use zug_ui::Tokens;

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

/// Crisp 20 px icon tile for a search result row (used when no live `.ico`
/// image is available).
pub fn row_icon_tile(row: &Row) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let subtitle_style = &tokens.type_.row_subtitle;
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(layout.row_icon))
        .rounded(px(6.0))
        .bg(gpui_color(tokens.color.tag_bg))
        .child(
            div()
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child(category_glyph(row)),
        )
}

/// Crisp sidebar icon tile for a Settings page.
pub fn settings_page_icon(page: SettingsPage, selected: bool) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let glyph = match page {
        SettingsPage::General => "\u{2699}",
        SettingsPage::Launcher => "\u{25C6}",
        SettingsPage::Shortcuts => "\u{2318}",
        SettingsPage::Keyboard => "\u{2328}",
        SettingsPage::CloudSync => "\u{2601}",
        SettingsPage::Advanced => "\u{2692}",
        SettingsPage::About => "\u{24D8}",
        SettingsPage::Ai => "\u{2726}",
        SettingsPage::Applications => "\u{25A3}",
        SettingsPage::Browser => "\u{25CE}",
        SettingsPage::Extensions => "\u{29C9}",
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(layout.row_icon))
        .rounded(px(6.0))
        .bg(gpui_color(if selected {
            tokens.color.tag_bg
        } else {
            tokens.color.kbd_bg
        }))
        .text_size(px(tokens.type_.section_header.size))
        .text_color(gpui_color(if selected {
            tokens.color.accent
        } else {
            tokens.color.text_secondary
        }))
        .child(glyph)
}

/// Renders a named UI icon at `size_px` using token colours.
pub fn ui_icon(icon: UiIcon, size_px: f32) -> impl IntoElement {
    let tokens = Tokens::get();
    let glyph = match icon {
        UiIcon::ArrowLeft => "\u{2190}",
        UiIcon::Search => "\u{2315}",
        UiIcon::Sparkles => "\u{2726}",
        UiIcon::Clipboard => "\u{25A4}",
        UiIcon::Folder => "\u{25A2}",
        UiIcon::File => "\u{25A1}",
        UiIcon::Settings => "\u{2699}",
        UiIcon::Command => "\u{203A}",
        UiIcon::AppGrid => "\u{25A3}",
        UiIcon::Calculator => "\u{003D}",
        UiIcon::WindowSplit => "\u{25EB}",
        UiIcon::Link => "\u{2197}",
        UiIcon::Snippet => "\u{276E}",
        UiIcon::Emoji => "\u{263A}",
        UiIcon::Display => "\u{25A8}",
        UiIcon::Audio => "\u{266A}",
        UiIcon::System => "\u{26A1}",
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(size_px))
        .text_size(px(tokens.type_.row_subtitle.size))
        .text_color(gpui_color(tokens.color.text_secondary))
        .child(glyph)
}
