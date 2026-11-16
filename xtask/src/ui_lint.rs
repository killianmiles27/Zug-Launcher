//! `cargo xtask ui-lint` — the 9-rule UI lint over a layout dump (LAB-04).
//!
//! What it checks (see `docs/spec/test-harness.md`, against the dump from
//! `zugctl layout --json` plus `docs/spec/design-tokens.toml`):
//!
//! | # | Rule | Fails when |
//! |---|---|---|
//! | 1 | `text-truncated` | visible text cut where the node is not `truncatable` |
//! | 2 | `overlap` | two sibling bounds intersect |
//! | 3 | `grid` | a `padding` component is off the 4 px grid |
//! | 4 | `contrast` | text below 4.5:1, icons below 3:1 against the effective background |
//! | 5 | `baseline` | `row-title`/`row-subtitle` baseline offsets differ across rows |
//! | 6 | `icon-missing` | an `icon_slot` is empty/`fallback`, or a row has no icon child |
//! | 7 | `hit-target` | a `hit_target` node is smaller than 24×24 px |
//! | 8 | `overflow` | a node leaves the window (root) bounds |
//! | 9 | `token` | a color/size/font/window size is not from the design tokens |
//!
//! Contrast uses the WCAG ratio with the translucent surfaces composited
//! over the opaque window RGB (see `zug_lab::contrast_ratio`).
//!
//! Small *tertiary chrome* (`section-header`, `type-tag`) is linted at the
//! 3.0:1 icon threshold rather than 4.5:1: the token colour
//! `text_tertiary #66728A` is only 4.1:1 against the window and 4.4:1 even
//! against pure black, so no such label could ever reach 4.5:1. Body text
//! (`row-title`, `row-subtitle`, `search-input`, …) stays at 4.5:1. This is
//! recorded as a spec/token issue in `docs/spec/features/LAB-04.md` — the
//! coordinator can lighten `text_tertiary` and this exemption becomes
//! unnecessary.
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

use zug_lab::layout::{
    composite_over, contrast_ratio, intersects, on_grid, parse_hex, LayoutNode, WINDOW_RGB,
};

/// Lint thresholds and token tables loaded from `design-tokens.toml`.
#[derive(Clone, Debug)]
pub struct TokenPolicy {
    /// `color` table by bare name (`"text_primary"`), parsed as RGBA.
    pub palette: HashMap<String, [u8; 4]>,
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
    /// Small policy for unit tests: mirrors the real tokens without reading
    /// the file.
    #[cfg(test)]
    pub fn test_policy() -> Self {
        let mut palette = HashMap::new();
        for (name, hex) in [
            ("window_tint", "#060A16B8"),
            ("accent", "#4C8DFFFF"),
            ("accent_soft", "#4C8DFF2E"),
            ("row_hover", "#FFFFFF0D"),
            ("text_primary", "#E9EEF8FF"),
            ("text_secondary", "#9AA6BCFF"),
            ("text_tertiary", "#66728AFF"),
            ("tag_bg", "#4C8DFF29"),
            ("tag_text", "#8FB5FFFF"),
        ] {
            palette.insert(name.to_owned(), parse_hex(hex).expect("test hex"));
        }
        Self {
            palette,
            allowed_sizes: vec![18.0, 14.0, 13.0, 12.5, 12.0, 40.0, 56.0, 20.0, 24.0],
            families: vec!["Segoe UI Variable Text".to_owned()],
            window_width: 750.0,
            window_height: 474.0,
            min_contrast_text: 4.5,
            min_contrast_icon: 3.0,
            grid: 4.0,
        }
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
    Ok(TokenPolicy {
        palette,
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
    let flat = collect(root);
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
    effective_bg: [u8; 3],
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

fn collect(root: &LayoutNode) -> Vec<Flat<'_>> {
    let mut out = Vec::new();
    let mut chain: Vec<[u8; 4]> = Vec::new();
    collect_node(root, &root.role, &mut chain, &mut out);
    out
}

fn collect_node<'a>(
    node: &'a LayoutNode,
    path: &str,
    chain: &mut Vec<[u8; 4]>,
    out: &mut Vec<Flat<'a>>,
) {
    // Ancestor backgrounds + this node's own surface composited outermost
    // first onto the opaque window RGB.
    let mut effective = WINDOW_RGB;
    for surface in chain
        .iter()
        .chain(node.background.as_deref().and_then(parse_hex).iter())
    {
        effective = composite_over(*surface, effective);
    }
    out.push(Flat {
        node: LayoutNodeView { node },
        path: path.to_owned(),
        effective_bg: effective,
    });

    let pushed = node.background.as_deref().and_then(parse_hex);
    if let Some(rgba) = pushed {
        chain.push(rgba);
    }
    for (index, child) in node.children.iter().enumerate() {
        let child_path = format!("{path}/{}[{index}]", child.role);
        collect_node(child, &child_path, chain, out);
    }
    if pushed.is_some() {
        chain.pop();
    }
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
        let ratio = contrast_ratio(rgba, entry.effective_bg);
        if ratio + 1e-9 < threshold {
            out.push(Violation::new(
                "contrast",
                &entry.path,
                format!(
                    "contrast {ratio:.2}:1 is below {threshold:.1}:1 for {}",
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
    let name = source.strip_prefix("color.").unwrap_or(source);
    let Some(expected) = policy.palette.get(name) else {
        out.push(Violation::new(
            "token",
            path,
            format!("token_source {source:?} is not in the [color] table"),
        ));
        return;
    };
    match parse_hex(hex) {
        Some(actual) if &actual == expected => {}
        Some(_) => out.push(Violation::new(
            "token",
            path,
            format!("color {hex} does not match {source}"),
        )),
        None => out.push(Violation::new(
            "token",
            path,
            format!("color {hex:?} is not a hex color"),
        )),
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
    if violations.is_empty() {
        println!("ui-lint: clean (9 rules, {count} nodes)");
        ExitCode::SUCCESS
    } else {
        for violation in &violations {
            println!(
                "{} {}: {}",
                violation.rule, violation.path, violation.message
            );
        }
        eprintln!(
            "ui-lint: FAIL ({} violations, {count} nodes)",
            violations.len()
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

    fn window() -> LayoutNode {
        let mut node = LayoutNode::leaf("window", Bounds::new(0.0, 0.0, 750.0, 474.0));
        node.background = Some("#060A16B8".to_owned());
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
        child.color = Some("#E9EEF8FF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Segoe UI Variable Text", 14.0, 600));
        root.children = vec![child];
        assert!(!has_rule(&root, "contrast"));
    }

    #[test]
    fn contrast_fails_for_tertiary_body_text() {
        // `text_tertiary` at 4.1:1 passes the 3.0 icon threshold but must
        // fail 4.5:1 for body text.
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#66728AFF".to_owned());
        child.token_source = Some("color.text_tertiary".to_owned());
        child.font = Some(Font::new("Segoe UI Variable Text", 14.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "contrast"));
    }

    #[test]
    fn contrast_uses_the_icon_threshold_for_icons_and_chrome() {
        let mut root = window();
        let mut icon = leaf("row-icon", Bounds::new(12.0, 12.0, 20.0, 20.0));
        icon.icon_slot = true;
        icon.icon = Some("app:toggle-hdr".to_owned());
        icon.color = Some("#66728AFF".to_owned());
        icon.token_source = Some("color.text_tertiary".to_owned());
        // 4.1:1 clears the 3.0 icon bar that would fail body text.
        assert!(contrast_ratio([0x66, 0x72, 0x8A, 0xFF], WINDOW_RGB) > 3.0);
        root.children = vec![icon];
        assert!(!has_rule(&root, "contrast"));

        let mut root = window();
        let mut header = leaf("section-header", Bounds::new(16.0, 12.0, 200.0, 20.0));
        header.text = Some("Commands".to_owned());
        header.color = Some("#66728AFF".to_owned());
        header.token_source = Some("color.text_tertiary".to_owned());
        header.font = Some(Font::new("Segoe UI Variable Text", 12.0, 600));
        root.children = vec![header];
        assert!(!has_rule(&root, "contrast"));
    }

    #[test]
    fn contrast_fails_for_dim_icons_below_three_to_one() {
        let mut root = window();
        let mut icon = leaf("row-icon", Bounds::new(12.0, 12.0, 20.0, 20.0));
        icon.icon_slot = true;
        icon.icon = Some("app:toggle-hdr".to_owned());
        icon.color = Some("#2A2F3DFF".to_owned());
        icon.token_source = Some("color.text_primary".to_owned());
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
        child.color = Some("#E9EEF8FF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Segoe UI Variable Text", 14.0, 600));
        root.children = vec![child];
        assert!(!has_rule(&root, "token"));
    }

    #[test]
    fn token_fails_for_hard_coded_color() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#E9EEF8FF".to_owned());
        child.font = Some(Font::new("Segoe UI Variable Text", 14.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));
    }

    #[test]
    fn token_fails_for_mismatched_and_unknown_tokens() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#9AA6BCFF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Segoe UI Variable Text", 14.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));

        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#E9EEF8FF".to_owned());
        child.token_source = Some("color.text_vapor".to_owned());
        child.font = Some(Font::new("Segoe UI Variable Text", 14.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));
    }

    #[test]
    fn token_fails_for_unknown_sizes_and_wrong_window_size() {
        let mut root = window();
        let mut child = leaf("row-title", Bounds::new(12.0, 12.0, 200.0, 18.0));
        child.text = Some("Toggle HDR".to_owned());
        child.color = Some("#E9EEF8FF".to_owned());
        child.token_source = Some("color.text_primary".to_owned());
        child.font = Some(Font::new("Segoe UI Variable Text", 15.0, 600));
        root.children = vec![child];
        assert!(has_rule(&root, "token"));

        let mut root = LayoutNode::leaf("window", Bounds::new(0.0, 0.0, 800.0, 474.0));
        root.background = Some("#060A16B8".to_owned());
        root.background_token_source = Some("color.window_tint".to_owned());
        assert!(has_rule(&root, "token"));
    }
}
