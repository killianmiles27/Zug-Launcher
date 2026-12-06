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
//! All colors, sizes and geometry below mirror
//! `docs/spec/design-tokens.toml` verbatim. Each colored node carries a
//! `token_source` (`"color.text_primary"`, …) naming the token it came
//! from, and the unit test `builder_colors_match_token_file` embeds that
//! file and fails when a mirror drifts. `xtask ui-lint` enforces the same
//! property on every dump, so a stale mirror can never land silently.

use serde::{Deserialize, Serialize};

use crate::state::StateSnapshot;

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
// Mirrors `[color]` in `docs/spec/design-tokens.toml` (Zug Crisp Ice / Midnight Blue tokens).
pub const TOKEN_COLOR_WINDOW_TINT: &str = "#F4F7FCFF";
pub const TOKEN_COLOR_ACCENT: &str = "#1D4ED8FF";
pub const TOKEN_COLOR_ACCENT_SOFT: &str = "#2563EB18";
pub const TOKEN_COLOR_ROW_HOVER: &str = "#E6EDF7FF";
pub const TOKEN_COLOR_TEXT_PRIMARY: &str = "#0F172AFF";
pub const TOKEN_COLOR_TEXT_SECONDARY: &str = "#475569FF";
pub const TOKEN_COLOR_TEXT_TERTIARY: &str = "#475569FF";
pub const TOKEN_COLOR_TAG_BG: &str = "#E4ECF7FF";
pub const TOKEN_COLOR_TAG_TEXT: &str = "#1D4ED8FF";

// Geometry inside the window (logical px). Window padding and every gap
// take `layout.spacing` values (4/8/12/16/24), so the dump stays on the
// lint grid by construction.
const WINDOW_PAD: f32 = 12.0;
const LIST_TOP_GAP: f32 = 12.0;
const ROW_GAP: f32 = 4.0;
const HEADER_HEIGHT: f32 = 20.0;

/// Projects `snapshot` onto the token window tree. A closed launcher
/// (`visible == false`) dumps as the bare window: none of its children
/// exist on screen, so only the root is returned.
pub fn build_layout(snapshot: &StateSnapshot) -> LayoutNode {
    let window = LayoutNode::leaf(
        "window",
        Bounds::new(0.0, 0.0, TOKEN_WINDOW_WIDTH, TOKEN_WINDOW_HEIGHT),
    );
    let window = LayoutNode {
        background: Some(TOKEN_COLOR_WINDOW_TINT.to_owned()),
        background_token_source: Some("color.window_tint".to_owned()),
        padding: Some([WINDOW_PAD, WINDOW_PAD, WINDOW_PAD, WINDOW_PAD]),
        children: Vec::new(),
        ..window
    };
    if !snapshot.visible {
        return window;
    }

    let inner_w = TOKEN_WINDOW_WIDTH - WINDOW_PAD * 2.0;
    let search = build_search(snapshot, inner_w);
    let list = build_list(snapshot, inner_w);
    let footer = build_footer(snapshot, inner_w);

    LayoutNode {
        children: vec![search, list, footer],
        ..window
    }
}

fn build_search(snapshot: &StateSnapshot, inner_w: f32) -> LayoutNode {
    let x = WINDOW_PAD;
    let y = WINDOW_PAD;
    let bounds = Bounds::new(x, y, inner_w, TOKEN_SEARCH_BAR_HEIGHT);
    let input_text = if snapshot.query.is_empty() {
        TOKEN_PLACEHOLDER.to_owned()
    } else {
        snapshot.query.clone()
    };
    // Sibling geometry (search-icon 24..44, input 56..556, hint 600..720)
    // keeps every sibling disjoint, so the overlap rule stays quiet.
    let icon_bounds = Bounds::new(x + 12.0, y + 18.0, TOKEN_ROW_ICON, TOKEN_ROW_ICON);
    let icon = LayoutNode {
        role: "search-icon".to_owned(),
        bounds: icon_bounds,
        icon: Some("logo".to_owned()),
        color: Some(TOKEN_COLOR_ACCENT.to_owned()),
        token_source: Some("color.accent".to_owned()),
        ..LayoutNode::leaf("search-icon", icon_bounds)
    };
    let input_bounds = Bounds::new(x + 44.0, y + 16.0, 500.0, 24.0);
    let input = LayoutNode {
        role: "search-input".to_owned(),
        bounds: input_bounds,
        text: Some(input_text),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 17.0, 500)),
        color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
        token_source: Some("color.text_primary".to_owned()),
        baseline_y: Some(y + 34.0),
        ..LayoutNode::leaf("search-input", input_bounds)
    };
    let hint_bounds = Bounds::new(x + inner_w - 132.0, y + 18.0, 120.0, 20.0);
    let hint = LayoutNode {
        role: "quick-ai-hint".to_owned(),
        bounds: hint_bounds,
        text: Some("Quick AI  Tab".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.0, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        ..LayoutNode::leaf("quick-ai-hint", hint_bounds)
    };
    LayoutNode {
        role: "search-bar".to_owned(),
        bounds,
        hit_target: true,
        padding: Some([8.0, 8.0, 8.0, 8.0]),
        background: Some(TOKEN_COLOR_ROW_HOVER.to_owned()),
        background_token_source: Some("color.row_hover".to_owned()),
        children: vec![icon, input, hint],
        ..LayoutNode::leaf("search-bar", bounds)
    }
}

fn build_list(snapshot: &StateSnapshot, inner_w: f32) -> LayoutNode {
    let x = WINDOW_PAD;
    let y = WINDOW_PAD + TOKEN_SEARCH_BAR_HEIGHT + LIST_TOP_GAP;
    let footer_y = TOKEN_WINDOW_HEIGHT - WINDOW_PAD - TOKEN_FOOTER_HEIGHT;
    let height = (footer_y - WINDOW_PAD - y).max(HEADER_HEIGHT);
    let bounds = Bounds::new(x, y, inner_w, height);

    let mut children = Vec::new();
    let header_bounds = Bounds::new(x + 4.0, y + 4.0, inner_w - 8.0, HEADER_HEIGHT);
    let section_title = snapshot
        .sections
        .first()
        .map(|section| section.title.clone())
        .unwrap_or_else(|| "Commands".to_owned());
    children.push(LayoutNode {
        role: "section-header".to_owned(),
        bounds: header_bounds,
        text: Some(section_title),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 11.5, 600)),
        color: Some(TOKEN_COLOR_TEXT_TERTIARY.to_owned()),
        token_source: Some("color.text_tertiary".to_owned()),
        baseline_y: Some(header_bounds.y + 14.0),
        ..LayoutNode::leaf("section-header", header_bounds)
    });

    let first_row_y = y + 4.0 + HEADER_HEIGHT + ROW_GAP;
    for (index, row) in snapshot.rows.iter().enumerate() {
        let row_y = first_row_y + index as f32 * (TOKEN_ROW_HEIGHT + ROW_GAP);
        let row_bounds = Bounds::new(x, row_y, inner_w, TOKEN_ROW_HEIGHT);
        let selected = index == snapshot.selection;
        let background = selected.then(|| TOKEN_COLOR_ACCENT_SOFT.to_owned());
        let background_token_source = selected.then(|| "color.accent_soft".to_owned());

        let icon_bounds = Bounds::new(x + 8.0, row_y + 10.0, TOKEN_ROW_ICON, TOKEN_ROW_ICON);
        let icon_node = LayoutNode {
            role: "row-icon".to_owned(),
            bounds: icon_bounds,
            icon_slot: true,
            icon: Some(format!("app:{}", row.id)),
            color: Some(TOKEN_COLOR_ACCENT.to_owned()),
            token_source: Some("color.accent".to_owned()),
            ..LayoutNode::leaf("row-icon", icon_bounds)
        };
        let title_bounds = Bounds::new(x + 36.0, row_y + 2.0, 400.0, 18.0);
        let title_node = LayoutNode {
            role: "row-title".to_owned(),
            bounds: title_bounds,
            text: Some(row.title.clone()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 14.0, 600)),
            color: Some(TOKEN_COLOR_TEXT_PRIMARY.to_owned()),
            token_source: Some("color.text_primary".to_owned()),
            truncatable: true,
            baseline_y: Some(title_bounds.y + 15.0),
            ..LayoutNode::leaf("row-title", title_bounds)
        };
        let subtitle_bounds = Bounds::new(x + 36.0, row_y + 22.0, 400.0, 14.0);
        // A selected row sits on `accent_soft`; `text_secondary` measures
        // 4.19:1 over that tint in Birch Paper, so the highlighted row promotes
        // its subtitle to `text_primary` (13.4:1) to keep WCAG AA. Unselected
        // rows keep the muted subtitle.
        let (subtitle_color, subtitle_source) = if selected {
            (TOKEN_COLOR_TEXT_PRIMARY, "color.text_primary")
        } else {
            (TOKEN_COLOR_TEXT_SECONDARY, "color.text_secondary")
        };
        let subtitle_node = LayoutNode {
            role: "row-subtitle".to_owned(),
            bounds: subtitle_bounds,
            text: Some(row.subtitle.clone()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
            color: Some(subtitle_color.to_owned()),
            token_source: Some(subtitle_source.to_owned()),
            truncatable: true,
            baseline_y: Some(subtitle_bounds.y + 12.0),
            ..LayoutNode::leaf("row-subtitle", subtitle_bounds)
        };
        let tag_bounds = Bounds::new(x + inner_w - 72.0, row_y + 10.0, 60.0, 20.0);
        let tag_node = LayoutNode {
            role: "row-tag".to_owned(),
            bounds: tag_bounds,
            text: Some(row.tag.clone()),
            font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
            color: Some(TOKEN_COLOR_TAG_TEXT.to_owned()),
            background: Some(TOKEN_COLOR_TAG_BG.to_owned()),
            token_source: Some("color.tag_text".to_owned()),
            background_token_source: Some("color.tag_bg".to_owned()),
            baseline_y: Some(tag_bounds.y + 14.0),
            ..LayoutNode::leaf("row-tag", tag_bounds)
        };

        children.push(LayoutNode {
            role: "row".to_owned(),
            bounds: row_bounds,
            hit_target: true,
            padding: Some([4.0, 8.0, 4.0, 8.0]),
            background,
            background_token_source,
            children: vec![icon_node, title_node, subtitle_node, tag_node],
            ..LayoutNode::leaf("row", row_bounds)
        });
    }

    LayoutNode {
        role: "list".to_owned(),
        bounds,
        padding: Some([4.0, 4.0, 4.0, 4.0]),
        children,
        ..LayoutNode::leaf("list", bounds)
    }
}

fn build_footer(snapshot: &StateSnapshot, inner_w: f32) -> LayoutNode {
    let x = WINDOW_PAD;
    let y = TOKEN_WINDOW_HEIGHT - WINDOW_PAD - TOKEN_FOOTER_HEIGHT;
    let bounds = Bounds::new(x, y, inner_w, TOKEN_FOOTER_HEIGHT);
    let context = snapshot
        .toasts
        .last()
        .map(|toast| toast.message.clone())
        .unwrap_or_else(|| "Ready".to_owned());
    let left_bounds = Bounds::new(x + 4.0, y + 10.0, 300.0, 20.0);
    let right_bounds = Bounds::new(x + inner_w - 274.0, y + 10.0, 270.0, 20.0);
    let left = LayoutNode {
        role: "footer-context".to_owned(),
        bounds: left_bounds,
        text: Some(context),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        truncatable: true,
        ..LayoutNode::leaf("footer-context", left_bounds)
    };
    let right = LayoutNode {
        role: "footer-actions".to_owned(),
        bounds: right_bounds,
        text: Some("↵ | Actions Ctrl K".to_owned()),
        font: Some(Font::new(TOKEN_FONT_FAMILY, 12.5, 400)),
        color: Some(TOKEN_COLOR_TEXT_SECONDARY.to_owned()),
        token_source: Some("color.text_secondary".to_owned()),
        ..LayoutNode::leaf("footer-actions", right_bounds)
    };
    LayoutNode {
        role: "footer".to_owned(),
        bounds,
        hit_target: true,
        children: vec![left, right],
        ..LayoutNode::leaf("footer", bounds)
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

/// Opaque window RGB the lint composites translucent surfaces over
/// (`color.window_tint`, Birch Paper light). Kept next to the builder so
/// xtask and the unit tests share one effective-background model.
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
        assert_eq!(tree.children.len(), 3, "{tree:?}");
        assert_eq!(tree.children[0].role, "search-bar");
        assert_eq!(tree.children[1].role, "list");
        assert_eq!(tree.children[2].role, "footer");
        assert_eq!(
            tree.children[0].bounds,
            Bounds::new(12.0, 12.0, 726.0, 56.0)
        );

        // Search input shows the placeholder while the query is empty.
        let input = &tree.children[0].children[1];
        assert_eq!(input.role, "search-input");
        assert_eq!(input.text.as_deref(), Some(TOKEN_PLACEHOLDER));
        assert_eq!(input.font.as_ref().map(|font| font.size), Some(17.0));

        // List carries the section header plus one row per ranked fixture.
        let list = &tree.children[1];
        assert_eq!(list.children[0].role, "section-header");
        assert_eq!(list.children[0].text.as_deref(), Some("Commands"));
        assert_eq!(list.children.len(), 1 + snapshot.rows.len());
        let first_row = &list.children[1];
        assert_eq!(first_row.role, "row");
        assert_eq!(first_row.bounds.height, TOKEN_ROW_HEIGHT);
        assert!(first_row.hit_target);
        assert_eq!(first_row.children.len(), 4);
        assert_eq!(first_row.children[1].role, "row-title");
        assert!(first_row.children[1].text.is_some());
    }

    #[test]
    fn selected_row_carries_the_accent_surface() {
        let mut snapshot = open_snapshot();
        snapshot.selection = 1;
        let tree = build_layout(&snapshot);
        let list = &tree.children[1];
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
        let rows: Vec<_> = tree.children[1]
            .children
            .iter()
            .filter(|node| node.role == "row")
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].children[1].text.as_deref(), Some("Toggle HDR"));
        assert_eq!(rows[0].children[3].text.as_deref(), Some("display"));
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
        let list = &tree.children[1];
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
