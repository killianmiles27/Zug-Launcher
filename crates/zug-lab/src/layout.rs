//! Layout dump for lab instances (LAB-04).
//!
//! [`LayoutNode`] is the element-tree contract between the running lab
//! window and `cargo xtask ui-lint`:
//!
//! * `zugctl layout --json` prints a [`LayoutNode`] tree over the
//!   automation pipe (see [`crate::rpc`]);
//! * `xtask ui-lint` checks the same tree against
//!   `docs/spec/design-tokens.toml` for the 9 rules in
//!   `docs/spec/test-harness.md`.
//!
//! The canonical builder is [`build_layout`]. It projects the current
//! [`crate::state::StateSnapshot`] (query, selection, ranked rows) onto the
//! token geometry, so the dump is deterministic for any query without
//! waiting for the SRCH-* GPUI views. A future GPUI view will replace the
//! projection, but the [`LayoutNode`] contract stays the same.
//!
//! Geometry mirrors the real views, not a private grid:
//!
//! * the launcher tree follows `crates/zug-app/src/views/root.rs`
//!   (`root_shell` → 56 px `search_bar`, 1 px divider, `result_list`, 40 px
//!   footer) — full-width chrome, rows at the 40 px `row_height` pitch with
//!   no gutter, one inline line per row (title + subtitle + right-aligned
//!   type tag), with the quiet-row rules of that file applied: a subtitle
//!   or tag that only restates the title is omitted entirely (no empty
//!   node), and a kept tag shows its human label (`files` → `Files`,
//!   `display` → `Display`, …), never the raw search slug;
//! * `snapshot.actions_open` appends the `Ctrl+K` panel as an `overlay`
//!   node (320 px card, right 12 px, `footer_height + 8` from the bottom),
//!   matching `crates/zug-app/src/ui_actions.rs`;
//! * a Settings screen replaces the launcher tree with the 208 px rail +
//!   content pane + footer of `crates/zug-app/src/settings.rs`.
//!
//! **Settings state.** [`StateSnapshot`](crate::state::StateSnapshot) has no
//! `settings_open` field yet (`crates/zug-lab/src/state.rs` is outside the
//! harness' owned paths), so [`settings_page`] derives it from the recorded
//! events exactly the way `LauncherView` reacts to them: `ctrl+,`,
//! `open-settings`, or a `settings:<page>` deep link opens Settings and a
//! later `esc` closes it. When the state grows the real field, only that
//! function changes.
//!
//! All colors, sizes and geometry below mirror
//! `docs/spec/design-tokens.toml` verbatim. Each colored node carries a
//! `token_source` (`"color.text_primary"`, …) naming the token it came
//! from, and the unit test `builder_colors_match_token_file` embeds that
//! file and fails when a mirror drifts. `xtask ui-lint` enforces the same
//! property on every dump and also resolves each `token_source` through the
//! `[color_dark]` table, so a dark-theme contrast regression is caught even
//! though this projection mirrors the light `[color]` values literally.

use serde::{Deserialize, Serialize};

use crate::row_text::{footer_count_label, primary_action_label, visible_subtitle, visible_tag};
use crate::state::{Row, StateSnapshot};

/// Logical-pixel rectangle. Coordinates are relative to the window origin
/// (the root node sits at `0, 0`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Bounds {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

/// Text style for a node (`type.*` token).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Font {
    pub family: String,
    pub size: f32,
    pub weight: u16,
}

impl Font {
    pub fn new(family: impl Into<String>, size: f32, weight: u16) -> Self {
        Self {
            family: family.into(),
            size,
            weight,
        }
    }
}

/// One element in the layout dump. See the module docs for the contract.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutNode {
    /// Element kind: `window`, `search-bar`, `search-input`, `list`,
    /// `section-header`, `row`, `row-icon`, `row-title`, `row-subtitle`,
    /// `row-tag`, `footer`, …
    pub role: String,
    pub bounds: Bounds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<Font>,
    /// Foreground hex (`#RRGGBB` or `#RRGGBBAA`), e.g. `"#E9EEF8FF"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Surface/button background hex, when the node paints one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Visible text is cut (ellipsis). Fails ui-lint `text-truncated`
    /// unless `truncatable` is set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// This element is allowed to truncate its text.
    #[serde(default)]
    pub truncatable: bool,
    /// The node is clipped by its parent's viewport (informational; the
    /// hard failure is `overflow` when bounds leave the window).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clipped: bool,
    /// The node is clickable; ui-lint `hit-target` requires it to be at
    /// least 24×24 px (see `layout.min_hit_target`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hit_target: bool,
    /// This node is a row-icon slot. ui-lint `icon-missing` requires
    /// `icon` to be present and neither empty nor `"fallback"`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub icon_slot: bool,
    /// Icon name for icon slots (`"app:toggle-hdr"`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The node is painted out of flow (an absolutely positioned overlay
    /// such as the `Ctrl+K` action panel). ui-lint `overlap` only compares
    /// in-flow siblings, so an overlay may cover the list it floats over
    /// without being reported as a broken layout.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overlay: bool,
    /// Absolute text baseline in logical px (window origin). ui-lint
    /// `baseline` compares the offset `baseline_y - bounds.y` within each
    /// role so aligned rows spaced by the row pitch still pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_y: Option<f32>,
    /// Token this node's `color` came from, e.g. `"color.text_primary"`.
    /// `None` with a color is a ui-lint `token` failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_source: Option<String>,
    /// Token this node's `background` came from. Mirrors
    /// [`Self::token_source`] for the surface color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_token_source: Option<String>,
    /// `[top, right, bottom, left]` padding in logical px. ui-lint
    /// `grid` requires every component to sit on the 4 px spacing grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<LayoutNode>,
}

impl LayoutNode {
    /// Leaf node with no children (tests and simple leaves).
    pub fn leaf(role: impl Into<String>, bounds: Bounds) -> Self {
        Self {
            role: role.into(),
            bounds,
            text: None,
            font: None,
            color: None,
            background: None,
            truncated: false,
            truncatable: false,
            clipped: false,
            hit_target: false,
            icon_slot: false,
            icon: None,
            overlay: false,
            baseline_y: None,
            token_source: None,
            background_token_source: None,
            padding: None,
            children: Vec::new(),
        }
    }

    /// Total number of nodes in this tree (including self).
    pub fn node_count(&self) -> usize {
        1 + self
            .children
            .iter()
            .map(LayoutNode::node_count)
            .sum::<usize>()
    }
}

// Token mirrors. Each value is copied verbatim from
// `docs/spec/design-tokens.toml`; `builder_colors_match_token_file` and
// `xtask ui-lint` (token rule) fail when a mirror drifts. 8-digit
// `#RRGGBBAA` is used throughout; lint compares parsed RGBA so the 6-digit
// form in the token file (`#4C8DFF`) matches.
pub const TOKEN_WINDOW_WIDTH: f32 = 750.0;
pub const TOKEN_WINDOW_HEIGHT: f32 = 474.0;
pub const TOKEN_SEARCH_BAR_HEIGHT: f32 = 56.0;
pub const TOKEN_ROW_HEIGHT: f32 = 40.0;
pub const TOKEN_FOOTER_HEIGHT: f32 = 40.0;
pub const TOKEN_ROW_ICON: f32 = 20.0;
pub const TOKEN_MIN_HIT_TARGET: f32 = 24.0;
pub const TOKEN_FONT_FAMILY: &str = "Archivo";
pub const TOKEN_PLACEHOLDER: &str = "Search for apps and commands…";
// Mirrors `[color]` in `docs/spec/design-tokens.toml` (Zug Crisp Ice light
// tokens; `[color_dark]` is resolved by `xtask ui-lint` from these names).
pub const TOKEN_COLOR_WINDOW_TINT: &str = "#F4F7FCFF";
pub const TOKEN_COLOR_DIVIDER: &str = "#D3DFEEFF";
pub const TOKEN_COLOR_ACCENT: &str = "#1D4ED8FF";
pub const TOKEN_COLOR_ACCENT_SOFT: &str = "#2563EB18";
pub const TOKEN_COLOR_ROW_HOVER: &str = "#E6EDF7FF";
pub const TOKEN_COLOR_TEXT_PRIMARY: &str = "#0F172AFF";
pub const TOKEN_COLOR_TEXT_SECONDARY: &str = "#475569FF";
pub const TOKEN_COLOR_TEXT_TERTIARY: &str = "#475569FF";
pub const TOKEN_COLOR_TAG_BG: &str = "#E4ECF7FF";
pub const TOKEN_COLOR_TAG_TEXT: &str = "#1D4ED8FF";

// Geometry inside the window (logical px), mirroring
// `crates/zug-app/src/ui_root.rs`. Every pad/gap is a `layout.spacing` value
// (4/8/12/16/24), so the dump stays on the lint grid by construction.
/// 1 px hairline: `glass::hairline_thickness() == spacing[0] / lint.grid`.
const HAIRLINE: f32 = 1.0;
/// `search_bar` `.px(px(layout.spacing[3]))`.
const SEARCH_PAD_X: f32 = 16.0;
/// `result_list` `.px(px(layout.spacing[1]))`.
const LIST_PAD_X: f32 = 8.0;
/// `result_list` `.py(px(layout.spacing[0]))`.
const LIST_PAD_Y: f32 = 4.0;
/// `result_row` `.px(px(layout.spacing[2]))`.
const ROW_PAD_X: f32 = 12.0;
/// `section_header` line box.
const HEADER_HEIGHT: f32 = 20.0;
/// `footer` `.px(px(layout.spacing[3]))`.
const FOOTER_PAD_X: f32 = 16.0;
/// `result_list` has `.gap(px(0.0))`: rows stack at the 40 px row pitch.
const ROW_GAP: f32 = 0.0;
/// Settings rail width (`settings.rs::SIDEBAR_WIDTH`).
const SETTINGS_RAIL: f32 = 208.0;
/// Settings sidebar rows: 32 px high, 2 px apart (`settings.rs`).
const SETTINGS_NAV_PITCH: f32 = 34.0;

/// The nine pages `settings.rs::VISIBLE_SETTINGS_PAGES` shows in the rail
/// (`SettingsPage::title()` labels).
const SETTINGS_PAGES: [&str; 9] = [
    "General",
    "Launcher",
    "AI",
    "Shortcuts",
    "Keyboard",
    "Applications",
    "Cloud Sync",
    "Advanced",
    "About",
];

/// Approximate advance width of `text` at `size` px in Archivo (mean glyph
/// advance ≈ 0.62 em). The dump has no text shaper; this models the width
/// so sibling bounds stay disjoint and truncation is reported honestly.
fn text_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * size * 0.62
}

/// The Settings page the recorded events put the launcher on, if any.
///
/// `StateSnapshot` has no `settings_open` field (see the module docs), so
/// this mirrors `LauncherView`'s reaction to the same events.
fn settings_page(snapshot: &StateSnapshot) -> Option<String> {
    let mut page: Option<String> = None;
    for event in &snapshot.events {
        match (event.kind.as_str(), event.detail.as_str()) {
            ("key", "ctrl+,") | ("action", "open-settings") | ("action", "settings") => {
                page = Some("General".to_owned());
            }
            ("action", detail) => {
                if let Some(slug) = detail.strip_prefix("settings:") {
                    page = Some(page_title(slug));
                }
            }
            ("key", "esc" | "escape") => page = None,
            _ => {}
        }
    }
    page
}

/// `"cloud-sync"` → `"Cloud Sync"` for the Settings H1 (the labels of
/// `SettingsPage::title()`; only `ai` is not plain title case).
fn page_title(slug: &str) -> String {
    let slug = slug.trim().to_ascii_lowercase();
    if slug == "ai" {
        return "AI".to_owned();
    }
    let words: Vec<String> = slug
        .split(['-', '_', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        "General".to_owned()
    } else {
        words.join(" ")
    }
}

/// The footer text a toast paints, or `None` when the toast is noise
/// (`root.rs::toast_tone`/`is_toast_noise` + `humanize_toast`): the
/// initial/bookkeeping messages (`Ready`, `Zug opened`, `Idle`,
/// `Actions open|closed`) are never news, and raw dispatch ids
/// (`Action <id> invoked`) become `Action complete`. The semantic dot
/// has no dump node, so only the human text is projected.
fn footer_toast_text(message: &str) -> Option<String> {
    let trimmed = message.trim();
    if matches!(
        trimmed,
        "" | "Ready" | "Zug opened" | "Idle" | "Actions open" | "Actions closed"
    ) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("action ") && lower.ends_with(" invoked") {
        return Some("Action complete".to_owned());
    }
    Some(trimmed.to_owned())
}

/// Projects `snapshot` onto the token window tree. A closed launcher
/// (`visible == false`) dumps as the bare window: none of its children
/// exist on screen, so only the root is returned.
pub fn build_layout(snapshot: &StateSnapshot) -> LayoutNode {
    let window = LayoutNode {
        background: Some(TOKEN_COLOR_WINDOW_TINT.to_owned()),
        background_token_source: Some("color.window_tint".to_owned()),
        ..LayoutNode::leaf(
            "window",
            Bounds::new(0.0, 0.0, TOKEN_WINDOW_WIDTH, TOKEN_WINDOW_HEIGHT),
        )
    };
    if !snapshot.visible {
        return window;
    }

    // Settings owns the whole window while it is open: the launcher list is
    // not on screen (settings.rs::settings_shell).
    if let Some(page) = settings_page(snapshot) {
        return LayoutNode {
            children: vec![
                build_settings_sidebar(&page),
                build_settings_pane(&page),
                build_settings_divider(),
                build_settings_footer(),
            ],
            ..window
        };
    }

    let mut children = vec![
        build_search(snapshot),
        build_divider(),
        build_list(snapshot),
        build_footer(snapshot),
    ];
    if snapshot.actions_open {
        children.push(build_action_panel(snapshot));
    }
    LayoutNode { children, ..window }
}

/// The 1 px rule between the search bar and the list (`ui_root::divider`).
fn build_divider() -> LayoutNode {
    let bounds = Bounds::new(0.0, TOKEN_SEARCH_BAR_HEIGHT, TOKEN_WINDOW_WIDTH, HAIRLINE);
    LayoutNode {
        background: Some(TOKEN_COLOR_DIVIDER.to_owned()),
        background_token_source: Some("color.divider".to_owned()),
        ..LayoutNode::leaf("divider", bounds)
    }
}

fn build_search(snapshot: &StateSnapshot) -> LayoutNode {
    let bounds = Bounds::new(0.0, 0.0, TOKEN_WINDOW_WIDTH, TOKEN_SEARCH_BAR_HEIGHT);
    let input_text = if snapshot.query.is_empty() {
        TOKEN_PLACEHOLDER.to_owned()
    } else {
        snapshot.query.clone()
    };
    // `ui_root::search_bar`: logo + gap(12) + input row + right-aligned
    // `Quick AI  Tab` hint of `logo_size * 5 + spacing[1]` = 108 px.
    let hint_width = TOKEN_ROW_ICON * 5.0 + 8.0;
    let icon_bounds = Bounds::new(SEARCH_PAD_X, 18.0, TOKEN_ROW_ICON, TOKEN_ROW_ICON);
    let icon = LayoutNode {
        icon: Some("logo".to_owned()),
        color: Some(TOKEN_COLOR_ACCENT.to_owned()),
        token_source: Some("color.accent".to_owned()),
        ..LayoutNode::leaf("search-icon", icon_bounds)
    };
    let hint_bounds = Bounds::new(
        TOKEN_WINDOW_WIDTH - SEARCH_PAD_X - hint_width,
        18.0,
        hint_width,
        20.0,
    );
    let hint = LayoutNode {
        text: Some("Quick AI  Tab".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.0, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        baseline_y: Some(18.0 + 15.0),
        ..LayoutNode::leaf("quick-ai-hint", hint_bounds)
    };
    let input_x = SEARCH_PAD_X + TOKEN_ROW_ICON + 12.0;
    let input_bounds = Bounds::new(input_x, 16.0, hint_bounds.x - 12.0 - input_x, 24.0);
    let input = LayoutNode {
        text: Some(input_text),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 17.0, 500)),
        color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
        token_source: Some("color.text_primary".to_owned()),
        baseline_y: Some(16.0 + 18.0),
        ..LayoutNode::leaf("search-input", input_bounds)
    };
    LayoutNode {
        hit_target: true,
        padding: Some([16.0, 16.0, 16.0, 16.0]),
        background: Some(TOKEN_COLOR_ROW_HOVER.to_owned()),
        background_token_source: Some("color.row_hover".to_owned()),
        children: vec![icon, input, hint],
        ..LayoutNode::leaf("search-bar", bounds)
    }
}

fn build_list(snapshot: &StateSnapshot) -> LayoutNode {
    let y = TOKEN_SEARCH_BAR_HEIGHT + HAIRLINE;
    let height = TOKEN_WINDOW_HEIGHT - TOKEN_FOOTER_HEIGHT - y;
    let bounds = Bounds::new(0.0, y, TOKEN_WINDOW_WIDTH, height);
    let inner_w = TOKEN_WINDOW_WIDTH - LIST_PAD_X * 2.0;
    let mut children = Vec::new();

    // `ui_root::section_header`: list px(8) + header px(12) == the x = 20 rail
    // the row icons sit on.
    let header_bounds = Bounds::new(
        LIST_PAD_X + 12.0,
        y + LIST_PAD_Y,
        inner_w - 24.0,
        HEADER_HEIGHT,
    );
    let section_title = snapshot
        .sections
        .first()
        .map(|section| section.title.clone())
        .unwrap_or_else(|| "Commands".to_owned());
    children.push(LayoutNode {
        text: Some(section_title),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 11.5, 600)),
        color: Some(TOKEN_COLOR_TEXT_TERTIARY.to_owned()),
        token_source: Some("color.text_tertiary".to_owned()),
        baseline_y: Some(header_bounds.y + 14.0),
        ..LayoutNode::leaf("section-header", header_bounds)
    });

    // Only rows inside the list viewport are painted; the real list scrolls
    // the rest, so a long catalog must not report rows below the window.
    let first_row_y = header_bounds.bottom();
    let viewport_bottom = bounds.bottom() - LIST_PAD_Y;
    for (index, row) in snapshot.rows.iter().enumerate() {
        let row_y = first_row_y + index as f32 * (TOKEN_ROW_HEIGHT + ROW_GAP);
        if row_y + TOKEN_ROW_HEIGHT > viewport_bottom + 0.01 {
            break;
        }
        children.push(build_row(row, index, row_y, inner_w, snapshot.selection));
    }

    LayoutNode {
        padding: Some([LIST_PAD_Y, LIST_PAD_X, LIST_PAD_Y, LIST_PAD_X]),
        children,
        ..LayoutNode::leaf("list", bounds)
    }
}

/// One `ui_root::result_row`: a 40 px rounded pill with the icon, the inline
/// title + subtitle line and the right-aligned type tag.
fn build_row(row: &Row, index: usize, row_y: f32, inner_w: f32, selection: usize) -> LayoutNode {
    let row_bounds = Bounds::new(LIST_PAD_X, row_y, inner_w, TOKEN_ROW_HEIGHT);
    let selected = index == selection;
    let background = selected.then(|| TOKEN_COLOR_ACCENT_SOFT.to_owned());
    let background_token_source = selected.then(|| "color.accent_soft".to_owned());

    let icon_bounds = Bounds::new(
        row_bounds.x + ROW_PAD_X,
        row_y + (TOKEN_ROW_HEIGHT - TOKEN_ROW_ICON) / 2.0,
        TOKEN_ROW_ICON,
        TOKEN_ROW_ICON,
    );
    let icon = LayoutNode {
        icon_slot: true,
        icon: Some(format!("app:{}", row.id)),
        color: Some(TOKEN_COLOR_ACCENT.to_owned()),
        token_source: Some("color.accent".to_owned()),
        ..LayoutNode::leaf("row-icon", icon_bounds)
    };

    // Quiet rows (`root.rs::visible_subtitle`/`visible_tag`): a subtitle
    // or tag that only restates the title paints nothing on screen, so
    // the dump omits the node entirely instead of echoing the raw search
    // data. A kept tag shows its human label, never the raw slug, and
    // reserves only its own width; a suppressed one reserves nothing.
    let subtitle_text = visible_subtitle(row).map(ToOwned::to_owned);
    let tag = visible_tag(row).map(|label| {
        // The type tag is a right-aligned text column, not a chip: its
        // box is the modelled text width, pinned to the row's padding.
        let tag_width = text_width(&label, 12.0).clamp(48.0, 96.0);
        let tag_bounds = Bounds::new(
            row_bounds.right() - ROW_PAD_X - tag_width,
            row_y + 11.0,
            tag_width,
            18.0,
        );
        (
            tag_bounds,
            LayoutNode {
                text: Some(label),
                font: Some(Font::new(TOKEN_FONT_FAMILY, 12.0, 400)),
                color: Some(
                    if selected {
                        TOKEN_COLOR_TEXT_PRIMARY
                    } else {
                        TOKEN_COLOR_TEXT_SECONDARY
                    }
                    .to_owned(),
                ),
                token_source: Some(
                    if selected {
                        "color.text_primary"
                    } else {
                        "color.text_secondary"
                    }
                    .to_owned(),
                ),
                baseline_y: Some(row_y + 26.0),
                ..LayoutNode::leaf("row-tag", tag_bounds)
            },
        )
    });

    // Title and (visible) subtitle share one line (`result_middle`), so
    // the subtitle starts after the modelled title width and both
    // baselines coincide. With no subtitle the title may take the whole
    // remaining line, as `row_text_layout` gives it the full width.
    let text_x = row_bounds.x + ROW_PAD_X + TOKEN_ROW_ICON + 12.0;
    let text_right = match &tag {
        // The row's `spacing[2]` gap precedes a painted tag.
        Some((tag_bounds, _)) => tag_bounds.x - 12.0,
        None => row_bounds.right() - ROW_PAD_X,
    };
    let text_budget = (text_right - text_x).max(0.0);
    let title_measured = text_width(&row.title, 14.0);
    let title_width = if subtitle_text.is_none() {
        title_measured.min(text_budget)
    } else {
        title_measured.min((text_budget * 0.6).max(0.0))
    };
    let title_bounds = Bounds::new(text_x, row_y + 11.0, title_width, 18.0);
    let title = LayoutNode {
        text: Some(row.title.clone()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 14.0, 600)),
        color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
        token_source: Some("color.text_primary".to_owned()),
        truncated: title_measured > title_width + 0.5,
        truncatable: true,
        baseline_y: Some(row_y + 26.0),
        ..LayoutNode::leaf("row-title", title_bounds)
    };
    let subtitle = subtitle_text.map(|text| {
        let subtitle_x = title_bounds.right() + 8.0;
        let subtitle_measured = text_width(&text, 12.5);
        let subtitle_width = subtitle_measured.min((text_budget - title_width - 8.0).max(0.0));
        // A selected row sits on `accent_soft`; `text_secondary` is the
        // muted ink, so the highlight promotes its subtitle to primary.
        let (subtitle_color, subtitle_source) = if selected {
            (TOKEN_COLOR_TEXT_PRIMARY, "color.text_primary")
        } else {
            (TOKEN_COLOR_TEXT_SECONDARY, "color.text_secondary")
        };
        let subtitle_bounds = Bounds::new(subtitle_x, row_y + 13.0, subtitle_width, 14.0);
        LayoutNode {
            text: Some(text),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
            color: Some(subtitle_color.to_owned()),
            token_source: Some(subtitle_source.to_owned()),
            truncated: subtitle_measured > subtitle_width + 0.5,
            truncatable: true,
            baseline_y: Some(row_y + 26.0),
            ..LayoutNode::leaf("row-subtitle", subtitle_bounds)
        }
    });

    let mut children = vec![icon, title];
    children.extend(subtitle);
    children.extend(tag.map(|(_, node)| node));
    LayoutNode {
        hit_target: true,
        padding: Some([0.0, ROW_PAD_X, 0.0, ROW_PAD_X]),
        background,
        background_token_source,
        children,
        ..LayoutNode::leaf("row", row_bounds)
    }
}

fn build_footer(snapshot: &StateSnapshot) -> LayoutNode {
    let y = TOKEN_WINDOW_HEIGHT - TOKEN_FOOTER_HEIGHT;
    let bounds = Bounds::new(0.0, y, TOKEN_WINDOW_WIDTH, TOKEN_FOOTER_HEIGHT);
    // `root.rs::footer_interactive`: a real toast (humanised, primary
    // ink, `row_subtitle` size) wins the left side; noise toasts
    // (`Ready`, `Zug opened`, …) are never painted, so the quiet
    // status count (`type_tag` size, muted ink) shows instead. The
    // search bar already carries the mark, so the footer repeats no
    // logo: the left text starts on the footer's `spacing[3]` gutter.
    // Both inks keep their `token_source`, which ui-lint resolves
    // through `[color]` and `[color_dark]` alike.
    let toast = snapshot
        .toasts
        .last()
        .and_then(|toast| footer_toast_text(&toast.message));
    let (context, font_size, color, token_source) = match &toast {
        Some(message) => (
            message.clone(),
            12.5,
            TOKEN_COLOR_TEXT_PRIMARY,
            "color.text_primary",
        ),
        None => (
            footer_count_label(snapshot),
            12.0,
            TOKEN_COLOR_TEXT_SECONDARY,
            "color.text_secondary",
        ),
    };
    let left_bounds = Bounds::new(FOOTER_PAD_X, y + 10.0, 320.0, 20.0);
    let left = LayoutNode {
        text: Some(context),
        font: Some(Font::new(TOKEN_FONT_FAMILY, font_size, 400)),
        color: Some(color.to_owned()),
        token_source: Some(token_source.to_owned()),
        truncatable: true,
        baseline_y: Some(left_bounds.y + 14.0),
        ..LayoutNode::leaf("footer-context", left_bounds)
    };
    // Right side (`root.rs::footer_interactive`): the primary verb
    // names the selected row, then `Enter`, a hairline, then
    // `Actions` + `Ctrl K`; while the panel is open it reads
    // `Run`/`Enter` and `Close`/`Esc` instead.
    let actions_text = if snapshot.actions_open {
        "Run  Enter   Close  Esc".to_owned()
    } else {
        format!(
            "{}  Enter   Actions  Ctrl K",
            primary_action_label(snapshot.rows.get(snapshot.selection))
        )
    };
    let right_width = 250.0;
    let right_bounds = Bounds::new(
        TOKEN_WINDOW_WIDTH - FOOTER_PAD_X - right_width,
        y + 10.0,
        right_width,
        20.0,
    );
    let right = LayoutNode {
        text: Some(actions_text),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        baseline_y: Some(right_bounds.y + 14.0),
        ..LayoutNode::leaf("footer-actions", right_bounds)
    };
    LayoutNode {
        hit_target: true,
        // The real footer centres its rows (`items_center`) and only pads
        // horizontally; vertical padding would leave the 4 px grid.
        padding: Some([0.0, FOOTER_PAD_X, 0.0, FOOTER_PAD_X]),
        background: Some(TOKEN_COLOR_ROW_HOVER.to_owned()),
        background_token_source: Some("color.row_hover".to_owned()),
        children: vec![left, right],
        ..LayoutNode::leaf("footer", bounds)
    }
}

/// The `Ctrl+K` action panel (`ui_actions::action_panel_selected`): a 320 px
/// card, 12 px from the right edge and `footer_height + 8` from the bottom.
///
/// The lab state has no action model (no `zug-search` dependency), so the
/// four rows are the generic Raycast projection — the header names the real
/// selected row, the rows are labelled as a projection. The node is an
/// `overlay`: it floats over the list instead of joining its flow.
fn build_action_panel(snapshot: &StateSnapshot) -> LayoutNode {
    const ROWS: usize = 4;
    const HEADER_PAD: f32 = 8.0;
    const HEADER_HEIGHT: f32 = 20.0;
    const ROW_HEIGHT: f32 = 32.0;
    const ROW_PITCH: f32 = 34.0;
    const SEARCH_HEIGHT: f32 = 36.0;
    const WIDTH: f32 = 320.0;

    let list_top_inset = HEADER_PAD + HEADER_HEIGHT + HAIRLINE + LIST_PAD_Y;
    let list_height = ROWS as f32 * ROW_HEIGHT + (ROWS as f32 - 1.0) * 2.0;
    let height = list_top_inset + list_height + LIST_PAD_Y + HAIRLINE + SEARCH_HEIGHT;
    let x = TOKEN_WINDOW_WIDTH - 12.0 - WIDTH;
    let y = TOKEN_WINDOW_HEIGHT - TOKEN_FOOTER_HEIGHT - 8.0 - height;
    let bounds = Bounds::new(x, y, WIDTH, height);
    let title = snapshot
        .rows
        .get(snapshot.selection)
        .map(|row| row.title.clone())
        .unwrap_or_else(|| "Actions".to_owned());

    let header_title_bounds = Bounds::new(x + 8.0, y + HEADER_PAD, 190.0, HEADER_HEIGHT);
    let header_title = LayoutNode {
        text: Some(title),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 14.0, 600)),
        color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
        token_source: Some("color.text_primary".to_owned()),
        truncatable: true,
        baseline_y: Some(header_title_bounds.y + 15.0),
        ..LayoutNode::leaf("action-panel-title", header_title_bounds)
    };
    let header_meta_bounds =
        Bounds::new(x + WIDTH - 8.0 - 90.0, y + HEADER_PAD, 90.0, HEADER_HEIGHT);
    let header_meta = LayoutNode {
        text: Some("Actions".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 11.5, 500)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        baseline_y: Some(header_meta_bounds.y + 14.0),
        ..LayoutNode::leaf("action-panel-meta", header_meta_bounds)
    };

    // The actions the real panel ranks per row (`Run`, `Copy`, …) with the
    // shortcut chips `ui_actions::mono_keycap` draws.
    let projected = [
        ("Run", "Enter", "action:play"),
        ("Copy", "Ctrl+C", "action:copy"),
        ("Show in Explorer", "Ctrl+E", "action:folder"),
        ("Remove", "Ctrl+Backspace", "action:trash"),
    ];
    let mut children = vec![header_title, header_meta];
    for (index, (label, shortcut, icon)) in projected.iter().enumerate() {
        let row_y = y + list_top_inset + index as f32 * ROW_PITCH;
        let row_bounds = Bounds::new(x + 8.0, row_y, WIDTH - 16.0, ROW_HEIGHT);
        let icon_bounds = Bounds::new(
            row_bounds.x + 8.0,
            row_y + 6.0,
            TOKEN_ROW_ICON,
            TOKEN_ROW_ICON,
        );
        let icon_node = LayoutNode {
            icon_slot: true,
            icon: Some((*icon).to_owned()),
            color: Some(TOKEN_COLOR_ACCENT.to_owned()),
            token_source: Some("color.accent".to_owned()),
            ..LayoutNode::leaf("action-icon", icon_bounds)
        };
        let label_bounds = Bounds::new(icon_bounds.right() + 8.0, row_y + 6.0, 130.0, 20.0);
        let label_node = LayoutNode {
            text: Some((*label).to_owned()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
            color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
            token_source: Some("color.text_primary".to_owned()),
            truncatable: true,
            baseline_y: Some(label_bounds.y + 14.0),
            ..LayoutNode::leaf("action-label", label_bounds)
        };
        let chip_width = text_width(shortcut, 12.0).clamp(40.0, 96.0);
        let chip_bounds = Bounds::new(
            row_bounds.right() - 8.0 - chip_width,
            row_y + 6.0,
            chip_width,
            20.0,
        );
        let chip = LayoutNode {
            text: Some((*shortcut).to_owned()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.0, 400)),
            color: Some(TOKEN_COLOR_TAG_TEXT.to_owned()),
            background: Some(TOKEN_COLOR_TAG_BG.to_owned()),
            token_source: Some("color.tag_text".to_owned()),
            background_token_source: Some("color.tag_bg".to_owned()),
            baseline_y: Some(chip_bounds.y + 14.0),
            ..LayoutNode::leaf("action-shortcut", chip_bounds)
        };
        children.push(LayoutNode {
            hit_target: true,
            padding: Some([4.0, 8.0, 4.0, 8.0]),
            children: vec![icon_node, label_node, chip],
            ..LayoutNode::leaf("action-row", row_bounds)
        });
    }

    let search_bounds = Bounds::new(x, y + height - SEARCH_HEIGHT, WIDTH, SEARCH_HEIGHT);
    children.push(LayoutNode {
        text: Some("Search for actions…".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        hit_target: true,
        padding: Some([8.0, 8.0, 8.0, 8.0]),
        background: Some(TOKEN_COLOR_ROW_HOVER.to_owned()),
        background_token_source: Some("color.row_hover".to_owned()),
        baseline_y: Some(search_bounds.y + 20.0),
        ..LayoutNode::leaf("action-search", search_bounds)
    });

    LayoutNode {
        overlay: true,
        background: Some(TOKEN_COLOR_ROW_HOVER.to_owned()),
        background_token_source: Some("color.row_hover".to_owned()),
        children,
        ..LayoutNode::leaf("action-panel", bounds)
    }
}

/// Settings rail (`settings.rs::sidebar_column`): the wordmark, the search
/// well and the nine page rows on the `palette.rail` surface.
fn build_settings_sidebar(page: &str) -> LayoutNode {
    let height = TOKEN_WINDOW_HEIGHT - TOKEN_FOOTER_HEIGHT - HAIRLINE;
    let bounds = Bounds::new(0.0, 0.0, SETTINGS_RAIL, height);
    let wordmark_bounds = Bounds::new(12.0, 12.0, SETTINGS_RAIL - 24.0, 20.0);
    let wordmark = LayoutNode {
        text: Some("Settings".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 14.0, 600)),
        color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
        token_source: Some("color.text_primary".to_owned()),
        baseline_y: Some(wordmark_bounds.y + 15.0),
        ..LayoutNode::leaf("settings-wordmark", wordmark_bounds)
    };
    let search_bounds = Bounds::new(12.0, 44.0, SETTINGS_RAIL - 24.0, 32.0);
    let search = LayoutNode {
        text: Some("Search settings…".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        hit_target: true,
        padding: Some([8.0, 8.0, 8.0, 8.0]),
        background: Some(TOKEN_COLOR_TAG_BG.to_owned()),
        background_token_source: Some("color.tag_bg".to_owned()),
        baseline_y: Some(search_bounds.y + 21.0),
        ..LayoutNode::leaf("settings-search", search_bounds)
    };
    let mut children = vec![wordmark, search];
    for (index, title) in SETTINGS_PAGES.iter().enumerate() {
        let row_y = 88.0 + index as f32 * SETTINGS_NAV_PITCH;
        if row_y + 32.0 > height {
            break;
        }
        let selected = title == &page;
        let row_bounds = Bounds::new(12.0, row_y, SETTINGS_RAIL - 24.0, 32.0);
        let icon_bounds = Bounds::new(24.0, row_y + 6.0, TOKEN_ROW_ICON, TOKEN_ROW_ICON);
        let icon = LayoutNode {
            icon_slot: true,
            icon: Some("icon:settings".to_owned()),
            color: Some(
                if selected {
                    TOKEN_COLOR_ACCENT
                } else {
                    TOKEN_COLOR_TEXT_SECONDARY
                }
                .to_owned(),
            ),
            token_source: Some(
                if selected {
                    "color.accent"
                } else {
                    "color.text_secondary"
                }
                .to_owned(),
            ),
            ..LayoutNode::leaf("settings-nav-icon", icon_bounds)
        };
        let label_bounds = Bounds::new(52.0, row_y + 6.0, SETTINGS_RAIL - 76.0, 20.0);
        let label = LayoutNode {
            text: Some((*title).to_owned()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
            color: Some(
                if selected {
                    TOKEN_COLOR_TEXT_PRIMARY
                } else {
                    TOKEN_COLOR_TEXT_SECONDARY
                }
                .to_owned(),
            ),
            token_source: Some(
                if selected {
                    "color.text_primary"
                } else {
                    "color.text_secondary"
                }
                .to_owned(),
            ),
            truncatable: true,
            baseline_y: Some(label_bounds.y + 14.0),
            ..LayoutNode::leaf("settings-nav-label", label_bounds)
        };
        children.push(LayoutNode {
            hit_target: true,
            padding: Some([4.0, 8.0, 4.0, 8.0]),
            background: selected.then(|| TOKEN_COLOR_ACCENT_SOFT.to_owned()),
            background_token_source: selected.then(|| "color.accent_soft".to_owned()),
            children: vec![icon, label],
            ..LayoutNode::leaf("settings-nav-item", row_bounds)
        });
    }
    LayoutNode {
        padding: Some([12.0, 12.0, 12.0, 12.0]),
        background: Some(TOKEN_COLOR_ROW_HOVER.to_owned()),
        background_token_source: Some("color.row_hover".to_owned()),
        children,
        ..LayoutNode::leaf("settings-sidebar", bounds)
    }
}

/// Settings content pane (`settings.rs::pane_column` → top bar, page H1 and
/// the grouped card of setting rows).
fn build_settings_pane(page: &str) -> LayoutNode {
    let x = SETTINGS_RAIL;
    let width = TOKEN_WINDOW_WIDTH - SETTINGS_RAIL;
    let height = TOKEN_WINDOW_HEIGHT - TOKEN_FOOTER_HEIGHT - HAIRLINE;
    let bounds = Bounds::new(x, 0.0, width, height);

    let back_bounds = Bounds::new(x + 20.0, 8.0, 24.0, 24.0);
    let forward_bounds = Bounds::new(back_bounds.right() + 8.0, 8.0, 24.0, 24.0);
    let close_bounds = Bounds::new(x + width - 20.0 - 24.0, 8.0, 24.0, 24.0);
    let history = |role: &str, bounds: Bounds| LayoutNode {
        hit_target: true,
        icon_slot: true,
        icon: Some("icon:arrow".to_owned()),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        ..LayoutNode::leaf(role, bounds)
    };
    let top_bar = LayoutNode {
        padding: Some([8.0, 20.0, 8.0, 20.0]),
        children: vec![
            history("settings-history-back", back_bounds),
            history("settings-history-forward", forward_bounds),
            history("settings-close", close_bounds),
        ],
        ..LayoutNode::leaf("settings-top-bar", Bounds::new(x, 0.0, width, 40.0))
    };

    let title_bounds = Bounds::new(x + 20.0, 48.0, width - 40.0, 28.0);
    let title = LayoutNode {
        text: Some(page.to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 17.0, 600)),
        color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
        token_source: Some("color.text_primary".to_owned()),
        baseline_y: Some(title_bounds.y + 20.0),
        ..LayoutNode::leaf("settings-page-title", title_bounds)
    };

    let card_bounds = Bounds::new(x + 20.0, 84.0, width - 40.0, 136.0);
    let mut rows = Vec::new();
    for (index, (label, value)) in [
        ("Launch at login", "On"),
        ("Show in the menu bar", "On"),
        ("Global hotkey", "Alt+Space"),
    ]
    .iter()
    .enumerate()
    {
        let row_y = card_bounds.y + 12.0 + index as f32 * 40.0;
        let row_bounds = Bounds::new(card_bounds.x + 12.0, row_y, card_bounds.width - 24.0, 32.0);
        let label_bounds = Bounds::new(row_bounds.x + 12.0, row_y + 6.0, 300.0, 20.0);
        let label_node = LayoutNode {
            text: Some((*label).to_owned()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
            color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
            token_source: Some("color.text_primary".to_owned()),
            truncatable: true,
            baseline_y: Some(label_bounds.y + 14.0),
            ..LayoutNode::leaf("setting-row-label", label_bounds)
        };
        let value_width = text_width(value, 12.0).clamp(40.0, 120.0);
        let value_bounds = Bounds::new(
            row_bounds.right() - 12.0 - value_width,
            row_y + 6.0,
            value_width,
            20.0,
        );
        let value_node = LayoutNode {
            text: Some((*value).to_owned()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.0, 400)),
            color: Some(TOKEN_COLOR_TAG_TEXT.to_owned()),
            background: Some(TOKEN_COLOR_TAG_BG.to_owned()),
            token_source: Some("color.tag_text".to_owned()),
            background_token_source: Some("color.tag_bg".to_owned()),
            baseline_y: Some(value_bounds.y + 14.0),
            ..LayoutNode::leaf("setting-row-value", value_bounds)
        };
        rows.push(LayoutNode {
            hit_target: true,
            padding: Some([4.0, 12.0, 4.0, 12.0]),
            children: vec![label_node, value_node],
            ..LayoutNode::leaf("setting-row", row_bounds)
        });
    }
    let card = LayoutNode {
        padding: Some([12.0, 12.0, 12.0, 12.0]),
        background: Some(TOKEN_COLOR_TAG_BG.to_owned()),
        background_token_source: Some("color.tag_bg".to_owned()),
        children: rows,
        ..LayoutNode::leaf("settings-card", card_bounds)
    };

    LayoutNode {
        padding: Some([4.0, 20.0, 32.0, 20.0]),
        children: vec![top_bar, title, card],
        ..LayoutNode::leaf("settings-pane", bounds)
    }
}

/// The 1 px rule between the Settings body and its footer.
fn build_settings_divider() -> LayoutNode {
    let y = TOKEN_WINDOW_HEIGHT - TOKEN_FOOTER_HEIGHT - HAIRLINE;
    LayoutNode {
        background: Some(TOKEN_COLOR_DIVIDER.to_owned()),
        background_token_source: Some("color.divider".to_owned()),
        ..LayoutNode::leaf(
            "settings-divider",
            Bounds::new(0.0, y, TOKEN_WINDOW_WIDTH, HAIRLINE),
        )
    }
}

/// Settings footer (`settings.rs::settings_footer`): save status on the left,
/// the close hint on the right.
fn build_settings_footer() -> LayoutNode {
    let y = TOKEN_WINDOW_HEIGHT - TOKEN_FOOTER_HEIGHT;
    let bounds = Bounds::new(0.0, y, TOKEN_WINDOW_WIDTH, TOKEN_FOOTER_HEIGHT);
    let status_bounds = Bounds::new(FOOTER_PAD_X, y + 10.0, 560.0, 20.0);
    let status = LayoutNode {
        text: Some("Changes save automatically".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        truncatable: true,
        baseline_y: Some(status_bounds.y + 14.0),
        ..LayoutNode::leaf("settings-status", status_bounds)
    };
    let hint_width = 134.0;
    let hint_bounds = Bounds::new(
        TOKEN_WINDOW_WIDTH - FOOTER_PAD_X - hint_width,
        y + 10.0,
        hint_width,
        20.0,
    );
    let hint = LayoutNode {
        text: Some("Esc  Close".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        baseline_y: Some(hint_bounds.y + 14.0),
        ..LayoutNode::leaf("settings-close-hint", hint_bounds)
    };
    LayoutNode {
        hit_target: true,
        // The real footer centres its rows (`items_center`) and only pads
        // horizontally; vertical padding would leave the 4 px grid.
        padding: Some([0.0, FOOTER_PAD_X, 0.0, FOOTER_PAD_X]),
        background: Some(TOKEN_COLOR_ROW_HOVER.to_owned()),
        background_token_source: Some("color.row_hover".to_owned()),
        children: vec![status, hint],
        ..LayoutNode::leaf("settings-footer", bounds)
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` into `[r, g, b, a]`. The leading `#` is
/// required, matching `zug-ui::Rgba::parse`.
pub fn parse_hex(raw: &str) -> Option<[u8; 4]> {
    let hex = raw.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |offset: usize| u8::from_str_radix(&hex[offset..offset + 2], 16).ok();
    Some([
        byte(0)?,
        byte(2)?,
        byte(4)?,
        if hex.len() == 8 { byte(6)? } else { 0xFF },
    ])
}

/// Composites `fg` over an opaque background (straight-alpha blend).
pub fn composite_over(fg: [u8; 4], bg: [u8; 3]) -> [u8; 3] {
    let alpha = f64::from(fg[3]) / 255.0;
    let mix = |fore: u8, back: u8| -> u8 {
        (alpha * f64::from(fore) + (1.0 - alpha) * f64::from(back)).round() as u8
    };
    [mix(fg[0], bg[0]), mix(fg[1], bg[1]), mix(fg[2], bg[2])]
}

/// WCAG 2.x relative luminance of an opaque sRGB color.
pub fn relative_luminance(rgb: [u8; 3]) -> f64 {
    let channel = |value: u8| -> f64 {
        let c = f64::from(value) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
}

/// WCAG contrast ratio between `fg` (composited over `bg` when it carries
/// alpha) and `bg`.
pub fn contrast_ratio(fg: [u8; 4], bg: [u8; 3]) -> f64 {
    let effective = composite_over(fg, bg);
    let (first, second) = (relative_luminance(effective), relative_luminance(bg));
    let (hi, lo) = if first >= second {
        (first, second)
    } else {
        (second, first)
    };
    (hi + 0.05) / (lo + 0.05)
}

/// Whether two rectangles share a positive-area interior. Edge-touching
/// counts as disjoint, so stacked rows (`y + h == next.y`) never overlap.
pub fn intersects(a: Bounds, b: Bounds) -> bool {
    let overlap_x = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0);
    let overlap_y = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
    overlap_x > 0.01 && overlap_y > 0.01
}

/// Whether `value` sits on the `grid` spacing grid (within 0.01 px).
pub fn on_grid(value: f32, grid: f32) -> bool {
    if grid <= 0.0 {
        return false;
    }
    let remainder = value.rem_euclid(grid);
    remainder <= 0.01 || remainder >= grid - 0.01
}

/// Legacy litmus canvas (an old Birch Paper window tint) for the compositing
/// helper's unit test. It is **not** what `xtask ui-lint` measures against:
/// the lint composites every translucent surface over the canvas of each
/// loaded palette (`[color].window_tint`, `[color_dark].bg`).
pub const WINDOW_RGB: [u8; 3] = [0xF5, 0xF7, 0xF3];

#[cfg(test)]
mod tests {
    use super::*;

    fn open_snapshot() -> StateSnapshot {
        let state = crate::state::LabAppState::new();
        state.open()
    }

    #[test]
    fn closed_launcher_dumps_as_the_bare_window() {
        let state = crate::state::LabAppState::new();
        let snapshot = state.snapshot();
        assert!(!snapshot.visible);
        let tree = build_layout(&snapshot);
        assert_eq!(tree.role, "window");
        assert_eq!(tree.bounds, Bounds::new(0.0, 0.0, 750.0, 474.0));
        assert!(tree.children.is_empty());
        assert_eq!(
            tree.background_token_source.as_deref(),
            Some("color.window_tint")
        );
    }

    #[test]
    fn open_launcher_dumps_search_list_and_footer() {
        let snapshot = open_snapshot();
        let tree = build_layout(&snapshot);
        assert_eq!(tree.bounds, Bounds::new(0.0, 0.0, 750.0, 474.0));
        assert_eq!(tree.children.len(), 4, "{tree:?}");
        assert_eq!(tree.children[0].role, "search-bar");
        assert_eq!(tree.children[1].role, "divider");
        assert_eq!(tree.children[2].role, "list");
        assert_eq!(tree.children[3].role, "footer");
        // `ui_root::root_shell` lays the search bar full-width over the
        // window edge, not inset by a window padding.
        assert_eq!(tree.children[0].bounds, Bounds::new(0.0, 0.0, 750.0, 56.0));
        assert_eq!(tree.children[2].bounds.y, 57.0);
        assert_eq!(
            tree.children[3].bounds,
            Bounds::new(0.0, 434.0, 750.0, 40.0)
        );

        // Search input shows the placeholder while the query is empty.
        let input = &tree.children[0].children[1];
        assert_eq!(input.role, "search-input");
        assert_eq!(input.text.as_deref(), Some(TOKEN_PLACEHOLDER));
        assert_eq!(input.font.as_ref().map(|font| font.size), Some(17.0));

        // List carries the section header plus one row per ranked fixture.
        let list = &tree.children[2];
        assert_eq!(list.children[0].role, "section-header");
        assert_eq!(list.children[0].text.as_deref(), Some("Commands"));
        // The header sits on the x = 20 rail the row icons share.
        assert_eq!(list.children[0].bounds.x, 20.0);
        assert_eq!(list.children.len(), 1 + snapshot.rows.len());
        let first_row = &list.children[1];
        assert_eq!(first_row.role, "row");
        assert_eq!(first_row.bounds.height, TOKEN_ROW_HEIGHT);
        assert!(first_row.hit_target);
        // `Search Files` is a quiet row on screen: its subtitle
        // (`Find files by name`) and tag (`files`) only restate the
        // title, so the dump carries icon + title only.
        assert_eq!(first_row.children.len(), 2);
        assert_eq!(first_row.children[0].role, "row-icon");
        assert_eq!(first_row.children[0].bounds.x, 20.0);
        assert_eq!(first_row.children[1].role, "row-title");
        assert_eq!(first_row.children[1].bounds.x, 52.0);
        assert_eq!(first_row.children[1].text.as_deref(), Some("Search Files"));
        // One inline line: where a subtitle does paint, its baseline
        // coincides with the title's (the Clipboard History row).
        let clipboard_row = &list.children[4];
        assert_eq!(clipboard_row.children[1].role, "row-title");
        assert_eq!(clipboard_row.children[2].role, "row-subtitle");
        assert_eq!(
            clipboard_row.children[1].baseline_y,
            clipboard_row.children[2].baseline_y
        );
    }

    #[test]
    fn rows_stack_at_the_token_row_pitch_without_a_gutter() {
        let tree = build_layout(&open_snapshot());
        let rows: Vec<_> = tree.children[2]
            .children
            .iter()
            .filter(|node| node.role == "row")
            .collect();
        assert!(rows.len() > 1);
        for pair in rows.windows(2) {
            assert_eq!(
                pair[1].bounds.y - pair[0].bounds.y,
                TOKEN_ROW_HEIGHT,
                "result_list has gap(0): rows stack at the 40 px pitch"
            );
        }
    }

    #[test]
    fn settings_screen_replaces_the_launcher_list() {
        let state = crate::state::LabAppState::new();
        state.open();
        let snapshot = state
            .invoke_action("settings:cloud-sync")
            .expect("open settings");
        let tree = build_layout(&snapshot);
        let roles: Vec<&str> = tree
            .children
            .iter()
            .map(|node| node.role.as_str())
            .collect();
        assert_eq!(
            roles,
            vec![
                "settings-sidebar",
                "settings-pane",
                "settings-divider",
                "settings-footer"
            ],
            "{tree:?}"
        );
        // No launcher search bar or result list leaks into the dump.
        let mut flat = Vec::new();
        fn walk(node: &LayoutNode, flat: &mut Vec<String>) {
            flat.push(node.role.clone());
            for child in &node.children {
                walk(child, flat);
            }
        }
        walk(&tree, &mut flat);
        assert!(!flat
            .iter()
            .any(|role| role == "list" || role == "search-bar"));
        // The deep link selects its page in the rail and the H1.
        assert!(flat.iter().any(|role| role == "settings-page-title"));
        let mut titles: Vec<&str> = Vec::new();
        fn collect_labels<'a>(node: &'a LayoutNode, out: &mut Vec<&'a str>) {
            if node.role == "settings-nav-label" {
                if let Some(text) = node.text.as_deref() {
                    out.push(text);
                }
            }
            for child in &node.children {
                collect_labels(child, out);
            }
        }
        collect_labels(&tree, &mut titles);
        assert!(titles.contains(&"Cloud Sync"), "{titles:?}");
    }

    #[test]
    fn action_panel_is_an_overlay_above_the_list() {
        let mut snapshot = open_snapshot();
        snapshot.actions_open = true;
        let tree = build_layout(&snapshot);
        let panel = tree
            .children
            .iter()
            .find(|node| node.role == "action-panel")
            .expect("action panel node");
        assert!(panel.overlay, "the panel floats over the list");
        assert_eq!(panel.bounds.width, 320.0);
        assert_eq!(panel.bounds.right(), TOKEN_WINDOW_WIDTH - 12.0);
        assert_eq!(panel.bounds.bottom(), 474.0 - TOKEN_FOOTER_HEIGHT - 8.0);
        let rows: Vec<_> = panel
            .children
            .iter()
            .filter(|node| node.role == "action-row")
            .collect();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|row| row.hit_target));
        assert!(rows
            .iter()
            .all(|row| row.children.iter().any(|child| child.icon_slot)));
        // Header names the selected row, not a generic string.
        let header = panel
            .children
            .iter()
            .find(|node| node.role == "action-panel-title")
            .expect("panel header");
        assert_eq!(header.text, Some(snapshot.rows[0].title.clone()));
    }

    #[test]
    fn a_large_catalog_stops_at_the_list_viewport() {
        let mut snapshot = open_snapshot();
        let template = snapshot.rows[0].clone();
        snapshot.rows = (0..40)
            .map(|index| Row {
                id: format!("row-{index}"),
                title: format!("Row {index}"),
                ..template.clone()
            })
            .collect();
        let tree = build_layout(&snapshot);
        let list = &tree.children[2];
        let painted: Vec<_> = list
            .children
            .iter()
            .filter(|node| node.role == "row")
            .collect();
        assert!(painted.len() < 40, "rows are clipped to the viewport");
        let last = painted.last().expect("at least one row");
        assert!(last.bounds.bottom() <= list.bounds.bottom() + 0.01);
    }

    #[test]
    fn selected_row_carries_the_accent_surface() {
        let mut snapshot = open_snapshot();
        snapshot.selection = 1;
        let tree = build_layout(&snapshot);
        let list = &tree.children[2];
        let rows: Vec<_> = list
            .children
            .iter()
            .filter(|node| node.role == "row")
            .collect();
        assert_eq!(rows[1].background.as_deref(), Some(TOKEN_COLOR_ACCENT_SOFT));
        assert_eq!(
            rows[1].background_token_source.as_deref(),
            Some("color.accent_soft")
        );
        assert_eq!(rows[0].background, None);
    }

    #[test]
    fn typing_shows_the_query_and_ranked_title() {
        let state = crate::state::LabAppState::new();
        state.open();
        let snapshot = state.type_text("hdr").expect("type hdr");
        let tree = build_layout(&snapshot);
        let input = &tree.children[0].children[1];
        assert_eq!(input.text.as_deref(), Some("hdr"));
        let rows: Vec<_> = tree.children[2]
            .children
            .iter()
            .filter(|node| node.role == "row")
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].children[1].text.as_deref(), Some("Toggle HDR"));
        // No subtitle node (`Switch HDR on/off` only restates the
        // title); the kept tag, in its human label (`display` →
        // `Display`, never the raw slug), follows the title.
        assert_eq!(rows[0].children.len(), 3);
        assert_eq!(rows[0].children[2].role, "row-tag");
        assert_eq!(rows[0].children[2].text.as_deref(), Some("Display"));
    }

    #[test]
    fn geometry_stays_inside_the_window_and_on_grid() {
        let tree = build_layout(&open_snapshot());
        fn check(node: &LayoutNode, root: Bounds) {
            assert!(node.bounds.x >= root.x - 0.01, "{node:?}");
            assert!(node.bounds.y >= root.y - 0.01, "{node:?}");
            assert!(
                node.bounds.right() <= root.right() + 0.01,
                "{node:?} escapes the window"
            );
            assert!(
                node.bounds.bottom() <= root.bottom() + 0.01,
                "{node:?} escapes the window"
            );
            if let Some(padding) = node.padding {
                for value in padding {
                    assert!(on_grid(value, 4.0), "off-grid padding {value} in {node:?}");
                }
            }
            for child in &node.children {
                check(child, root);
            }
        }
        check(&tree, tree.bounds);
    }

    #[test]
    fn siblings_do_not_overlap_and_baselines_align() {
        let tree = build_layout(&open_snapshot());
        fn check(node: &LayoutNode) {
            for (index, left) in node.children.iter().enumerate() {
                for right in &node.children[index + 1..] {
                    assert!(
                        !intersects(left.bounds, right.bounds),
                        "{} and {} overlap",
                        left.role,
                        right.role
                    );
                }
            }
            for child in &node.children {
                check(child);
            }
        }
        check(&tree);

        // Every row-title shares the same baseline offset from its top edge.
        let list = &tree.children[2];
        let mut title_offsets = Vec::new();
        let mut subtitle_offsets = Vec::new();
        for row in list.children.iter().filter(|node| node.role == "row") {
            for child in &row.children {
                if child.role == "row-title" {
                    title_offsets.push(child.baseline_y.expect("title baseline") - child.bounds.y);
                }
                if child.role == "row-subtitle" {
                    subtitle_offsets
                        .push(child.baseline_y.expect("subtitle baseline") - child.bounds.y);
                }
            }
        }
        assert!(title_offsets.len() > 1);
        assert!(title_offsets
            .iter()
            .all(|v| (*v - title_offsets[0]).abs() <= 0.01));
        assert!(subtitle_offsets
            .iter()
            .all(|v| (*v - subtitle_offsets[0]).abs() <= 0.01));
    }

    #[test]
    fn every_row_has_a_present_icon_and_full_size_hit_targets() {
        let tree = build_layout(&open_snapshot());
        fn check(node: &LayoutNode) {
            if node.role == "row" {
                assert!(node.hit_target);
                assert!(node.bounds.width >= TOKEN_MIN_HIT_TARGET);
                assert!(node.bounds.height >= TOKEN_MIN_HIT_TARGET);
                assert!(
                    node.children
                        .iter()
                        .any(|child| child.icon_slot && child.icon.is_some()),
                    "row without icon slot: {node:?}"
                );
            }
            if node.icon_slot {
                let icon = node.icon.as_deref().unwrap_or("");
                assert!(!icon.is_empty() && icon != "fallback", "{node:?}");
            }
            for child in &node.children {
                check(child);
            }
        }
        check(&tree);
    }

    /// `(title, subtitle, tag)` as painted for each row node in `tree`.
    fn painted_rows(tree: &LayoutNode) -> Vec<(String, Option<String>, Option<String>)> {
        let list = &tree.children[2];
        list.children
            .iter()
            .filter(|node| node.role == "row")
            .map(|row| {
                let text_of = |role: &str| {
                    row.children
                        .iter()
                        .find(|child| child.role == role)
                        .and_then(|child| child.text.clone())
                };
                (
                    text_of("row-title").expect("every row has a title"),
                    text_of("row-subtitle"),
                    text_of("row-tag"),
                )
            })
            .collect()
    }

    /// Footer `(left, right)` texts of `tree`.
    fn footer_texts(tree: &LayoutNode) -> (String, String) {
        let footer = tree
            .children
            .iter()
            .find(|node| node.role == "footer")
            .expect("launcher footer");
        let text_of = |role: &str| {
            footer
                .children
                .iter()
                .find(|child| child.role == role)
                .and_then(|child| child.text.clone())
                .unwrap_or_default()
        };
        (text_of("footer-context"), text_of("footer-actions"))
    }

    #[test]
    fn idle_fixture_rows_match_the_displayed_png() {
        // `qa/after-dark/glass-idle.png`: quiet rows paint no subtitle
        // and no tag at all; only useful context and a tag that adds
        // the row's type (`Display` on Toggle HDR) survive, in human
        // labels. The raw search data (`files`, `display`, …) must
        // never leak into the dump as if it were displayed text.
        let tree = build_layout(&open_snapshot());
        assert_eq!(
            painted_rows(&tree),
            vec![
                ("Search Files".to_owned(), None, None),
                ("Search Applications".to_owned(), None, None),
                ("Toggle HDR".to_owned(), None, Some("Display".to_owned())),
                (
                    "Clipboard History".to_owned(),
                    Some("Search copied items".to_owned()),
                    None
                ),
                (
                    "Quick AI".to_owned(),
                    Some("Ask AI about selection".to_owned()),
                    None
                ),
                ("Open Settings".to_owned(), None, None),
            ]
        );
        // No raw slug survives as a tag anywhere in the idle dump.
        for (_, _, tag) in painted_rows(&tree) {
            assert!(tag.is_none_or(|tag| !matches!(
                tag.as_str(),
                "files" | "apps" | "display" | "clipboard" | "ai" | "settings"
            )));
        }
    }

    #[test]
    fn idle_and_hdr_footers_match_the_displayed_png() {
        // Idle: the `Zug opened` toast is noise, so the count shows,
        // and the primary verb names the selected row.
        let idle = build_layout(&open_snapshot());
        assert_eq!(
            footer_texts(&idle),
            (
                "6 commands".to_owned(),
                "Search Files  Enter   Actions  Ctrl K".to_owned()
            )
        );
        let footer = idle.children.last().expect("footer");
        assert_eq!(footer.children[0].bounds.x, FOOTER_PAD_X);

        // `hdr` query: one result, Toggle HDR selected.
        let state = crate::state::LabAppState::new();
        state.open();
        let snapshot = state.type_text("hdr").expect("type hdr");
        let hdr = build_layout(&snapshot);
        assert_eq!(
            painted_rows(&hdr),
            vec![("Toggle HDR".to_owned(), None, Some("Display".to_owned()))]
        );
        assert_eq!(
            footer_texts(&hdr),
            (
                "1 result".to_owned(),
                "Toggle HDR  Enter   Actions  Ctrl K".to_owned()
            )
        );
    }

    #[test]
    fn footer_shows_humanised_toasts_and_the_panel_actions() {
        // A real toast wins over the count, humanised so the raw
        // dispatch id never reaches the footer.
        let mut snapshot = open_snapshot();
        snapshot.toasts = vec![crate::state::Toast {
            message: "Action toggle-hdr invoked".to_owned(),
        }];
        let tree = build_layout(&snapshot);
        assert_eq!(footer_texts(&tree).0, "Action complete");

        // While the panel is open, Enter belongs to it (`Run`) and Esc
        // closes it; `Actions open` is noise, so the count still shows.
        let mut snapshot = open_snapshot();
        snapshot.actions_open = true;
        snapshot.toasts = vec![crate::state::Toast {
            message: "Actions open".to_owned(),
        }];
        let tree = build_layout(&snapshot);
        assert_eq!(
            footer_texts(&tree),
            (
                "6 commands".to_owned(),
                "Run  Enter   Close  Esc".to_owned()
            )
        );
    }

    #[test]
    fn quiet_rows_keep_useful_context_and_file_paths() {
        // The ported `root.rs` predicates: a publisher subtitle and
        // an `Application` tag on a bare app title are context, kept;
        // a file path subtitle is never dropped.
        let row = |id: &str, title: &str, subtitle: &str, tag: &str| Row {
            id: id.to_owned(),
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            tag: tag.to_owned(),
            score: crate::state::ScoreBreakdown {
                total: 0.5,
                match_score: 0.5,
                frecency: 0.5,
            },
        };
        let arc = row("arc", "Arc", "The Browser Company", "Application");
        assert_eq!(visible_subtitle(&arc), Some("The Browser Company"));
        assert_eq!(visible_tag(&arc).as_deref(), Some("Application"));
        let file = row(
            "root-file:C:/temp/notes.txt",
            "notes.txt",
            "C:/temp/notes.txt",
            "File",
        );
        assert_eq!(visible_subtitle(&file), Some("C:/temp/notes.txt"));
        assert_eq!(visible_tag(&file).as_deref(), Some("File"));
        // Human labels for the lower-case kind slugs the search emits.
        assert_eq!(crate::row_text::tag_label("files"), "Files");
        assert_eq!(crate::row_text::tag_label("apps"), "Applications");
        assert_eq!(crate::row_text::tag_label("ai"), "Quick AI");
        assert_eq!(crate::row_text::tag_label("whatever"), "Whatever");
    }

    #[test]
    fn every_colored_node_keeps_a_token_source_for_both_palettes() {
        // The dump mirrors the light `[color]` hex values, but every
        // colour must carry its `token_source` so ui-lint can resolve
        // the same name through `[color_dark]` (the default theme,
        // `qa/after-dark/*.png`) as well as `[color]`.
        let state = crate::state::LabAppState::new();
        state.open();
        let trees = [
            build_layout(&open_snapshot()),
            build_layout(&state.type_text("hdr").expect("type hdr")),
        ];
        let raw = include_str!("../../../docs/spec/design-tokens.toml");
        let tokens: toml::Value = toml::from_str(raw).expect("design tokens");
        let light = tokens["color"].as_table().expect("light palette");
        let dark = tokens["color_dark"].as_table().expect("dark palette");
        // The `[color]` → `[color_dark]` renames ui-lint applies.
        fn dark_name(name: &str) -> &str {
            match name {
                "window_tint" => "bg",
                "text_primary" => "ink",
                "text_secondary" | "text_tertiary" => "muted",
                other => other,
            }
        }
        fn walk(node: &LayoutNode, sources: &mut Vec<String>) {
            if node.color.is_some() {
                sources.push(
                    node.token_source
                        .clone()
                        .unwrap_or_else(|| panic!("{} has a color but no token_source", node.role)),
                );
            }
            if node.background.is_some() {
                sources.push(node.background_token_source.clone().unwrap_or_else(|| {
                    panic!("{} has a background but no token_source", node.role)
                }));
            }
            for child in &node.children {
                walk(child, sources);
            }
        }
        let mut sources = Vec::new();
        for tree in &trees {
            walk(tree, &mut sources);
        }
        assert!(!sources.is_empty());
        for source in &sources {
            let name = source.strip_prefix("color.").expect("color token");
            assert!(light.contains_key(name), "{name} missing in [color]");
            assert!(
                dark.contains_key(dark_name(name)),
                "{name} (as {}) missing in [color_dark] ({source})",
                dark_name(name)
            );
        }
    }

    #[test]
    fn builder_colors_match_token_file() {
        // The drift guard: every color mirror above must equal the token
        // file, or `xtask ui-lint` (token rule) would fail the dump.
        // Parsed with plain string scans (no `toml` dep in `zug-lab`);
        // `xtask ui-lint` re-checks the same property with a full TOML
        // parse on every run.
        let raw = include_str!("../../../docs/spec/design-tokens.toml");
        let token_hex = |name: &str| -> String {
            let needle = name.to_owned();
            let start = raw
                .find(&needle)
                .unwrap_or_else(|| panic!("token color {name} missing from design-tokens.toml"));
            let tail = &raw[start..];
            let hash = tail.find('#').expect("token line has no color");
            let end = tail[hash..]
                .find('"')
                .map(|index| hash + index)
                .unwrap_or(tail.len());
            tail[hash..end].trim().trim_end_matches(',').to_owned()
        };
        for (mirror, name) in [
            (TOKEN_COLOR_WINDOW_TINT, "window_tint"),
            (TOKEN_COLOR_DIVIDER, "divider"),
            (TOKEN_COLOR_ACCENT, "accent"),
            (TOKEN_COLOR_ACCENT_SOFT, "accent_soft"),
            (TOKEN_COLOR_ROW_HOVER, "row_hover"),
            (TOKEN_COLOR_TEXT_PRIMARY, "text_primary"),
            (TOKEN_COLOR_TEXT_SECONDARY, "text_secondary"),
            (TOKEN_COLOR_TEXT_TERTIARY, "text_tertiary"),
            (TOKEN_COLOR_TAG_BG, "tag_bg"),
            (TOKEN_COLOR_TAG_TEXT, "tag_text"),
        ] {
            let hex = token_hex(name);
            assert_eq!(
                parse_hex(mirror),
                parse_hex(&hex),
                "builder color for {name} drifted from design-tokens.toml (mirror {mirror}, token {hex})"
            );
        }
        let token_float = |key: &str| -> f32 {
            let needle = key;
            let start = raw
                .find(needle)
                .unwrap_or_else(|| panic!("token layout {key} missing from design-tokens.toml"));
            let tail = &raw[start..];
            let eq = tail.find('=').expect("token assignment");
            let number: f32 = tail[eq + 1..]
                .trim_start()
                .split(['#', '\n'])
                .next()
                .and_then(|text| text.trim().parse().ok())
                .unwrap_or_else(|| panic!("token layout {key} is not a float"));
            number
        };
        assert_eq!(TOKEN_WINDOW_WIDTH, token_float("window_width"));
        assert_eq!(TOKEN_WINDOW_HEIGHT, token_float("window_height"));
        assert_eq!(TOKEN_SEARCH_BAR_HEIGHT, token_float("search_bar_height"));
        assert_eq!(TOKEN_ROW_HEIGHT, token_float("row_height"));
        assert_eq!(TOKEN_FOOTER_HEIGHT, token_float("footer_height"));
    }

    #[test]
    fn parses_hex_and_composites() {
        assert_eq!(parse_hex("#4C8DFF"), Some([0x4C, 0x8D, 0xFF, 0xFF]));
        assert_eq!(parse_hex("#060A16B8"), Some([0x06, 0x0A, 0x16, 0xB8]));
        assert_eq!(parse_hex("#4c8dff"), Some([0x4C, 0x8D, 0xFF, 0xFF]));
        assert_eq!(parse_hex("4C8DFF"), None);
        assert_eq!(parse_hex("#4C8DF"), None);
        assert_eq!(parse_hex("#GGGGGG"), None);

        // Opaque over anything is itself; a translucent accent tint over the
        // light canvas darkens it (Birch Paper has no light-on-dark sheen).
        assert_eq!(
            composite_over([0xFF, 0x00, 0x00, 0xFF], [0x06, 0x0A, 0x16]),
            [0xFF, 0x00, 0x00]
        );
        let tint = composite_over(parse_hex(TOKEN_COLOR_ACCENT_SOFT).expect("hex"), WINDOW_RGB);
        assert!(tint[0] < WINDOW_RGB[0] && tint[1] < WINDOW_RGB[1] && tint[2] < WINDOW_RGB[2]);
    }

    #[test]
    fn contrast_matches_expected_palette_ratios() {
        let window = WINDOW_RGB;
        let primary = parse_hex(TOKEN_COLOR_TEXT_PRIMARY).expect("hex");
        let secondary = parse_hex(TOKEN_COLOR_TEXT_SECONDARY).expect("hex");
        let tertiary = parse_hex(TOKEN_COLOR_TEXT_TERTIARY).expect("hex");
        let accent = parse_hex(TOKEN_COLOR_ACCENT).expect("hex");

        // Body text passes WCAG 4.5 against the window; icons pass 3.0.
        let primary_ratio = contrast_ratio(primary, window);
        let secondary_ratio = contrast_ratio(secondary, window);
        let accent_ratio = contrast_ratio(accent, window);
        assert!(primary_ratio > 12.0, "primary {primary_ratio}");
        assert!(secondary_ratio > 4.5, "secondary {secondary_ratio}");
        assert!(accent_ratio > 3.0, "accent {accent_ratio}");

        // `text_tertiary` was lightened for Raycast-grade readability and now
        // clears the full 4.5:1 WCAG AA body-text threshold against the window.
        let tertiary_ratio = contrast_ratio(tertiary, window);
        assert!(
            tertiary_ratio >= 4.5,
            "tertiary {tertiary_ratio} should meet WCAG AA 4.5:1"
        );
    }

    #[test]
    fn geometry_helpers() {
        assert!(intersects(
            Bounds::new(0.0, 0.0, 20.0, 20.0),
            Bounds::new(10.0, 10.0, 20.0, 20.0)
        ));
        assert!(!intersects(
            Bounds::new(0.0, 0.0, 20.0, 20.0),
            Bounds::new(20.0, 0.0, 20.0, 20.0)
        ));
        assert!(on_grid(12.0, 4.0));
        assert!(on_grid(8.0, 4.0));
        assert!(!on_grid(5.0, 4.0));
        assert!(!on_grid(6.0, 4.0));
        assert_eq!(Bounds::new(10.0, 10.0, 20.0, 10.0).right(), 30.0);
        assert_eq!(Bounds::new(10.0, 10.0, 20.0, 10.0).bottom(), 20.0);
    }
}
