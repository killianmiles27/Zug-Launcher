//! Embedded vector icons and studio-palette icon tiles (UI-POLISH, redesign).
//!
//! Every glyph is a crisp embedded SVG from `assets/icons/` (served by
//! [`crate::assets::ZugAssets`]). Tiles are **flat studio swatches**: a solid
//! `palette.studio_*` fill, a `radii.control` (5 px) corner and an ink chosen
//! by contrast ([`ink_on`]) so the glyph clears the 3:1 icon floor in *both*
//! Zug Midnight Blue and Zug Crisp Ice — deep-navy ink on the bright azure
//! studios, white ink on the darker cobalt/violet ones.
//!
//! Applications whose real `.ico` was not extracted (always the case in lab)
//! render a **monogram tile**: the app's first letter on a deterministic
//! studio colour derived from its id ([`app_tile_color`]). Six apps no longer
//! share one identical blue placeholder — each one gets its own letter and
//! swatch, and the same app always gets the same swatch.
//!
//! Quick AI never uses `danger` red: its sparkles sit on `palette.presence`
//! (sky blue in Crisp Ice, cyan in Midnight Blue), which is the warm
//! "ask something" cue in DESIGN.md.
//!
//! **Row glyphs are specific.** Windows Settings rows stay monochrome (no box,
//! they are links into the OS, not app launches) but every category gets its
//! own glyph ([`settings_row_icon_path`]) instead of one gear for all ~212
//! rows; files use `icons/file.svg` while folders keep the folder glyph; and
//! clipboard rows resolve a per-kind glyph through [`clipboard_kind_icon`].
//! The pure mappings ([`row_icon`], [`settings_row_icon_path`],
//! [`settings_page_icon_path`], [`ui_icon_path`], [`clipboard_kind_icon`]) are
//! unit-tested; [`category_glyph`] stays the symbol table pinned by the footer
//! tests.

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
/// `accent_ink` is white in Zug Crisp Ice and deep navy in Zug Midnight Blue,
/// so it is right for most swatches; `ink` is the opposite. Picking the better
/// of the two keeps every glyph above the 3:1 icon floor without a third
/// colour.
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

/// The Zug Settings page a `settings:<page>` id points at (if any).
fn settings_page_for_id(id: &str) -> Option<SettingsPage> {
    let slug = id.strip_prefix("settings:")?;
    SettingsPage::ALL
        .iter()
        .copied()
        .find(|page| page.id() == slug)
}

/// Lowercased id slug + title + subtitle, the haystack the category table
/// matches against.
///
/// `win-setting:<slug>` (the ~212 Windows deep links, subtitle = the Windows
/// category) and `settings:<page>` (Zug's own pages) are stripped to words, so
/// `win-setting:powersleep` reads as `power sleep` and still finds the power
/// glyph.
fn settings_haystack(row: &Row) -> String {
    let slug = row
        .id
        .strip_prefix("win-setting:")
        .or_else(|| row.id.strip_prefix("settings:"))
        .unwrap_or(row.id.as_str())
        .replace([':', '-', '_', '/', '&'], " ");
    format!("{slug} {} {}", row.title, row.subtitle).to_ascii_lowercase()
}

/// Category → glyph table for Windows Settings rows, most specific first.
///
/// The set of embedded line icons is fixed (`assets/icons/`), so a few related
/// categories share one metaphor (printers and files both read as a document,
/// troubleshooting and time both read as a cycle) rather than falling back to
/// the gear.
const SETTINGS_ICON_TABLE: &[(&[&str], &str)] = &[
    // Display, projection and night light.
    (
        &[
            "display",
            "brightness",
            "night light",
            "hdr",
            "resolution",
            "monitor",
            "screen",
            "graphics",
        ],
        "icons/display.svg",
    ),
    // Sound and voice.
    (
        &[
            "sound",
            "audio",
            "volume",
            "speaker",
            "microphone",
            "voice",
            "spatial",
        ],
        "icons/audio.svg",
    ),
    // Bluetooth pairing.
    (&["bluetooth", "pair", "wireless"], "icons/link.svg"),
    // Network and connectivity.
    (
        &[
            "network", "wi-fi", "wifi", "ethernet", "vpn", "proxy", "internet", "hotspot",
            "airplane", "cellular", "dns", "sharing", "mail",
        ],
        "icons/globe.svg",
    ),
    // Printing and scanners.
    (&["printer", "printing", "scanner", "fax"], "icons/file.svg"),
    // Keyboard, mouse, pen, touch and typing.
    (
        &[
            "keyboard",
            "mouse",
            "touchpad",
            "pen",
            "typing",
            "text input",
            "cursor",
            "touch",
        ],
        "icons/keyboard.svg",
    ),
    // Gaming.
    (
        &["gaming", "game", "controller", "xbox"],
        "icons/gamepad.svg",
    ),
    // Privacy, security and sign-in.
    (
        &[
            "privacy",
            "security",
            "firewall",
            "permission",
            "defender",
            "virus",
            "ransomware",
            "sign-in",
            "sign in",
            "windows hello",
            "password",
            "fingerprint",
            "face recognition",
            "pin",
        ],
        "icons/shield.svg",
    ),
    // Installed, default and startup apps.
    (
        &[
            "apps",
            "installed",
            "uninstall",
            "optional features",
            "features",
            "startup",
            "background apps",
        ],
        "icons/app-grid.svg",
    ),
    // Power and battery.
    (
        &[
            "power",
            "battery",
            "sleep",
            "hibernate",
            "energy",
            "fast startup",
            "lid",
        ],
        "icons/power.svg",
    ),
    // Personalization: themes, colours, wallpaper, taskbar, lock screen.
    (
        &[
            "personalization",
            "personalisation",
            "theme",
            "background",
            "wallpaper",
            "color",
            "colour",
            "lock screen",
            "taskbar",
            "start menu",
            "fonts",
            "title bar",
            "transparency",
            "accent",
        ],
        "icons/moon.svg",
    ),
    // Time, language and region. `time` (not `date`) is the key: `date` is a
    // substring of `update`, which would paint the clock on Windows Update.
    (
        &["time", "calendar", "language", "region", "speech", "clock"],
        "icons/refresh.svg",
    ),
    // Updates and delivery optimisation.
    (
        &["update", "upgrade", "delivery optimization", "insider"],
        "icons/cloud.svg",
    ),
    // Accessibility aids.
    (
        &[
            "accessibility",
            "narrator",
            "magnifier",
            "contrast",
            "caption",
            "visual effect",
            "text size",
        ],
        "icons/search.svg",
    ),
    // Accounts and family.
    (
        &[
            "account",
            "family",
            "other users",
            "email",
            "work or school",
            "your info",
        ],
        "icons/emoji.svg",
    ),
    // Troubleshooting, recovery and reset.
    (
        &["troubleshoot", "recovery", "reset", "restore", "backup"],
        "icons/refresh.svg",
    ),
    // System information and activation.
    (
        &["about", "system info", "activation", "specifications"],
        "icons/info.svg",
    ),
    // Storage.
    (&["storage", "disk", "drive", "sense"], "icons/folder.svg"),
    // Multitasking, projection, remote desktop and virtual desktops.
    (
        &[
            "multitasking",
            "snap",
            "window",
            "remote desktop",
            "projecting",
            "desktop",
        ],
        "icons/window-split.svg",
    ),
    // Clipboard.
    (&["clipboard"], "icons/clipboard.svg"),
    // Developer surfaces.
    (
        &["developer", "terminal", "command prompt"],
        "icons/code.svg",
    ),
    // Notifications and focus.
    (
        &["notification", "focus assist", "do not disturb", "quieter"],
        "icons/target.svg",
    ),
    // Search and indexing.
    (&["search", "indexing"], "icons/search.svg"),
    // Folders and tools.
    (
        &["folder", "explorer", "control panel", "tool"],
        "icons/folder.svg",
    ),
    // Category fallbacks: a generic `Devices` row is an input-device row and a
    // generic `System` row is system information.
    (&["devices"], "icons/keyboard.svg"),
    (&["system"], "icons/info.svg"),
];

fn fnv1a_pair(a: &str, b: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in a.as_bytes().iter().chain(&[0xff]).chain(b.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The embedded SVG asset for a Windows Settings row.
///
/// Zug's own `settings:<page>` rows reuse [`settings_page_icon_path`] so the
/// search row and the Settings sidebar never disagree. Windows deep links
/// (`win-setting:<slug>`) resolve through the category table on their
/// slug, title and category subtitle; anything unrecognised keeps the gear, so
/// a new catalog entry still renders cleanly. Results are memoized by `row.id`
/// (verified against a zero-allocation title/subtitle fingerprint) so rendering
/// 30+ visible settings rows per frame does zero substring scans.
pub fn settings_row_icon_path(row: &Row) -> &'static str {
    if let Some(page) = settings_page_for_id(row.id.as_str()) {
        return settings_page_icon_path(page);
    }
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (u64, &'static str)>>,
    > = std::sync::OnceLock::new();
    let fingerprint = fnv1a_pair(&row.title, &row.subtitle);
    if !row.id.is_empty() {
        let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(cached_fp, path)) = guard.get(row.id.as_str()) {
            if cached_fp == fingerprint {
                return path;
            }
        }
    }
    let haystack = settings_haystack(row);
    let mut resolved = "icons/settings.svg";
    for (keywords, path) in SETTINGS_ICON_TABLE {
        if keywords.iter().any(|keyword| haystack.contains(keyword)) {
            resolved = path;
            break;
        }
    }
    if !row.id.is_empty() {
        let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < 1024 {
            guard.insert(row.id.clone(), (fingerprint, resolved));
        }
    }
    resolved
}

/// Per-kind clipboard row glyph (Image / Link / File / Color / Text).
///
/// Clipboard history used to paint the same clipboard SVG on every row. Each
/// stored kind now gets its own line icon, so an image, a URL, a file, a
/// colour swatch and plain text are distinguishable at a glance. Matching is
/// case-insensitive and accepts the short forms the clipboard store uses
/// (`url`, `colour`, `txt`, …); anything unknown falls back to the text glyph.
pub fn clipboard_kind_icon(kind: &str) -> &'static str {
    let kind = kind.trim().to_ascii_lowercase();
    if kind.contains("image")
        || matches!(
            kind.as_str(),
            "img" | "png" | "jpg" | "jpeg" | "gif" | "webp"
        )
    {
        "icons/display.svg"
    } else if kind.contains("link") || matches!(kind.as_str(), "url" | "uri" | "hyperlink") {
        "icons/link.svg"
    } else if kind.contains("file") || kind.contains("path") || kind.contains("folder") {
        "icons/file.svg"
    } else if kind.contains("color") || kind.contains("colour") || kind.contains("swatch") {
        "icons/sparkles.svg"
    } else {
        // Text is the default: plain text, code, numbers, unknown kinds.
        "icons/clipboard.svg"
    }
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
    // Windows Settings links are resolved before any command heuristic: ids
    // like `win-setting:powersleep` or `win-setting:sound` must get their
    // category glyph, never a command tile (a bare `contains("sleep")` used to
    // paint the moon on the power page). Monochrome, no swatch: `row_icon_tile`
    // keeps them box-free.
    if is_windows_settings(row)
        || id.starts_with("settings:")
        || tag.eq_ignore_ascii_case("setting")
        || tag.eq_ignore_ascii_case("settings")
    {
        return RowIcon {
            glyph: RowGlyph::Svg(settings_row_icon_path(row)),
            fg: palette.muted,
            bg: palette.surface,
        };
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
    } else if id == "search-files" || id == "search-file" || id == "open-files" {
        // The "Search Files" command: a folder is the honest glyph.
        svg_tile("icons/folder.svg", palette.studio_design, palette)
    } else if id == "file" || tag.eq_ignore_ascii_case("file") {
        // A file result keeps the file glyph; only folders get the folder.
        svg_tile("icons/file.svg", palette.studio_design, palette)
    } else if tag.eq_ignore_ascii_case("folder") {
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
        // Desktop-catalog file rows carry a dedicated tag; keep the file/folder
        // split the same way the id-based branch above does.
        let path = if tag == "File" {
            "icons/file.svg"
        } else {
            "icons/folder.svg"
        };
        svg_tile(path, palette.studio_design, palette)
    } else {
        svg_tile("icons/command.svg", palette.studio_doc, palette)
    }
}

/// Crisp 20 px icon tile for a search result row.
///
/// Built-in commands get a solid studio swatch (`radii.control` = 5 px) with
/// the contrast-picked ink. Applications without a real icon get a monogram
/// tile. Windows Settings rows get a clean monochrome 18 px glyph for their
/// category, no box.
pub fn row_icon_tile(row: &Row) -> Div {
    row_icon_tile_for(row, &active_palette())
}

/// [`row_icon_tile`] for an explicit palette (used by tests for both themes).
pub fn row_icon_tile_for(row: &Row, palette: &ResolvedPalette) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let icon = row_icon_for(row, palette);
    if is_windows_settings(row) {
        // Category glyph, still monochrome: a Settings row is a link into the
        // OS, so it never gets a studio swatch.
        let path = icon.svg_path().unwrap_or("icons/settings.svg");
        return div()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(layout.row_icon))
            .child(
                svg()
                    .path(path)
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
        test_row_with_subtitle(id, tag, "Sub")
    }

    fn test_row_with_subtitle(id: &str, tag: &str, subtitle: &str) -> Row {
        Row {
            id: id.to_owned(),
            title: "Title".to_owned(),
            subtitle: subtitle.to_owned(),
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
            ("settings:keyboard", "Windows Settings"),
            ("win-setting:sound", "Windows Settings"),
            ("win-setting:wifi", "Windows Settings"),
            ("win-setting:bluetooth", "Windows Settings"),
            ("win-setting:privacy-general", "Windows Settings"),
            ("win-setting:windows-update", "Windows Settings"),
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
                RowGlyph::Svg("icons/file.svg"),
                palette.studio_design,
            ),
            (
                "docs",
                "Folder",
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

    #[test]
    fn file_rows_use_the_file_glyph_and_folders_keep_the_folder() {
        let palette = light();
        let file = row_icon_for(&test_row("C:\\Users\\dev\\notes.txt", "File"), &palette);
        assert_eq!(file.svg_path(), Some("icons/file.svg"));
        let folder = row_icon_for(&test_row("C:\\Users\\dev\\Documents", "Folder"), &palette);
        assert_eq!(folder.svg_path(), Some("icons/folder.svg"));
        // The Search Files command still reads as a folder, not a file.
        let command = row_icon_for(&test_row("search-files", "Command"), &palette);
        assert_eq!(command.svg_path(), Some("icons/folder.svg"));
        // The bare `file` id is a file glyph too.
        let bare = row_icon_for(&test_row("file", "Command"), &palette);
        assert_eq!(bare.svg_path(), Some("icons/file.svg"));
        for icon in [file, folder, command, bare] {
            assert_icon_loads(icon.svg_path().expect("svg glyph"));
        }
    }

    #[test]
    fn windows_settings_rows_get_category_glyphs() {
        // (id, title, Windows category subtitle, expected glyph)
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "win-setting:display",
                "Display Settings",
                "System",
                "icons/display.svg",
            ),
            (
                "win-setting:sound",
                "Sound Settings",
                "System",
                "icons/audio.svg",
            ),
            (
                "win-setting:wifi",
                "Wi-Fi",
                "Network & internet",
                "icons/globe.svg",
            ),
            (
                "win-setting:bluetooth",
                "Bluetooth & devices",
                "Devices",
                "icons/link.svg",
            ),
            (
                "win-setting:printers-scanners",
                "Printers & scanners",
                "Devices",
                "icons/file.svg",
            ),
            (
                "win-setting:privacy-general",
                "Privacy",
                "Privacy & security",
                "icons/shield.svg",
            ),
            (
                "win-setting:installed-apps",
                "Installed apps",
                "Apps",
                "icons/app-grid.svg",
            ),
            (
                "win-setting:powersleep",
                "Power & sleep",
                "System",
                "icons/power.svg",
            ),
            (
                "win-setting:personalization",
                "Personalization",
                "Personalization",
                "icons/moon.svg",
            ),
            (
                "win-setting:date-time",
                "Date & time",
                "Time & language",
                "icons/refresh.svg",
            ),
            (
                "win-setting:windows-update",
                "Windows Update",
                "Windows Update",
                "icons/cloud.svg",
            ),
            (
                "win-setting:ease-of-access",
                "Accessibility",
                "Accessibility",
                "icons/search.svg",
            ),
            (
                "win-setting:yourinfo",
                "Your info",
                "Accounts",
                "icons/emoji.svg",
            ),
            (
                "win-setting:gaming-gamebar",
                "Game bar",
                "Gaming",
                "icons/gamepad.svg",
            ),
            (
                "win-setting:storage-sense",
                "Storage sense",
                "System",
                "icons/folder.svg",
            ),
            (
                "win-setting:multitasking",
                "Multitasking",
                "System",
                "icons/window-split.svg",
            ),
            ("win-setting:about", "About", "System", "icons/info.svg"),
            // Nothing recognisable: the gear still renders, never a blank.
            (
                "win-setting:mystery",
                "Mystery",
                "Other",
                "icons/settings.svg",
            ),
        ];
        let palette = light();
        let mut glyphs = std::collections::HashSet::new();
        for (id, title, subtitle, expected) in cases {
            let mut row = test_row_with_subtitle(id, "Windows Settings", subtitle);
            row.title = (*title).to_owned();
            let icon = row_icon_for(&row, &palette);
            assert_eq!(icon.svg_path(), Some(*expected), "glyph for {id}");
            assert_eq!(icon.fg, palette.muted, "{id} stays monochrome");
            assert_eq!(icon.bg, palette.surface, "{id} never paints a swatch");
            assert_icon_loads(expected);
            glyphs.insert(*expected);
        }
        assert!(
            glyphs.len() >= 14,
            "categories must not collapse to one gear"
        );

        // Zug's own pages reuse the Settings sidebar glyph so row and sidebar
        // never disagree.
        let page_cases: &[(&str, &str)] = &[
            ("settings:general", "icons/settings.svg"),
            ("settings:keyboard", "icons/keyboard.svg"),
            ("settings:cloud-sync", "icons/cloud.svg"),
            ("settings:about", "icons/info.svg"),
            ("settings:ai", "icons/sparkles.svg"),
            ("settings:applications", "icons/app-grid.svg"),
            ("settings:browser", "icons/globe.svg"),
            ("settings:extensions", "icons/puzzle.svg"),
        ];
        for (id, expected) in page_cases {
            let row = test_row_with_subtitle(id, "Windows Settings", "");
            assert_eq!(
                settings_row_icon_path(&row),
                *expected,
                "Settings page glyph for {id}"
            );
            assert_icon_loads(expected);
        }
    }

    #[test]
    fn the_shipped_windows_catalog_gets_category_glyphs() {
        // The real ~212-row catalog: every row must resolve to an embedded
        // glyph and the catalog as a whole must use many glyphs, not one gear.
        let items = zug_win::settings::search_items();
        assert!(items.len() >= 200, "catalog size: {}", items.len());
        let mut glyphs = std::collections::BTreeSet::new();
        let mut gears = 0usize;
        for item in items {
            let row = Row {
                id: item.id,
                title: item.title,
                subtitle: item.subtitle,
                tag: "Windows Settings".to_owned(),
                score: ScoreBreakdown {
                    total: 0.0,
                    match_score: 0.0,
                    frecency: 0.0,
                },
            };
            let path = settings_row_icon_path(&row);
            assert_icon_loads(path);
            if path == "icons/settings.svg" {
                gears += 1;
            }
            glyphs.insert(path);
        }
        assert!(
            glyphs.len() >= 12,
            "the catalog collapsed into {} glyph(s): {glyphs:?}",
            glyphs.len()
        );
        assert!(gears * 5 < 200, "{gears} rows still fall back to the gear");
    }

    #[test]
    fn clipboard_kinds_get_distinct_glyphs() {
        let cases: &[(&str, &str)] = &[
            ("Image", "icons/display.svg"),
            ("Link", "icons/link.svg"),
            ("File", "icons/file.svg"),
            ("Color", "icons/sparkles.svg"),
            ("Text", "icons/clipboard.svg"),
        ];
        let mut seen = std::collections::HashSet::new();
        for (kind, path) in cases {
            assert_eq!(clipboard_kind_icon(kind), *path, "clipboard kind {kind}");
            assert!(seen.insert(*path), "{kind} must not share a glyph");
            assert_icon_loads(path);
            // Matching is case-insensitive and uses the store's short forms.
            assert_eq!(clipboard_kind_icon(&kind.to_ascii_lowercase()), *path);
        }
        assert_eq!(clipboard_kind_icon("url"), "icons/link.svg");
        assert_eq!(clipboard_kind_icon("colour"), "icons/sparkles.svg");
        assert_eq!(clipboard_kind_icon(" png "), "icons/display.svg");
        assert_eq!(clipboard_kind_icon("text/plain"), "icons/clipboard.svg");
        assert_eq!(clipboard_kind_icon("mystery"), "icons/clipboard.svg");
    }
}
