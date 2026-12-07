//! `cargo xtask ui-lint` — the 9-rule UI lint over a layout dump (LAB-04).
//!
//! What it checks (see `docs/spec/test-harness.md`, against the dump from
//! `zugctl layout --json` plus `docs/spec/design-tokens.toml`):
//!
//! | # | Rule | Fails when |
//! |---|---|---|
//! | 1 | `text-truncated` | visible text cut where the node is not `truncatable` |
//! | 2 | `overlap` | two *in-flow* sibling bounds intersect (an `overlay` node may cover them) |
//! | 3 | `grid` | a `padding` component is off the 4 px grid |
//! | 4 | `contrast` | text below 4.5:1, icons below 3:1 against the effective background |
//! | 5 | `baseline` | `row-title`/`row-subtitle` baseline offsets differ across rows |
//! | 6 | `icon-missing` | an `icon_slot` is empty/`fallback`, or a row has no icon child |
//! | 7 | `hit-target` | a `hit_target` node is smaller than 24×24 px |
//! | 8 | `overflow` | a node leaves the window (root) bounds |
//! | 9 | `token` | a color/size/font/window size is not from the design tokens |
//!
//! Contrast uses the WCAG ratio with the translucent surfaces composited
//! over the theme's opaque canvas. **Both token palettes are linted**: the
//! dump is checked once against `[color]` (Zug Crisp Ice light) and once
//! against `[color_dark]` (Zug Midnight Blue, the default theme), with every
//! `token_source` resolved through that theme's table (`window_tint` → `bg`,
//! `text_primary` → `ink`, `text_secondary`/`text_tertiary` → `muted`).
//! A color that only exists in the dark table therefore still gets a real
//! contrast verdict instead of silently skipping the default theme.
//!
//! Small *tertiary chrome* (`section-header`, `type-tag`) is linted at the
//! 3.0:1 icon threshold rather than 4.5:1, because an 11.5 px label reads as
//! chrome. Both palettes clear 4.5:1 there (`text_tertiary` 7.06:1 on the
//! Crisp Ice canvas, `muted` 7.30:1 on Midnight Blue), so the exemption
//! guards future chrome tokens rather than excusing today's. Body text
//! (`row-title`, `row-subtitle`, `search-input`, …) always stays at 4.5:1.
//!
//! CLI:
//!
//! ```powershell
//! cargo xtask ui-lint                 # lint the synthetic healthy dump
//! cargo xtask ui-lint path/to/layout.json
//! cargo xtask ui-lint --lab srch-02  # lint a running lab window
//! ```
//!
//! Exit 0 is clean, 1 is violations, 2 is usage/IO.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use zug_lab::layout::{composite_over, contrast_ratio, intersects, on_grid, parse_hex, LayoutNode};

/// One colour palette the lint resolves token names through.
///
/// `[color]` (light) and `[color_dark]` (dark, the default theme) name their
/// roles differently; `theme_key` bridges the two vocabularies so a dump
/// that says `color.text_primary` gets a real value in either theme.
#[derive(Clone, Debug)]
pub struct Theme {
    /// Human name used in violation messages (`"[color] light"`).
    pub name: String,
    /// The theme's `color.<name>` table, parsed as RGBA.
    pub palette: HashMap<String, [u8; 4]>,
    /// Opaque canvas every translucent surface composites over.
    pub window: [u8; 3],
}

/// Maps a canonical (light) token name onto a theme's own role name.
///
/// `[color_dark]` calls the canvas `bg`, the ink `ink`, and the muted ink
/// `muted`; the light table calls them `window_tint`, `text_primary` and
/// `text_secondary`/`text_tertiary`.
fn theme_key(name: &str) -> &str {
    match name {
        "window_tint" | "window_tint_compact" => "bg",
        "text_primary" => "ink",
        "text_secondary" | "text_tertiary" => "muted",
        "glass_border" | "kbd_border" => "border",
        other => other,
    }
}

/// `theme`'s value for canonical token `name`, if the theme defines it.
fn theme_color(theme: &Theme, name: &str) -> Option<[u8; 4]> {
    theme
        .palette
        .get(name)
        .or_else(|| theme.palette.get(theme_key(name)))
        .copied()
}

/// Opaque RGB of an RGBA colour (alpha composited onto black).
fn opaque(rgba: [u8; 4]) -> [u8; 3] {
    composite_over(rgba, [0, 0, 0])
}

/// Lint thresholds and token tables loaded from `design-tokens.toml`.
#[derive(Clone, Debug)]
pub struct TokenPolicy {
    /// `color` table by bare name (`"text_primary"`), parsed as RGBA.
    #[allow(dead_code)] // retained for unit-test policy assertions alongside `themes`
    pub palette: HashMap<String, [u8; 4]>,
    /// Every palette the contrast/token rules resolve through, light first.
    pub themes: Vec<Theme>,
    /// Every numeric size a `font.size` may take (type + layout sizes).
    pub allowed_sizes: Vec<f32>,
    /// `type.family` values a node font may use.
    pub families: Vec<String>,
    pub window_width: f32,
    pub window_height: f32,
    pub min_contrast_text: f32,
    pub min_contrast_icon: f32,
    pub grid: f32,
}

impl TokenPolicy {
    /// Small policy for unit tests: mirrors the real tokens (Birch Paper,
    /// the default light theme) without reading the file.
    #[cfg(test)]
    pub fn test_policy() -> Self {
        let mut palette = HashMap::new();
        for (name, hex) in [
            ("window_tint", "#F5F7F3FF"),
            ("accent", "#236F58FF"),
            ("accent_soft", "#236F581A"),
            ("row_hover", "#EDF2ECFF"),
            ("text_primary", "#18211EFF"),
            ("text_secondary", "#5E7169FF"),
            ("text_tertiary", "#5E7169FF"),
            ("kbd_border", "#C9D6C9FF"),
            ("tag_bg", "#E9EFE9FF"),
            ("tag_text", "#236F58FF"),
        ] {
            palette.insert(name.to_owned(), parse_hex(hex).expect("test hex"));
        }
        Self {
            palette: palette.clone(),
            // One theme only: the unit tests pin the light palette, and the
            // two-palette path has its own `test_policy_themed` below.
            themes: vec![Theme {
                name: "[color] light".to_owned(),
                palette,
                window: [0xF5, 0xF7, 0xF3],
            }],
            allowed_sizes: vec![
                17.0, 14.0, 12.5, 11.5, 12.0, 10.0, 8.0, 40.0, 56.0, 20.0, 24.0,
            ],
            families: vec!["Archivo".to_owned()],
            window_width: 750.0,
            window_height: 474.0,
            min_contrast_text: 4.5,
            min_contrast_icon: 3.0,
            grid: 4.0,
        }
    }

    /// Light + dark policy for the two-palette tests: the dark theme reuses
    /// the real `[color_dark]` role names so `theme_key` is exercised.
    #[cfg(test)]
    pub fn test_policy_themed() -> Self {
        let mut light = Self::test_policy();
        let mut dark = HashMap::new();
        for (name, hex) in [
            ("bg", "#0B1220FF"),
            ("ink", "#F1F5F9FF"),
            ("muted", "#94A3B8FF"),
            ("accent", "#60A5FAFF"),
            ("accent_soft", "#60A5FA24"),
            ("row_hover", "#18253DFF"),
            ("tag_bg", "#60A5FA1F"),
            ("tag_text", "#60A5FAFF"),
            ("divider", "#1E2E4AFF"),
            ("border", "#223352FF"),
        ] {
            dark.insert(name.to_owned(), parse_hex(hex).expect("test hex"));
        }
        light.themes.push(Theme {
            name: "[color_dark] dark".to_owned(),
            palette: dark,
            window: [0x0B, 0x12, 0x20],
        });
        light
    }
}

/// One lint failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    pub rule: String,
    pub path: String,
    pub message: String,
}

impl Violation {
    fn new(rule: &str, path: &str, message: impl Into<String>) -> Self {
        Self {
            rule: rule.to_owned(),
            path: path.to_owned(),
            message: message.into(),
        }
    }
}

const RULES: [&str; 9] = [
    "text-truncated",
    "overlap",
    "grid",
    "contrast",
    "baseline",
    "icon-missing",
    "hit-target",
    "overflow",
    "token",
];

fn rule_order(rule: &str) -> usize {
    RULES
        .iter()
        .position(|name| *name == rule)
        .unwrap_or(RULES.len())
}

/// Roles whose small tertiary labels use the icon (3.0:1) threshold.
fn is_chrome(role: &str) -> bool {
    matches!(role, "section-header" | "type-tag")
}

fn is_icon(node: &LayoutNode) -> bool {
    node.icon_slot || node.role.contains("icon")
}

/// Loads the lint policy from a design-tokens file.
pub fn load_policy(path: &Path) -> Result<TokenPolicy, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    parse_policy(&raw, path)
}

fn parse_policy(raw: &str, path: &Path) -> Result<TokenPolicy, String> {
    let table: toml::Table = raw
        .parse()
        .map_err(|err| format!("{}: invalid TOML: {err}", path.display()))?;
    let where_is = |section: &str| -> Result<&toml::Table, String> {
        table
            .get(section)
            .and_then(|value| value.as_table())
            .ok_or_else(|| format!("{}: missing [{section}] table", path.display()))
    };

    let color_table = where_is("color")?;
    let mut palette = HashMap::new();
    for (name, value) in color_table {
        let hex = value
            .as_str()
            .ok_or_else(|| format!("{}: color.{name} is not a string", path.display()))?;
        let rgba = parse_hex(hex).ok_or_else(|| {
            format!(
                "{}: color.{name} {hex:?} is not a hex color",
                path.display()
            )
        })?;
        palette.insert(name.clone(), rgba);
    }
    if palette.is_empty() {
        return Err(format!("{}: [color] table is empty", path.display()));
    }

    let type_table = where_is("type")?;
    let mut allowed_sizes: Vec<f32> = Vec::new();
    for style in [
        "search_input",
        "row_title",
        "row_subtitle",
        "section_header",
        "type_tag",
    ] {
        if let Some(size) = type_table
            .get(style)
            .and_then(|value| value.as_table())
            .and_then(|style| style.get("size"))
            .and_then(number_to_f32)
        {
            allowed_sizes.push(size);
        }
    }
    let layout_table = where_is("layout")?;
    for key in [
        "compact_height",
        "favorites_strip",
        "window_radius",
        "search_bar_height",
        "logo_size",
        "row_height",
        "row_icon",
        "row_radius",
        "footer_height",
        "window_width",
        "window_height",
        "min_hit_target",
    ] {
        if let Some(number) = layout_table.get(key).and_then(number_to_f32) {
            allowed_sizes.push(number);
        }
    }
    if let Some(spacing) = layout_table
        .get("spacing")
        .and_then(|value| value.as_array())
    {
        for value in spacing {
            if let Some(number) = number_to_f32(value) {
                allowed_sizes.push(number);
            }
        }
    }

    let number = |table: &toml::Table, key: &str, section: &str| -> Result<f32, String> {
        table
            .get(key)
            .and_then(number_to_f32)
            .ok_or_else(|| format!("{}: [{section}] {key} is missing", path.display()))
    };

    let mut families = Vec::new();
    for key in ["family", "family_fallback", "family_mono"] {
        if let Some(family) = type_table.get(key).and_then(|value| value.as_str()) {
            families.push(family.to_owned());
        }
    }

    let lint_table = where_is("lint")?;
    let mut themes = vec![Theme {
        name: "[color] light".to_owned(),
        palette: palette.clone(),
        window: palette
            .get("window_tint")
            .or_else(|| palette.get("bg"))
            .map(|rgba| opaque(*rgba))
            .ok_or_else(|| {
                format!(
                    "{}: [color] defines neither window_tint nor bg",
                    path.display()
                )
            })?,
    }];
    // `[color_dark]` is the default theme (Zug Midnight Blue). Linting a
    // single palette let dark-theme contrast regressions merge green.
    if let Some(dark_table) = table.get("color_dark").and_then(|value| value.as_table()) {
        let mut dark = HashMap::new();
        for (name, value) in dark_table {
            let Some(hex) = value.as_str() else {
                continue;
            };
            let Some(rgba) = parse_hex(hex) else {
                return Err(format!(
                    "{}: color_dark.{name} {hex:?} is not a hex color",
                    path.display()
                ));
            };
            dark.insert(name.clone(), rgba);
        }
        let window = dark
            .get("bg")
            .or_else(|| dark.get("compact_bg"))
            .or_else(|| dark.get("card"))
            .map(|rgba| opaque(*rgba))
            .ok_or_else(|| {
                format!(
                    "{}: [color_dark] defines none of bg/compact_bg/card",
                    path.display()
                )
            })?;
        themes.push(Theme {
            name: "[color_dark] dark".to_owned(),
            palette: dark,
            window,
        });
    }
    Ok(TokenPolicy {
        palette,
        themes,
        allowed_sizes,
        families,
        window_width: number(layout_table, "window_width", "layout")?,
        window_height: number(layout_table, "window_height", "layout")?,
        min_contrast_text: number(lint_table, "min_contrast_text", "lint")?,
        min_contrast_icon: number(lint_table, "min_contrast_icon", "lint")?,
        grid: number(lint_table, "grid", "lint")?,
    })
}

fn number_to_f32(value: &toml::Value) -> Option<f32> {
    if let Some(float) = value.as_float() {
        Some(float as f32)
    } else {
        value.as_integer().map(|integer| integer as f32)
    }
}

/// Lints `root` against `policy`, returning one violation per failure
/// ordered by rule and path so output is stable.
pub fn lint_tree(root: &LayoutNode, policy: &TokenPolicy) -> Vec<Violation> {
    let mut violations: Vec<Violation> = Vec::new();
    let flat = collect(root, policy);
    lint_truncated(&flat, &mut violations);
    lint_overlap(root, &mut violations);
    lint_grid(&flat, policy, &mut violations);
    lint_contrast(&flat, policy, &mut violations);
    lint_baseline(&flat, &mut violations);
    lint_icons(root, &flat, &mut violations);
    lint_hit_targets(&flat, &mut violations);
    lint_overflow(root, &flat, &mut violations);
    lint_tokens(root, &flat, policy, &mut violations);
    violations.sort_by(|left, right| {
        rule_order(&left.rule)
            .cmp(&rule_order(&right.rule))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.message.cmp(&right.message))
    });
    violations.dedup();
    violations
}

struct Flat<'a> {
    node: LayoutNodeView<'a>,
    path: String,
    /// Effective background per `policy.themes` entry (same order).
    effective_bg: Vec<[u8; 3]>,
}

/// Borrowed view of one node (avoid cloning the tree for linting).
#[derive(Clone, Copy)]
struct LayoutNodeView<'a> {
    node: &'a LayoutNode,
}

impl<'a> std::ops::Deref for LayoutNodeView<'a> {
    type Target = LayoutNode;

    fn deref(&self) -> &LayoutNode {
        self.node
    }
}

fn collect<'a>(root: &'a LayoutNode, policy: &TokenPolicy) -> Vec<Flat<'a>> {
    let mut out = Vec::new();
    let mut chain: Vec<(Option<String>, String)> = Vec::new();
    collect_node(root, &root.role, &mut chain, &mut out, policy);
    out
}

fn collect_node<'a>(
    node: &'a LayoutNode,
    path: &str,
    chain: &mut Vec<(Option<String>, String)>,
    out: &mut Vec<Flat<'a>>,
    policy: &TokenPolicy,
) {
    // Ancestor backgrounds + this node's own surface, re-resolved through
    // every theme and composited outermost first onto that theme's canvas.
    let mut surfaces = chain.clone();
    if let Some(background) = node.background.clone() {
        surfaces.push((node.background_token_source.clone(), background));
    }
    let effective_bg = policy
        .themes
        .iter()
        .map(|theme| {
            let mut effective = theme.window;
            for (source, hex) in &surfaces {
                effective =
                    composite_over(resolve_surface(theme, source.as_deref(), hex), effective);
            }
            effective
        })
        .collect();
    out.push(Flat {
        node: LayoutNodeView { node },
        path: path.to_owned(),
        effective_bg,
    });

    let pushed = node
        .background
        .clone()
        .map(|hex| (node.background_token_source.clone(), hex));
    if let Some(entry) = pushed {
        chain.push(entry);
    }
    for (index, child) in node.children.iter().enumerate() {
        let child_path = format!("{path}/{}[{index}]", child.role);
        collect_node(child, &child_path, chain, out, policy);
    }
    if node.background.is_some() {
        chain.pop();
    }
}

/// Canonical token name of a `token_source` (`"color.text_primary"` →
/// `"text_primary"`).
fn canonical_name(source: &str) -> &str {
    source.strip_prefix("color.").unwrap_or(source)
}

/// The RGBA a surface paints in `theme`: the theme's value for its token
/// source, else the dump's literal hex (a hard-coded colour — the `token`
/// rule reports it).
fn resolve_surface(theme: &Theme, source: Option<&str>, hex: &str) -> [u8; 4] {
    source
        .and_then(|source| theme_color(theme, canonical_name(source)))
        .or_else(|| parse_hex(hex))
        .unwrap_or([0, 0, 0, 0])
}

fn lint_truncated(flat: &[Flat<'_>], out: &mut Vec<Violation>) {
    for entry in flat {
        if entry.node.truncated && !entry.node.truncatable {
            out.push(Violation::new(
                "text-truncated",
                &entry.path,
                "text is truncated but the node is not marked truncatable",
            ));
        }
    }
}

fn lint_overlap(node: &LayoutNode, out: &mut Vec<Violation>) {
    fn visit(node: &LayoutNode, path: &str, out: &mut Vec<Violation>) {
        for (first_index, first) in node.children.iter().enumerate() {
            for second in &node.children[first_index + 1..] {
                // An overlay (the Ctrl+K action panel) is painted out of
                // flow on top of the list; covering a sibling is its job.
                if first.overlay || second.overlay {
                    continue;
                }
                if intersects(first.bounds, second.bounds) {
                    out.push(Violation::new(
                        "overlap",
                        &format!("{path}/{0}[{first_index}]+{1}", first.role, second.role),
                        format!(
                            "siblings {} and {} intersect ({:?} vs {:?})",
                            first.role, second.role, first.bounds, second.bounds
                        ),
                    ));
                }
            }
        }
        for (index, child) in node.children.iter().enumerate() {
            visit(child, &format!("{path}/{0}[{index}]", child.role), out);
        }
    }
    visit(node, &node.role, out);
}

fn lint_grid(flat: &[Flat<'_>], policy: &TokenPolicy, out: &mut Vec<Violation>) {
    for entry in flat {
        if let Some(padding) = entry.node.padding {
            for component in padding {
                if !on_grid(component, policy.grid) {
                    out.push(Violation::new(
                        "grid",
                        &entry.path,
                        format!("padding {component} is off the {}px grid", policy.grid),
                    ));
                }
            }
        }
    }
}

fn lint_contrast(flat: &[Flat<'_>], policy: &TokenPolicy, out: &mut Vec<Violation>) {
    for entry in flat {
        let node = &*entry.node;
        let Some(color) = node.color.as_deref() else {
            continue;
        };
        let icon = is_icon(node);
        if node.text.is_none() && !icon {
            continue;
        }
        let Some(rgba) = parse_hex(color) else {
            // Malformed hex is the `token` rule's job; contrast cannot
            // measure it.
            continue;
        };
        let threshold = if icon || is_chrome(&node.role) {
            f64::from(policy.min_contrast_icon)
        } else {
            f64::from(policy.min_contrast_text)
        };
        for (index, theme) in policy.themes.iter().enumerate() {
            // Resolve the ink through this theme's table: `color.text_primary`
            // is `ink` in Midnight Blue. A hard-coded colour (no source, or a
            // source the theme does not define) is measured literally, so an
            // untokenised shade cannot hide behind the default theme.
            let ink = node
                .token_source
                .as_deref()
                .and_then(|source| theme_color(theme, canonical_name(source)))
                .unwrap_or(rgba);
            let Some(bg) = entry.effective_bg.get(index).copied() else {
                continue;
            };
            let ratio = contrast_ratio(ink, bg);
            if ratio + 1e-9 < threshold {
                out.push(Violation::new(
                    "contrast",
                    &entry.path,
                    format!(
                        "{}: contrast {ratio:.2}:1 is below {threshold:.1}:1 for {}",
                        theme.name,
                        if icon || is_chrome(&node.role) {
                            "icon/chrome"
                        } else {
                            "text"
                        }
                    ),
                ));
            }
        }
    }
}

fn lint_baseline(flat: &[Flat<'_>], out: &mut Vec<Violation>) {
    for role in ["row-title", "row-subtitle"] {
        let mut offsets: Vec<(String, f32)> = flat
            .iter()
            .filter(|entry| entry.node.role == role)
            .filter_map(|entry| {
                entry
                    .node
                    .baseline_y
                    .map(|baseline| (entry.path.clone(), baseline - entry.node.bounds.y))
            })
            .collect();
        if offsets.len() < 2 {
            continue;
        }
        let first = offsets[0].1;
        for (path, offset) in offsets.drain(1..) {
            if (offset - first).abs() > 0.5 {
                out.push(Violation::new(
                    "baseline",
                    &path,
                    format!(
                        "{role} baseline offset {offset:.1} differs from {first:.1} across rows"
                    ),
                ));
            }
        }
    }
}

fn lint_icons(_root: &LayoutNode, flat: &[Flat<'_>], out: &mut Vec<Violation>) {
    for entry in flat {
        if !entry.node.icon_slot {
            continue;
        }
        match entry.node.icon.as_deref() {
            None => out.push(Violation::new(
                "icon-missing",
                &entry.path,
                "icon slot has no icon",
            )),
            Some(icon) if icon.is_empty() || icon == "fallback" => {
                out.push(Violation::new(
                    "icon-missing",
                    &entry.path,
                    format!("icon slot uses {icon:?}"),
                ));
            }
            Some(_) => {}
        }
    }
    for entry in flat {
        if entry.node.role != "row" {
            continue;
        }
        let has_icon_child = entry.node.children.iter().any(|child| child.icon_slot);
        if !has_icon_child {
            out.push(Violation::new(
                "icon-missing",
                &entry.path,
                "row has no icon slot child",
            ));
        }
    }
}

fn lint_hit_targets(flat: &[Flat<'_>], out: &mut Vec<Violation>) {
    for entry in flat {
        if !entry.node.hit_target {
            continue;
        }
        let bounds = entry.node.bounds;
        if bounds.width < 24.0 - 0.01 || bounds.height < 24.0 - 0.01 {
            out.push(Violation::new(
                "hit-target",
                &entry.path,
                format!(
                    "hit target is {:.1}x{:.1}px, smaller than 24x24",
                    bounds.width, bounds.height
                ),
            ));
        }
    }
}

fn lint_overflow(root: &LayoutNode, flat: &[Flat<'_>], out: &mut Vec<Violation>) {
    let window = root.bounds;
    for entry in flat {
        let bounds = entry.node.bounds;
        if bounds.width < -0.01 || bounds.height < -0.01 {
            out.push(Violation::new(
                "overflow",
                &entry.path,
                format!("negative bounds {bounds:?}"),
            ));
            continue;
        }
        if entry.path == root.role {
            continue;
        }
        if bounds.x < window.x - 0.01
            || bounds.y < window.y - 0.01
            || bounds.right() > window.right() + 0.01
            || bounds.bottom() > window.bottom() + 0.01
        {
            out.push(Violation::new(
                "overflow",
                &entry.path,
                format!("bounds {bounds:?} leave the window {window:?}"),
            ));
        }
    }
}

fn lint_tokens(
    root: &LayoutNode,
    flat: &[Flat<'_>],
    policy: &TokenPolicy,
    out: &mut Vec<Violation>,
) {
    if (root.bounds.width - policy.window_width).abs() > 0.01
        || (root.bounds.height - policy.window_height).abs() > 0.01
    {
        out.push(Violation::new(
            "token",
            &root.role,
            format!(
                "window size {:.1}x{:.1} is not the token size {:.1}x{:.1}",
                root.bounds.width, root.bounds.height, policy.window_width, policy.window_height
            ),
        ));
    }

    for entry in flat {
        let node = &*entry.node;
        if let Some(color) = node.color.as_deref() {
            check_token_color(
                color,
                node.token_source.as_deref(),
                &entry.path,
                policy,
                out,
            );
        }
        if let Some(background) = node.background.as_deref() {
            check_token_color(
                background,
                node.background_token_source.as_deref(),
                &entry.path,
                policy,
                out,
            );
        }
        if let Some(font) = &node.font {
            if !policy
                .allowed_sizes
                .iter()
                .any(|size| (*size - font.size).abs() <= 0.01)
            {
                out.push(Violation::new(
                    "token",
                    &entry.path,
                    format!(
                        "font size {} is not a token size {:?}",
                        font.size, policy.allowed_sizes
                    ),
                ));
            }
            if !policy.families.contains(&font.family) {
                out.push(Violation::new(
                    "token",
                    &entry.path,
                    format!(
                        "font family {:?} is not a token family {:?}",
                        font.family, policy.families
                    ),
                ));
            }
        }
    }
}

fn check_token_color(
    hex: &str,
    source: Option<&str>,
    path: &str,
    policy: &TokenPolicy,
    out: &mut Vec<Violation>,
) {
    let Some(source) = source else {
        out.push(Violation::new(
            "token",
            path,
            format!("color {hex} has no token_source (hard-coded value)"),
        ));
        return;
    };
    let name = canonical_name(source);
    let actual = parse_hex(hex);
    let mut expected: Vec<String> = Vec::new();
    let mut matched = false;
    for theme in &policy.themes {
        if let Some(value) = theme_color(theme, name) {
            matched |= actual == Some(value);
            expected.push(format!("{} {value:?}", theme.name));
        }
    }
    if expected.is_empty() {
        out.push(Violation::new(
            "token",
            path,
            format!("token_source {source:?} is in neither [color] nor [color_dark]"),
        ));
        return;
    }
    let Some(_actual) = actual else {
        out.push(Violation::new(
            "token",
            path,
            format!("color {hex:?} is not a hex color"),
        ));
        return;
    };
    if !matched {
        out.push(Violation::new(
            "token",
            path,
            format!(
                "color {hex} does not match {source} in any palette (expected {})",
                expected.join(" | ")
            ),
        ));
    }
}

/// Entry point for `cargo xtask ui-lint ...`.
pub fn main(args: &[String]) -> ExitCode {
    let mut file: Option<PathBuf> = None;
    let mut lab: Option<String> = None;
    let mut tokens: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--lab" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("ui-lint: --lab needs a name");
                    return ExitCode::from(2);
                };
                lab = Some(value.clone());
                index += 2;
            }
            "--tokens" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("ui-lint: --tokens needs a path");
                    return ExitCode::from(2);
                };
                tokens = Some(PathBuf::from(value));
                index += 2;
            }
            "--help" | "-h" => {
                eprintln!("usage: cargo xtask ui-lint [path/to/layout.json] [--lab <name>] [--tokens <path>]");
                eprintln!("  no args: lint the synthetic healthy dump (what `check` runs)");
                return ExitCode::from(2);
            }
            other if !other.starts_with('-') => {
                file = Some(PathBuf::from(other));
                index += 1;
            }
            other => {
                eprintln!("ui-lint: unknown argument {other:?}");
                return ExitCode::from(2);
            }
        }
    }
    if file.is_some() && lab.is_some() {
        eprintln!("ui-lint: pass either a file or --lab, not both");
        return ExitCode::from(2);
    }

    let policy_path = tokens.unwrap_or_else(default_tokens_path);
    let policy = match load_policy(&policy_path) {
        Ok(policy) => policy,
        Err(err) => {
            eprintln!("ui-lint: {err}");
            return ExitCode::from(2);
        }
    };

    let tree = if let Some(lab) = lab {
        match fetch_layout(&lab) {
            Ok(tree) => tree,
            Err(err) => {
                eprintln!("ui-lint: {err}");
                return ExitCode::from(2);
            }
        }
    } else if let Some(path) = file {
        match read_tree(&path) {
            Ok(tree) => tree,
            Err(err) => {
                eprintln!("ui-lint: {err}");
                return ExitCode::from(2);
            }
        }
    } else {
        synthetic_tree()
    };

    let violations = lint_tree(&tree, &policy);
    let count = tree.node_count();
    let palettes: Vec<&str> = policy
        .themes
        .iter()
        .map(|theme| theme.name.as_str())
        .collect();
    if violations.is_empty() {
        println!(
            "ui-lint: clean (9 rules, {count} nodes, palettes: {})",
            palettes.join(" + ")
        );
        ExitCode::SUCCESS
    } else {
        for violation in &violations {
            println!(
                "{} {}: {}",
                violation.rule, violation.path, violation.message
            );
        }
        eprintln!(
            "ui-lint: FAIL ({} violations, {count} nodes, palettes: {})",
            violations.len(),
            palettes.join(" + ")
        );
        ExitCode::from(1)
    }
}

/// The dump `xtask check` lints: the same tree `zugctl layout` would
/// print for an open launcher with an empty query.
pub fn synthetic_tree() -> LayoutNode {
    let state = zug_lab::LabAppState::new();
    let snapshot = state.open();
    zug_lab::build_layout(&snapshot)
}

fn read_tree(path: &Path) -> Result<LayoutNode, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|err| format!("{} is not a layout dump: {err}", path.display()))
}

fn fetch_layout(lab: &str) -> Result<LayoutNode, String> {
    let config = zug_lab::LabConfig::new(lab).map_err(|err| err.message().to_owned())?;
    let response = zug_lab::call_pipe(
        &config.pipe_name,
        &zug_lab::RpcRequest {
            cmd: "layout".to_owned(),
            text: None,
            chord: None,
            index: None,
            id: None,
            since_ms: None,
            timeout_ms: None,
            path: None,
            scale: None,
        },
    )?;
    if !response.ok {
        return Err(response
            .error
            .unwrap_or_else(|| "layout request failed".to_owned()));
    }
    response
        .layout
        .ok_or_else(|| "layout reply carried no layout".to_owned())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in <root>/xtask")
        .to_path_buf()
}

fn default_tokens_path() -> PathBuf {
    workspace_root().join("docs/spec/design-tokens.toml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_lab::{Bounds, Font};

    fn policy() -> TokenPolicy {
        TokenPolicy::test_policy()
    }

    /// Light policy whose `text_tertiary` token itself is the dim 3.88:1
    /// shade: contrast resolves `token_source`, so the token has to be the
    /// thing that fails, not a stray literal.
    fn dim_tertiary_policy() -> TokenPolicy {
        let mut policy = policy();
        policy.themes[0].palette.insert(
            "text_tertiary".to_owned(),
            parse_hex("#6E8078FF").expect("hex"),
        );
        policy
    }

    fn window() -> LayoutNode {
        let mut node = LayoutNode::leaf("window", Bounds::new(0.0, 0.0, 750.0, 474.0));
        node.background = Some("#F5F7F3FF".to_owned());
        node.background_token_source = Some("color.window_tint".to_owned());
        node
    }

    fn leaf(role: &str, bounds: Bounds) -> LayoutNode {
        LayoutNode::leaf(role, bounds)
    }

    fn rules_for(tree: &LayoutNode) -> Vec<String> {
        lint_tree(tree, &policy())
            .into_iter()
            .map(|violation| violation.rule)
            .collect()
    }

    fn has_rule(tree: &LayoutNode, rule: &str) -> bool {
        rules_for(tree).into_iter().any(|name| name == rule)
    }

    #[test]
    fn real_policy_loads_the_token_file() {
        let policy = load_policy(&default_tokens_path()).expect("load tokens");
        assert_eq!(policy.window_width, 750.0);
        assert_eq!(policy.window_height, 474.0);
        assert_eq!(policy.grid, 4.0);
        assert_eq!(policy.min_contrast_text, 4.5);
        assert_eq!(policy.min_contrast_icon, 3.0);
        assert!(policy.palette.contains_key("text_primary"));
        assert!(policy.allowed_sizes.contains(&12.5));
        // Both palettes are loaded: `[color]` light and the default-theme
        // `[color_dark]`, each with its own opaque canvas.
        assert_eq!(policy.themes.len(), 2, "{:?}", policy.themes);
        assert_eq!(policy.themes[0].window, [0xF4, 0xF7, 0xFC]);
        assert_eq!(policy.themes[1].window, [0x0B, 0x12, 0x20]);
        assert!(policy.themes[1].palette.contains_key("ink"));
    }

    #[test]
    fn builder_dump_is_lint_clean() {
        let policy = load_policy(&default_tokens_path()).expect("load tokens");
        let violations = lint_tree(&synthetic_tree(), &policy);
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[test]
    fn text_truncated_passes_when_nothing_is_cut() {
        let mut root = window();
        root.children = vec![leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0))];
        assert!(!has_rule(&root, "text-truncated"));
    }

    #[test]
    fn text_truncated_fails_when_cut_without_truncatable() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.truncated = true;
        root.children = vec![child];
        let violations = lint_tree(&root, &policy());
        assert!(violations
            .iter()
            .any(|violation| violation.rule == "text-truncated"));
    }

    #[test]
    fn text_truncated_passes_when_the_node_is_truncatable() {
        let mut root = window();
        let mut child = leaf("row-subtitle", Bounds::new(12.0, 12.0, 200.0, 14.0));
        child.truncated = true;
        child.truncatable = true;
        root.children = vec![child];
        assert!(!has_rule(&root, "text-truncated"));
    }

    #[test]
    fn overlap_passes_for_disjoint_siblings() {
        let mut root = window();
        root.children = vec![
            leaf("row-title", Bounds::new(12.0, 12.0, 100.0, 18.0)),
            leaf("row-subtitle", Bounds::new(12.0, 40.0, 100.0, 14.0)),
        ];
        assert!(!has_rule(&root, "overlap"));
    }

    #[test]
    fn overlap_fails_for_intersecting_siblings() {
        let mut root = window();
        root.children = vec![
            leaf("row-title", Bounds::new(12.0, 12.0, 100.0, 30.0)),
            leaf("row-tag", Bounds::new(100.0, 30.0, 60.0, 20.0)),
        ];
        assert!(has_rule(&root, "overlap"));
    }

    #[test]
    fn overlap_passes_for_edge_touching_rows() {
        let mut root = window();
        root.children = vec![
            leaf("row", Bounds::new(12.0, 12.0, 726.0, 40.0)),
            leaf("row", Bounds::new(12.0, 52.0, 726.0, 40.0)),
        ];
        assert!(!has_rule(&root, "overlap"));
    }

    #[test]
    fn grid_passes_for_on_grid_padding() {
        let mut root = window();
        let mut child = leaf("row", Bounds::new(12.0, 12.0, 726.0, 40.0));
        child.padding = Some([4.0, 8.0, 12.0, 16.0]);
        root.children = vec![child];
        assert!(!has_rule(&root, "grid"));
    }

    #[test]
    fn grid_fails_for_off_grid_padding() {
        let mut root = window();
        let mut child = leaf("row", Bounds::new(12.0, 12.0, 726.0, 40.0));
        child.padding = Some([5.0, 8.0, 8.0, 8.0]);
        root.children = vec![child];
        let violations = lint_tree(&root, &policy());
        assert!(violations.iter().any(|violation| violation.rule == "grid"));
    }

    #[test]
    fn contrast_passes_for_primary_on_window() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#18211EFF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        assert!(!has_rule(&root, "contrast"));
    }

    #[test]
    fn overlap_ignores_out_of_flow_overlays() {
        let mut root = window();
        let mut panel = leaf("action-panel", Bounds::new(100.0, 40.0, 240.0, 200.0));
        panel.overlay = true;
        root.children = vec![leaf("list", Bounds::new(0.0, 40.0, 700.0, 380.0)), panel];
        assert!(!has_rule(&root, "overlap"));

        // The same geometry without the overlay flag is a real overlap.
        let mut root = window();
        root.children = vec![
            leaf("list", Bounds::new(0.0, 40.0, 700.0, 380.0)),
            leaf("action-panel", Bounds::new(100.0, 40.0, 240.0, 200.0)),
        ];
        assert!(has_rule(&root, "overlap"));
    }

    #[test]
    fn contrast_fails_for_tertiary_body_text() {
        // 3.88:1 clears the 3.0 icon threshold but must fail 4.5:1 for body
        // text; the icon/chrome test below reuses this exact token.
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#6E8078FF".to_owned());
        child.token_source = Some("color.text_tertiary".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        let violations = lint_tree(&root, &dim_tertiary_policy());
        assert!(violations
            .iter()
            .any(|violation| violation.rule == "contrast"));
    }

    #[test]
    fn contrast_uses_the_icon_threshold_for_icons_and_chrome() {
        let mut root = window();
        let mut icon = leaf("row-icon", Bounds::new(12.0, 12.0, 20.0, 20.0));
        icon.icon_slot = true;
        icon.icon = Some("app:toggle-hdr".to_owned());
        icon.color = Some("#6E8078FF".to_owned());
        icon.token_source = Some("color.text_tertiary".to_owned());
        // 3.88:1 clears the 3.0 icon bar that would fail body text.
        let light = dim_tertiary_policy();
        assert!(contrast_ratio([0x6E, 0x80, 0x78, 0xFF], light.themes[0].window) > 3.0);
        root.children = vec![icon];
        let violations = lint_tree(&root, &dim_tertiary_policy());
        assert!(violations
            .iter()
            .all(|violation| violation.rule != "contrast"));

        let mut root = window();
        let mut header = leaf("section-header", Bounds::new(16.0, 12.0, 200.0, 20.0));
        header.text = Some("Commands".to_owned());
        header.color = Some("#6E8078FF".to_owned());
        header.token_source = Some("color.text_tertiary".to_owned());
        header.font = Some(Font::new("Archivo", 11.5, 600));
        root.children = vec![header];
        let violations = lint_tree(&root, &dim_tertiary_policy());
        assert!(violations
            .iter()
            .all(|violation| violation.rule != "contrast"));
    }

    #[test]
    fn contrast_lints_the_dark_palette_too() {
        // A dump that mirrors the light `[color]` values must still be
        // measured against Midnight Blue: `color.text_secondary` resolves to
        // `muted` over `bg` there.
        let mut root = window();
        let mut child = leaf("row-subtitle", Bounds::new(12.0, 12.0, 200.0, 14.0));
        child.text = Some("Switch HDR on/off".to_owned());
        child.color = Some("#5E7169FF".to_owned());
        child.token_source = Some("color.text_secondary".to_owned());
        child.font = Some(Font::new("Archivo", 12.5, 400));
        root.children = vec![child];
        let policy = TokenPolicy::test_policy_themed();
        let clean = lint_tree(&root, &policy);
        assert!(
            clean.iter().all(|violation| violation.rule != "contrast"),
            "{clean:?}"
        );

        // Dim the dark `muted` ink only: the light pass still passes, so the
        // violation proves the dark palette was actually evaluated.
        let mut policy = TokenPolicy::test_policy_themed();
        policy.themes[1]
            .palette
            .insert("muted".to_owned(), parse_hex("#3A4453FF").expect("hex"));
        let violations = lint_tree(&root, &policy);
        let contrast: Vec<_> = violations
            .iter()
            .filter(|violation| violation.rule == "contrast")
            .collect();
        assert_eq!(contrast.len(), 1, "{violations:?}");
        assert!(
            contrast[0].message.contains("[color_dark] dark"),
            "{}",
            contrast[0].message
        );
    }

    #[test]
    fn token_accepts_a_color_from_either_palette() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        // #60A5FA is `[color_dark].accent`; the light `[color].accent` is
        // #236F58, so only a two-palette token rule accepts this dump.
        child.color = Some("#60A5FAFF".to_owned());
        child.token_source = Some("color.accent".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        let policy = TokenPolicy::test_policy_themed();
        let violations = lint_tree(&root, &policy);
        assert!(
            violations.iter().all(|violation| violation.rule != "token"),
            "{violations:?}"
        );

        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#123456FF".to_owned());
        child.token_source = Some("color.accent".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        assert!(lint_tree(&root, &policy)
            .iter()
            .any(|violation| violation.rule == "token"));
    }

    #[test]
    fn contrast_fails_for_dim_icons_below_three_to_one() {
        let mut root = window();
        let mut icon = leaf("row-icon", Bounds::new(12.0, 12.0, 20.0, 20.0));
        icon.icon_slot = true;
        icon.icon = Some("app:toggle-hdr".to_owned());
        icon.color = Some("#C9D6C9FF".to_owned());
        icon.token_source = Some("color.kbd_border".to_owned());
        root.children = vec![icon];
        assert!(has_rule(&root, "contrast"));
    }

    #[test]
    fn baseline_passes_when_rows_align() {
        let mut root = window();
        let mut rows = Vec::new();
        for index in 0..3 {
            let y = 100.0 + index as f32 * 44.0;
            let mut row = leaf("row", Bounds::new(12.0, y, 726.0, 40.0));
            row.children = vec![{
                let mut title = leaf("row-title", Bounds::new(48.0, y + 2.0, 200.0, 18.0));
                title.baseline_y = Some(y + 17.0);
                title
            }];
            rows.push(row);
        }
        root.children = rows;
        assert!(!has_rule(&root, "baseline"));
    }

    #[test]
    fn baseline_fails_when_a_row_drifts() {
        let mut root = window();
        let mut rows = Vec::new();
        for (index, drift) in [0.0, 0.0, 3.0].into_iter().enumerate() {
            let y = 100.0 + index as f32 * 44.0;
            let mut row = leaf("row", Bounds::new(12.0, y, 726.0, 40.0));
            row.children = vec![{
                let mut title = leaf("row-title", Bounds::new(48.0, y + 2.0, 200.0, 18.0));
                title.baseline_y = Some(y + 17.0 + drift);
                title
            }];
            rows.push(row);
        }
        root.children = rows;
        assert!(has_rule(&root, "baseline"));
    }

    #[test]
    fn icon_missing_passes_when_every_row_has_an_icon() {
        let mut root = window();
        let mut row = leaf("row", Bounds::new(12.0, 12.0, 726.0, 40.0));
        row.children = vec![{
            let mut icon = leaf("row-icon", Bounds::new(20.0, 22.0, 20.0, 20.0));
            icon.icon_slot = true;
            icon.icon = Some("app:toggle-hdr".to_owned());
            icon
        }];
        root.children = vec![row];
        assert!(!has_rule(&root, "icon-missing"));
    }

    #[test]
    fn icon_missing_fails_for_empty_fallback_and_absent_slots() {
        for (index, bad) in [None, Some(""), Some("fallback")].into_iter().enumerate() {
            let mut root = window();
            let mut row = leaf("row", Bounds::new(12.0, 12.0, 726.0, 40.0));
            row.children = vec![{
                let mut icon = leaf("row-icon", Bounds::new(20.0, 22.0, 20.0, 20.0));
                icon.icon_slot = true;
                icon.icon = bad.map(str::to_owned);
                icon
            }];
            root.children = vec![row];
            assert!(has_rule(&root, "icon-missing"), "case {index} should fail");
        }

        let mut root = window();
        root.children = vec![leaf("row", Bounds::new(12.0, 12.0, 726.0, 40.0))];
        assert!(has_rule(&root, "icon-missing"));
    }

    #[test]
    fn hit_target_passes_at_twenty_four_px() {
        let mut root = window();
        let mut child = leaf("row", Bounds::new(12.0, 12.0, 726.0, 40.0));
        child.hit_target = true;
        root.children = vec![child];
        assert!(!has_rule(&root, "hit-target"));
    }

    #[test]
    fn hit_target_fails_below_twenty_four_px() {
        let mut root = window();
        let mut child = leaf("icon-button", Bounds::new(12.0, 12.0, 20.0, 20.0));
        child.hit_target = true;
        root.children = vec![child];
        assert!(has_rule(&root, "hit-target"));
    }

    #[test]
    fn overflow_passes_inside_the_window() {
        let mut root = window();
        root.children = vec![leaf("row", Bounds::new(12.0, 430.0, 726.0, 40.0))];
        assert!(!has_rule(&root, "overflow"));
    }

    #[test]
    fn overflow_fails_outside_the_window() {
        let mut root = window();
        root.children = vec![leaf("row", Bounds::new(700.0, 430.0, 200.0, 40.0))];
        assert!(has_rule(&root, "overflow"));
    }

    #[test]
    fn token_passes_for_token_colors_sizes_and_window() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#18211EFF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        assert!(!has_rule(&root, "token"));
    }

    #[test]
    fn token_fails_for_hard_coded_color() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#18211EFF".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));
    }

    #[test]
    fn token_fails_for_mismatched_and_unknown_tokens() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#5E7169FF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));

        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#18211EFF".to_owned());
        child.token_source = Some("color.text_vapor".to_owned());
        child.font = Some(Font::new("Archivo", 14.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));
    }

    #[test]
    fn token_fails_for_unknown_sizes_and_wrong_window_size() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#18211EFF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Archivo", 15.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));

        let mut root = LayoutNode::leaf("window", Bounds::new(0.0, 0.0, 800.0, 474.0));
        root.background = Some("#F5F7F3FF".to_owned());
        root.background_token_source = Some("color.window_tint".to_owned());
        assert!(has_rule(&root, "token"));
    }
}
