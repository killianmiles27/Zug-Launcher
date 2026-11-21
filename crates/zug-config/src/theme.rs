//! Themes & theme editor (DATA-04).
//!
//! A theme is a TOML document of design tokens in exactly the shape of
//! `docs/spec/design-tokens.toml` (`[color]`, `[glass]`, `[type]`, `[layout]`,
//! `[motion]`, `[lint]`) plus a top-level `name`. The Settings UI theme
//! editor (outside this crate) builds and validates themes through this
//! module:
//!
//! * [`Theme::parse`] / [`Theme::to_toml`] — TOML round-trips.
//! * [`Theme::validate`] — semantic checks mirroring the `zug-ui` token
//!   contract (window dims > 0, spacing on the lint grid, type sizes > 0,
//!   type colours resolve, every hex is `#RRGGBB[AA]`). Returns a
//!   [`ThemeValidation`] listing every problem so the editor can show them
//!   inline instead of failing the whole file.
//! * [`Theme::preview`] — the live-preview state a UI needs: which tokens
//!   changed relative to the current theme, plus whether the candidate is
//!   valid to apply right now.
//! * [`Theme::builtin`] / [`Theme::builtin_names`] — the four shipped
//!   themes: `'Zug Night'` (default; token-for-token the values in
//!   `docs/spec/design-tokens.toml`), `'Glacier'`, `'Black Ice'`, and the
//!   light `'Firn'`.
//!
//! Colours are kept as hex strings, never parsed into pixels here, so a
//! theme file stays exactly what the user edited (and diffs stay readable).

use std::fmt;

use serde::{Deserialize, Serialize};

/// One token that differs between two themes (live-preview diff row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeChange {
    /// Token path, e.g. `color.accent` or `layout.row_height`.
    pub path: String,
    /// Value in the first (current) theme, rendered for display.
    pub from: String,
    /// Value in the second (candidate) theme, rendered for display.
    pub to: String,
}

/// Validation state for one [`Theme`], for the editor's inline display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeValidation {
    /// Human-readable problems, one per violated rule (empty = valid).
    pub errors: Vec<String>,
}

impl ThemeValidation {
    /// True when the theme may be applied/previewed as-is.
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Live-preview state: the token diff plus the candidate's validation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemePreview {
    /// Tokens that differ from the current theme, in table order.
    pub changed: Vec<ThemeChange>,
    /// Validation of the candidate (does not block showing the diff).
    pub validation: ThemeValidation,
}

/// TOML document of design tokens plus a theme name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    /// Display name, e.g. `"Zug Night"`. Empty only in nameless drafts.
    #[serde(default)]
    pub name: String,
    /// The `[color]` table.
    pub color: ColorTokens,
    /// The `[glass]` table.
    pub glass: GlassTokens,
    /// The `[type]` table.
    #[serde(rename = "type")]
    pub type_: TypeTokens,
    /// The `[layout]` table.
    pub layout: LayoutTokens,
    /// The `[motion]` table.
    pub motion: MotionTokens,
    /// The `[lint]` table (also consumed by `cargo xtask ui-lint`).
    pub lint: LintTokens,
}

/// Error type for [`Theme::parse`] / [`Theme::validate_or_err`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeError {
    /// TOML did not parse into the token tables.
    Parse(String),
    /// Parsed, but failed semantic validation.
    Invalid(Vec<String>),
}

impl fmt::Display for ThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) => write!(f, "cannot parse theme TOML: {message}"),
            Self::Invalid(errors) => {
                write!(f, "theme is invalid: {}", errors.join("; "))
            }
        }
    }
}

impl std::error::Error for ThemeError {}

/// The `[color]` table. Values are `#RRGGBB` or `#RRGGBBAA` hex strings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorTokens {
    /// Window tint (navy-black over DWM acrylic).
    pub window_tint: String,
    /// Window tint in compact (bar-only) mode.
    pub window_tint_compact: String,
    /// Outer 1 px glass hairline.
    pub glass_border: String,
    /// Inner rim highlight, top-lit.
    pub glass_rim_top: String,
    /// 135° glass sheen.
    pub glass_sheen: String,
    /// Glacier-blue accent.
    pub accent: String,
    /// Pressed accent / focus ring.
    pub accent_strong: String,
    /// Selected-row background (accent at ~18%).
    pub accent_soft: String,
    /// Row hover wash.
    pub row_hover: String,
    /// Primary text.
    pub text_primary: String,
    /// Secondary text.
    pub text_secondary: String,
    /// Tertiary text / labels.
    pub text_tertiary: String,
    /// Hairline divider.
    pub divider: String,
    /// Key-cap background.
    pub kbd_bg: String,
    /// Key-cap border.
    pub kbd_border: String,
    /// Tag background.
    pub tag_bg: String,
    /// Tag text.
    pub tag_text: String,
    /// Danger state.
    pub danger: String,
    /// Success state.
    pub success: String,
    /// Warning state.
    pub warning: String,
}

/// The `[glass]` table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlassTokens {
    /// Rim highlight fade fraction of window height.
    pub rim_fade_fraction: f32,
    /// Sheen angle in degrees.
    pub sheen_angle_deg: f32,
    /// Grain opacity (kills gradient banding).
    pub noise_opacity: f32,
    /// Outer window shadow.
    pub shadow_outer: ShadowTokens,
    /// Inner highlight shadow.
    pub shadow_inner: ShadowTokens,
}

/// One glass shadow (`y`/`blur` in logical px, `color` hex).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShadowTokens {
    /// Vertical offset.
    pub y: f32,
    /// Blur radius.
    pub blur: f32,
    /// Shadow colour.
    pub color: String,
}

/// The `[type]` table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeTokens {
    /// Primary font family.
    pub family: String,
    /// Fallback font family.
    pub family_fallback: String,
    /// Monospace family.
    pub family_mono: String,
    /// Search input style.
    pub search_input: TypeStyle,
    /// Result row title style.
    pub row_title: TypeStyle,
    /// Result row subtitle style.
    pub row_subtitle: TypeStyle,
    /// Section header style.
    pub section_header: TypeStyle,
    /// Type tag style.
    pub type_tag: TypeStyle,
    /// Search placeholder text.
    pub placeholder: String,
}

/// One text style (size in logical px, CSS-style weight, colour-table key).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeStyle {
    /// Size in logical px.
    pub size: f32,
    /// Weight (400 / 600).
    pub weight: u16,
    /// Key into [`ColorTokens`], e.g. `"text_primary"`.
    pub color: String,
}

/// The `[layout]` table (logical px at 100% scale).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutTokens {
    /// Expanded window width.
    pub window_width: f32,
    /// Expanded window height.
    pub window_height: f32,
    /// Compact (bar-only) height.
    pub compact_height: f32,
    /// Quick-favorites strip height.
    pub favorites_strip: f32,
    /// Window corner radius.
    pub window_radius: f32,
    /// Search bar height.
    pub search_bar_height: f32,
    /// Logo size.
    pub logo_size: f32,
    /// Result row height.
    pub row_height: f32,
    /// Row icon size.
    pub row_icon: f32,
    /// Row corner radius.
    pub row_radius: f32,
    /// Footer height.
    pub footer_height: f32,
    /// Spacing scale (strictly increasing multiples of the lint grid).
    pub spacing: Vec<f32>,
    /// Minimum hit-target size.
    pub min_hit_target: f32,
    /// Window top as a fraction of work-area height.
    pub top_offset_fraction: f32,
}

/// The `[motion]` table (durations in ms).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionTokens {
    /// Window-open fade+scale duration.
    pub open_ms: u32,
    /// Window-open scale start.
    pub open_scale_from: f32,
    /// Window-close duration.
    pub close_ms: u32,
    /// Compact→expanded height spring duration.
    pub compact_expand_ms: u32,
    /// List fade delay.
    pub list_fade_delay_ms: u32,
    /// Selection slide spring.
    pub selection_spring: SpringTokens,
    /// One-time rim sweep duration.
    pub rim_sweep_ms: u32,
    /// Rim sweep opacity.
    pub rim_sweep_opacity: f32,
}

/// Selection-slide spring parameters.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringTokens {
    /// Stiffness.
    pub stiffness: f32,
    /// Damping.
    pub damping: f32,
}

/// The `[lint]` table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LintTokens {
    /// Minimum text contrast ratio.
    pub min_contrast_text: f32,
    /// Minimum icon contrast ratio.
    pub min_contrast_icon: f32,
    /// Spacing grid in px.
    pub grid: f32,
}

impl ColorTokens {
    /// Colour hex by the name a `[type]` style references, if known.
    pub fn by_name(&self, name: &str) -> Option<&str> {
        Some(match name {
            "window_tint" => self.window_tint.as_str(),
            "window_tint_compact" => self.window_tint_compact.as_str(),
            "glass_border" => self.glass_border.as_str(),
            "glass_rim_top" => self.glass_rim_top.as_str(),
            "glass_sheen" => self.glass_sheen.as_str(),
            "accent" => self.accent.as_str(),
            "accent_strong" => self.accent_strong.as_str(),
            "accent_soft" => self.accent_soft.as_str(),
            "row_hover" => self.row_hover.as_str(),
            "text_primary" => self.text_primary.as_str(),
            "text_secondary" => self.text_secondary.as_str(),
            "text_tertiary" => self.text_tertiary.as_str(),
            "divider" => self.divider.as_str(),
            "kbd_bg" => self.kbd_bg.as_str(),
            "kbd_border" => self.kbd_border.as_str(),
            "tag_bg" => self.tag_bg.as_str(),
            "tag_text" => self.tag_text.as_str(),
            "danger" => self.danger.as_str(),
            "success" => self.success.as_str(),
            "warning" => self.warning.as_str(),
            _ => return None,
        })
    }

    /// Every `(name, hex)` pair, in file order.
    pub fn entries(&self) -> [(&'static str, &str); 20] {
        [
            ("window_tint", self.window_tint.as_str()),
            ("window_tint_compact", self.window_tint_compact.as_str()),
            ("glass_border", self.glass_border.as_str()),
            ("glass_rim_top", self.glass_rim_top.as_str()),
            ("glass_sheen", self.glass_sheen.as_str()),
            ("accent", self.accent.as_str()),
            ("accent_strong", self.accent_strong.as_str()),
            ("accent_soft", self.accent_soft.as_str()),
            ("row_hover", self.row_hover.as_str()),
            ("text_primary", self.text_primary.as_str()),
            ("text_secondary", self.text_secondary.as_str()),
            ("text_tertiary", self.text_tertiary.as_str()),
            ("divider", self.divider.as_str()),
            ("kbd_bg", self.kbd_bg.as_str()),
            ("kbd_border", self.kbd_border.as_str()),
            ("tag_bg", self.tag_bg.as_str()),
            ("tag_text", self.tag_text.as_str()),
            ("danger", self.danger.as_str()),
            ("success", self.success.as_str()),
            ("warning", self.warning.as_str()),
        ]
    }
}

/// `#RRGGBB` or `#RRGGBBAA` with valid hex digits.
fn is_hex_color(value: &str) -> bool {
    let digits = value.strip_prefix('#').unwrap_or("");
    matches!(digits.len(), 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit())
}

fn render_f32(value: f32) -> String {
    if value.fract().abs() < f32::EPSILON {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

impl Theme {
    /// Parses a theme TOML document (the `name` key is optional for drafts;
    /// [`Theme::validate`] requires it before applying).
    pub fn parse(text: &str) -> Result<Self, ThemeError> {
        toml::from_str(text).map_err(|e| ThemeError::Parse(e.to_string()))
    }

    /// Serializes the theme back to TOML (what "save theme" writes).
    pub fn to_toml(&self) -> Result<String, ThemeError> {
        toml::to_string(self).map_err(|e| ThemeError::Parse(e.to_string()))
    }

    /// Validates the semantic token contract; see module docs.
    pub fn validate(&self) -> ThemeValidation {
        let mut errors = Vec::new();
        if self.name.trim().is_empty() {
            errors.push("theme name must not be empty".to_owned());
        }
        for (name, hex) in self.color.entries() {
            if !is_hex_color(hex) {
                errors.push(format!(
                    "color.{name} must be #RRGGBB or #RRGGBBAA hex (got {hex:?})"
                ));
            }
        }
        for (label, hex) in [
            (
                "glass.shadow_outer.color",
                self.glass.shadow_outer.color.as_str(),
            ),
            (
                "glass.shadow_inner.color",
                self.glass.shadow_inner.color.as_str(),
            ),
        ] {
            if !is_hex_color(hex) {
                errors.push(format!("{label} must be #RRGGBB hex (got {hex:?})"));
            }
        }
        if self.layout.window_width <= 0.0 || self.layout.window_height <= 0.0 {
            errors.push("layout.window_width and window_height must be > 0".to_owned());
        }
        if self.lint.grid <= 0.0 {
            errors.push("lint.grid must be > 0".to_owned());
        }
        if self.layout.spacing.is_empty() {
            errors.push("layout.spacing must not be empty".to_owned());
        } else if self.lint.grid > 0.0 {
            for spacing in &self.layout.spacing {
                if *spacing <= 0.0 || (*spacing % self.lint.grid).abs() > f32::EPSILON {
                    errors.push(format!(
                        "layout.spacing value {spacing} is not a positive multiple of lint.grid ({})",
                        self.lint.grid
                    ));
                }
            }
            for pair in self.layout.spacing.windows(2) {
                if pair[0] >= pair[1] {
                    errors.push("layout.spacing must be strictly increasing".to_owned());
                    break;
                }
            }
        }
        for (name, style) in [
            ("search_input", &self.type_.search_input),
            ("row_title", &self.type_.row_title),
            ("row_subtitle", &self.type_.row_subtitle),
            ("section_header", &self.type_.section_header),
            ("type_tag", &self.type_.type_tag),
        ] {
            if style.size <= 0.0 {
                errors.push(format!("type.{name}.size must be > 0 (got {})", style.size));
            }
            if self.color.by_name(&style.color).is_none() {
                errors.push(format!(
                    "type.{name} references unknown colour {:?}",
                    style.color
                ));
            }
        }
        if self.type_.family.trim().is_empty() {
            errors.push("type.family must not be empty".to_owned());
        }
        ThemeValidation { errors }
    }

    /// [`Self::validate`] as a `Result`, for "apply" paths.
    pub fn validate_or_err(&self) -> Result<(), ThemeError> {
        let validation = self.validate();
        if validation.is_valid() {
            Ok(())
        } else {
            Err(ThemeError::Invalid(validation.errors))
        }
    }

    /// Token diff between `self` (current) and `candidate`, in table order.
    /// This is what the editor's live preview highlights.
    pub fn diff(&self, candidate: &Theme) -> Vec<ThemeChange> {
        let mut changed = Vec::new();
        let mut push = |path: String, from: String, to: String| {
            if from != to {
                changed.push(ThemeChange { path, from, to });
            }
        };
        push("name".into(), self.name.clone(), candidate.name.clone());
        for ((name, from), (_, to)) in self
            .color
            .entries()
            .into_iter()
            .zip(candidate.color.entries())
        {
            if from != to {
                push(format!("color.{name}"), from.to_owned(), to.to_owned());
            }
        }
        let glass_pairs: [(&str, String, String); 5] = [
            (
                "glass.rim_fade_fraction",
                render_f32(self.glass.rim_fade_fraction),
                render_f32(candidate.glass.rim_fade_fraction),
            ),
            (
                "glass.sheen_angle_deg",
                render_f32(self.glass.sheen_angle_deg),
                render_f32(candidate.glass.sheen_angle_deg),
            ),
            (
                "glass.noise_opacity",
                render_f32(self.glass.noise_opacity),
                render_f32(candidate.glass.noise_opacity),
            ),
            (
                "glass.shadow_outer",
                format!(
                    "y={} blur={}",
                    self.glass.shadow_outer.y, self.glass.shadow_outer.blur
                ),
                format!(
                    "y={} blur={}",
                    candidate.glass.shadow_outer.y, candidate.glass.shadow_outer.blur
                ),
            ),
            (
                "glass.shadow_inner",
                format!(
                    "y={} blur={}",
                    self.glass.shadow_inner.y, self.glass.shadow_inner.blur
                ),
                format!(
                    "y={} blur={}",
                    candidate.glass.shadow_inner.y, candidate.glass.shadow_inner.blur
                ),
            ),
        ];
        for (path, from, to) in glass_pairs {
            push(path.into(), from, to);
        }
        for (field, from, to) in [
            (
                "type.family",
                self.type_.family.clone(),
                candidate.type_.family.clone(),
            ),
            (
                "type.family_fallback",
                self.type_.family_fallback.clone(),
                candidate.type_.family_fallback.clone(),
            ),
            (
                "type.family_mono",
                self.type_.family_mono.clone(),
                candidate.type_.family_mono.clone(),
            ),
            (
                "type.placeholder",
                self.type_.placeholder.clone(),
                candidate.type_.placeholder.clone(),
            ),
        ] {
            push(field.into(), from, to);
        }
        for (name, from, to) in [
            (
                "search_input",
                &self.type_.search_input,
                &candidate.type_.search_input,
            ),
            (
                "row_title",
                &self.type_.row_title,
                &candidate.type_.row_title,
            ),
            (
                "row_subtitle",
                &self.type_.row_subtitle,
                &candidate.type_.row_subtitle,
            ),
            (
                "section_header",
                &self.type_.section_header,
                &candidate.type_.section_header,
            ),
            ("type_tag", &self.type_.type_tag, &candidate.type_.type_tag),
        ] {
            let (from_str, to_str) = (
                format!("{}pt w{} {}", from.size, from.weight, from.color),
                format!("{}pt w{} {}", to.size, to.weight, to.color),
            );
            push(format!("type.{name}"), from_str, to_str);
        }
        for (field, from, to) in [
            (
                "layout.window_width",
                self.layout.window_width,
                candidate.layout.window_width,
            ),
            (
                "layout.window_height",
                self.layout.window_height,
                candidate.layout.window_height,
            ),
            (
                "layout.compact_height",
                self.layout.compact_height,
                candidate.layout.compact_height,
            ),
            (
                "layout.favorites_strip",
                self.layout.favorites_strip,
                candidate.layout.favorites_strip,
            ),
            (
                "layout.window_radius",
                self.layout.window_radius,
                candidate.layout.window_radius,
            ),
            (
                "layout.search_bar_height",
                self.layout.search_bar_height,
                candidate.layout.search_bar_height,
            ),
            (
                "layout.logo_size",
                self.layout.logo_size,
                candidate.layout.logo_size,
            ),
            (
                "layout.row_height",
                self.layout.row_height,
                candidate.layout.row_height,
            ),
            (
                "layout.row_icon",
                self.layout.row_icon,
                candidate.layout.row_icon,
            ),
            (
                "layout.row_radius",
                self.layout.row_radius,
                candidate.layout.row_radius,
            ),
            (
                "layout.footer_height",
                self.layout.footer_height,
                candidate.layout.footer_height,
            ),
            (
                "layout.min_hit_target",
                self.layout.min_hit_target,
                candidate.layout.min_hit_target,
            ),
            (
                "layout.top_offset_fraction",
                self.layout.top_offset_fraction,
                candidate.layout.top_offset_fraction,
            ),
        ] {
            push(field.into(), render_f32(from), render_f32(to));
        }
        push(
            "layout.spacing".into(),
            self.layout
                .spacing
                .iter()
                .map(|v| render_f32(*v))
                .collect::<Vec<_>>()
                .join(","),
            candidate
                .layout
                .spacing
                .iter()
                .map(|v| render_f32(*v))
                .collect::<Vec<_>>()
                .join(","),
        );
        for (field, from, to) in [
            (
                "motion.open_ms",
                self.motion.open_ms,
                candidate.motion.open_ms,
            ),
            (
                "motion.close_ms",
                self.motion.close_ms,
                candidate.motion.close_ms,
            ),
            (
                "motion.compact_expand_ms",
                self.motion.compact_expand_ms,
                candidate.motion.compact_expand_ms,
            ),
            (
                "motion.list_fade_delay_ms",
                self.motion.list_fade_delay_ms,
                candidate.motion.list_fade_delay_ms,
            ),
            (
                "motion.rim_sweep_ms",
                self.motion.rim_sweep_ms,
                candidate.motion.rim_sweep_ms,
            ),
        ] {
            push(field.into(), from.to_string(), to.to_string());
        }
        push(
            "motion.open_scale_from".into(),
            render_f32(self.motion.open_scale_from),
            render_f32(candidate.motion.open_scale_from),
        );
        push(
            "motion.rim_sweep_opacity".into(),
            render_f32(self.motion.rim_sweep_opacity),
            render_f32(candidate.motion.rim_sweep_opacity),
        );
        push(
            "motion.selection_spring".into(),
            format!(
                "stiffness={} damping={}",
                self.motion.selection_spring.stiffness, self.motion.selection_spring.damping
            ),
            format!(
                "stiffness={} damping={}",
                candidate.motion.selection_spring.stiffness,
                candidate.motion.selection_spring.damping
            ),
        );
        for (field, from, to) in [
            (
                "lint.min_contrast_text",
                self.lint.min_contrast_text,
                candidate.lint.min_contrast_text,
            ),
            (
                "lint.min_contrast_icon",
                self.lint.min_contrast_icon,
                candidate.lint.min_contrast_icon,
            ),
            ("lint.grid", self.lint.grid, candidate.lint.grid),
        ] {
            push(field.into(), render_f32(from), render_f32(to));
        }
        changed
    }

    /// Live-preview state for editing `candidate` against `self`.
    pub fn preview(&self, candidate: &Theme) -> ThemePreview {
        ThemePreview {
            changed: self.diff(candidate),
            validation: candidate.validate(),
        }
    }

    /// The same theme with `name` cleared, for comparing token content.
    #[cfg(test)]
    fn tokens_only(&self) -> Theme {
        Theme {
            name: String::new(),
            ..self.clone()
        }
    }

    /// All shipped themes, in display order.
    pub fn builtins() -> [Theme; 4] {
        [
            Self::zug_night(),
            Self::glacier(),
            Self::black_ice(),
            Self::firn(),
        ]
    }

    /// Names of the shipped themes (`"Zug Night"`, `"Glacier"`,
    /// `"Black Ice"`, `"Firn"`).
    pub fn builtin_names() -> [&'static str; 4] {
        ["Zug Night", "Glacier", "Black Ice", "Firn"]
    }

    /// A shipped theme by name (case-insensitive).
    pub fn builtin(name: &str) -> Option<Theme> {
        let needle = name.trim();
        Self::builtins()
            .into_iter()
            .find(|theme| theme.name.eq_ignore_ascii_case(needle))
    }

    /// `'Zug Night'` — the default theme, token-for-token
    /// `docs/spec/design-tokens.toml` (see module docs and the
    /// `zug_night_matches_repo_token_file` test).
    pub fn zug_night() -> Self {
        Self::from_toml_str(NIGHT_TOML)
    }

    /// `'Glacier'` — lighter glass and a brighter accent over the same
    /// navy-black window.
    pub fn glacier() -> Self {
        Self::from_toml_str(GLACIER_TOML)
    }

    /// `'Black Ice'` — near-black window, icy-white text, steel accent.
    pub fn black_ice() -> Self {
        Self::from_toml_str(BLACK_ICE_TOML)
    }

    /// `'Firn'` — the light theme: pale window, dark text, same accent.
    pub fn firn() -> Self {
        Self::from_toml_str(FIRN_TOML)
    }

    fn from_toml_str(text: &str) -> Self {
        Self::parse(text).expect("shipped theme TOML must parse")
    }
}

// Shipped themes. `ZUG-NIGHT`'s token values are verbatim from
// docs/spec/design-tokens.toml (the repo file adds only comments and the
// top-level `name` here); the others change colours only, keeping layout,
// motion, and lint identical so only the look differs.

const NIGHT_TOML: &str = r##"
name = "Zug Night"

[color]
window_tint = "#101522B8"
window_tint_compact = "#101522D9"
glass_border = "#FFFFFF1C"
glass_rim_top = "#FFFFFF22"
glass_sheen = "#4C8DFF0C"
accent = "#4C8DFF"
accent_strong = "#2F6BFF"
accent_soft = "#4C8DFF2E"
row_hover = "#FFFFFF0E"
text_primary = "#F1F5FC"
text_secondary = "#A3AFC4"
text_tertiary = "#7E8AA0"
divider = "#FFFFFF18"
kbd_bg = "#FFFFFF18"
kbd_border = "#FFFFFF14"
tag_bg = "#4C8DFF29"
tag_text = "#8FB5FF"
danger = "#FF5C6C"
success = "#3DDC97"
warning = "#FFB547"

[glass]
rim_fade_fraction = 0.18
sheen_angle_deg = 135
noise_opacity = 0.02
shadow_outer = { y = 24, blur = 64, color = "#0000008C" }
shadow_inner = { y = 2, blur = 8, color = "#00000059" }

[type]
family = "Segoe UI Variable Text"
family_fallback = "Segoe UI"
family_mono = "Cascadia Code"
search_input = { size = 18, weight = 400, color = "text_primary" }
row_title = { size = 14, weight = 600, color = "text_primary" }
row_subtitle = { size = 13, weight = 400, color = "text_secondary" }
section_header = { size = 12, weight = 600, color = "text_tertiary" }
type_tag = { size = 12.5, weight = 400, color = "text_tertiary" }
placeholder = "Search for apps and commands…"

[layout]
window_width = 750
window_height = 474
compact_height = 64
favorites_strip = 44
window_radius = 12
search_bar_height = 56
logo_size = 20
row_height = 40
row_icon = 20
row_radius = 8
footer_height = 40
spacing = [4, 8, 12, 16, 24]
min_hit_target = 24
top_offset_fraction = 0.22

[motion]
open_ms = 110
open_scale_from = 0.98
close_ms = 80
compact_expand_ms = 180
list_fade_delay_ms = 60
selection_spring = { stiffness = 500, damping = 40 }
rim_sweep_ms = 450
rim_sweep_opacity = 0.06

[lint]
min_contrast_text = 4.5
min_contrast_icon = 3.0
grid = 4
"##;

const GLACIER_TOML: &str = r##"
name = "Glacier"

[color]
window_tint = "#0A1830B8"
window_tint_compact = "#0A1830CC"
glass_border = "#9CC3FF33"
glass_rim_top = "#CBE1FF40"
glass_sheen = "#7FB0FF22"
accent = "#6FB4FF"
accent_strong = "#4C90FF"
accent_soft = "#6FB4FF2E"
row_hover = "#FFFFFF14"
text_primary = "#F2F7FF"
text_secondary = "#AEC6E8"
text_tertiary = "#7E96B8"
divider = "#FFFFFF1A"
kbd_bg = "#FFFFFF14"
kbd_border = "#FFFFFF26"
tag_bg = "#6FB4FF29"
tag_text = "#A8D0FF"
danger = "#FF6B7A"
success = "#46E5A6"
warning = "#FFC060"

[glass]
rim_fade_fraction = 0.40
sheen_angle_deg = 135
noise_opacity = 0.02
shadow_outer = { y = 24, blur = 64, color = "#0000008C" }
shadow_inner = { y = 2, blur = 8, color = "#00000059" }

[type]
family = "Segoe UI Variable Text"
family_fallback = "Segoe UI"
family_mono = "Cascadia Code"
search_input = { size = 18, weight = 400, color = "text_primary" }
row_title = { size = 14, weight = 600, color = "text_primary" }
row_subtitle = { size = 13, weight = 400, color = "text_secondary" }
section_header = { size = 12, weight = 600, color = "text_tertiary" }
type_tag = { size = 12.5, weight = 400, color = "text_tertiary" }
placeholder = "Search for apps and commands…"

[layout]
window_width = 750
window_height = 474
compact_height = 64
favorites_strip = 44
window_radius = 12
search_bar_height = 56
logo_size = 20
row_height = 40
row_icon = 20
row_radius = 8
footer_height = 40
spacing = [4, 8, 12, 16, 24]
min_hit_target = 24
top_offset_fraction = 0.22

[motion]
open_ms = 110
open_scale_from = 0.98
close_ms = 80
compact_expand_ms = 180
list_fade_delay_ms = 60
selection_spring = { stiffness = 500, damping = 40 }
rim_sweep_ms = 450
rim_sweep_opacity = 0.06

[lint]
min_contrast_text = 4.5
min_contrast_icon = 3.0
grid = 4
"##;

const BLACK_ICE_TOML: &str = r##"
name = "Black Ice"

[color]
window_tint = "#00000DCC"
window_tint_compact = "#00000DD9"
glass_border = "#FFFFFF1F"
glass_rim_top = "#EAF4FF2E"
glass_sheen = "#FFFFFF12"
accent = "#7FB4FF"
accent_strong = "#5A8CFF"
accent_soft = "#7FB4FF26"
row_hover = "#FFFFFF0A"
text_primary = "#FFFFFF"
text_secondary = "#C7D2E4"
text_tertiary = "#8A99B3"
divider = "#FFFFFF0F"
kbd_bg = "#FFFFFF0A"
kbd_border = "#FFFFFF17"
tag_bg = "#7FB4FF26"
tag_text = "#A8D0FF"
danger = "#FF5C6C"
success = "#3DDC97"
warning = "#FFB547"

[glass]
rim_fade_fraction = 0.40
sheen_angle_deg = 135
noise_opacity = 0.02
shadow_outer = { y = 24, blur = 64, color = "#0000008C" }
shadow_inner = { y = 2, blur = 8, color = "#00000059" }

[type]
family = "Segoe UI Variable Text"
family_fallback = "Segoe UI"
family_mono = "Cascadia Code"
search_input = { size = 18, weight = 400, color = "text_primary" }
row_title = { size = 14, weight = 600, color = "text_primary" }
row_subtitle = { size = 13, weight = 400, color = "text_secondary" }
section_header = { size = 12, weight = 600, color = "text_tertiary" }
type_tag = { size = 12.5, weight = 400, color = "text_tertiary" }
placeholder = "Search for apps and commands…"

[layout]
window_width = 750
window_height = 474
compact_height = 64
favorites_strip = 44
window_radius = 12
search_bar_height = 56
logo_size = 20
row_height = 40
row_icon = 20
row_radius = 8
footer_height = 40
spacing = [4, 8, 12, 16, 24]
min_hit_target = 24
top_offset_fraction = 0.22

[motion]
open_ms = 110
open_scale_from = 0.98
close_ms = 80
compact_expand_ms = 180
list_fade_delay_ms = 60
selection_spring = { stiffness = 500, damping = 40 }
rim_sweep_ms = 450
rim_sweep_opacity = 0.06

[lint]
min_contrast_text = 4.5
min_contrast_icon = 3.0
grid = 4
"##;

const FIRN_TOML: &str = r##"
name = "Firn"

[color]
window_tint = "#F4F7FBD9"
window_tint_compact = "#F4F7FBE6"
glass_border = "#1A2B4C1F"
glass_rim_top = "#FFFFFF66"
glass_sheen = "#D6E4FF40"
accent = "#2F6BFF"
accent_strong = "#1E4FD6"
accent_soft = "#2F6BFF22"
row_hover = "#1A2B4C0A"
text_primary = "#141E33"
text_secondary = "#46536B"
text_tertiary = "#6B7891"
divider = "#1A2B4C14"
kbd_bg = "#1A2B4C0D"
kbd_border = "#1A2B4C1F"
tag_bg = "#2F6BFF1F"
tag_text = "#1E4FD6"
danger = "#D93647"
success = "#0E9F6E"
warning = "#B97A0F"

[glass]
rim_fade_fraction = 0.40
sheen_angle_deg = 135
noise_opacity = 0.02
shadow_outer = { y = 24, blur = 64, color = "#141E3340" }
shadow_inner = { y = 2, blur = 8, color = "#141E3314" }

[type]
family = "Segoe UI Variable Text"
family_fallback = "Segoe UI"
family_mono = "Cascadia Code"
search_input = { size = 18, weight = 400, color = "text_primary" }
row_title = { size = 14, weight = 600, color = "text_primary" }
row_subtitle = { size = 13, weight = 400, color = "text_secondary" }
section_header = { size = 12, weight = 600, color = "text_tertiary" }
type_tag = { size = 12.5, weight = 400, color = "text_tertiary" }
placeholder = "Search for apps and commands…"

[layout]
window_width = 750
window_height = 474
compact_height = 64
favorites_strip = 44
window_radius = 12
search_bar_height = 56
logo_size = 20
row_height = 40
row_icon = 20
row_radius = 8
footer_height = 40
spacing = [4, 8, 12, 16, 24]
min_hit_target = 24
top_offset_fraction = 0.22

[motion]
open_ms = 110
open_scale_from = 0.98
close_ms = 80
compact_expand_ms = 180
list_fade_delay_ms = 60
selection_spring = { stiffness = 500, damping = 40 }
rim_sweep_ms = 450
rim_sweep_opacity = 0.06

[lint]
min_contrast_text = 4.5
min_contrast_icon = 3.0
grid = 4
"##;

#[cfg(test)]
mod tests {
    use super::*;

    /// The repo file every other built-in must stay consistent with.
    const REPO_TOKENS: &str = include_str!("../../../docs/spec/design-tokens.toml");

    #[test]
    fn zug_night_matches_repo_token_file() {
        let repo = Theme::parse(REPO_TOKENS).expect("repo token file parses");
        assert_eq!(
            repo.tokens_only(),
            Theme::zug_night().tokens_only(),
            "Zug Night tokens must be verbatim design-tokens.toml"
        );
        assert_eq!(Theme::zug_night().name, "Zug Night");
    }

    #[test]
    fn all_four_builtins_validate_and_round_trip() {
        for name in Theme::builtin_names() {
            let theme = Theme::builtin(name).expect("built-in exists");
            assert_eq!(theme.name, name, "built-in lookup returns the named theme");
            let validation = theme.validate();
            assert!(
                validation.is_valid(),
                "{name} must validate: {:?}",
                validation.errors
            );
            let rendered = theme.to_toml().expect("built-in serializes");
            let reparsed = Theme::parse(&rendered).expect("round-trip parses");
            assert_eq!(reparsed, theme, "{name} TOML round-trips exactly");
        }
        assert!(
            Theme::builtin("zug night").is_some(),
            "lookup is case-insensitive"
        );
        assert!(Theme::builtin("No Such Theme").is_none());
        assert_eq!(Theme::builtin_names().len(), 4);
    }

    #[test]
    fn validation_catches_bad_tokens() {
        let mut theme = Theme::zug_night();
        theme.layout.spacing = vec![4.0, 7.0, 8.0];
        theme.color.accent = "not-a-color".to_owned();
        theme.type_.row_title.color = "mystery".to_owned();
        let validation = theme.validate();
        assert!(!validation.is_valid());
        assert!(
            validation.errors.iter().any(|e| e.contains("spacing")),
            "{:?}",
            validation.errors
        );
        assert!(
            validation.errors.iter().any(|e| e.contains("accent")),
            "{:?}",
            validation.errors
        );
        assert!(
            validation.errors.iter().any(|e| e.contains("row_title")),
            "{:?}",
            validation.errors
        );
        assert!(theme.validate_or_err().is_err());
        assert!(Theme::parse("name = [unclosed").is_err());
    }

    #[test]
    fn preview_diff_lists_only_changed_tokens() {
        let current = Theme::zug_night();
        let mut candidate = Theme::glacier();
        candidate.name = "Glacier".to_owned();
        let preview = current.preview(&candidate);
        assert!(preview.validation.is_valid());
        assert!(!current.diff(&candidate).is_empty());
        assert!(
            preview.changed.iter().any(|c| c.path == "color.accent"),
            "accent change is listed: {:?}",
            preview.changed
        );
        assert!(
            !preview
                .changed
                .iter()
                .any(|c| c.path == "layout.row_height"),
            "unchanged layout stays out of the diff: {:?}",
            preview.changed
        );
        // Identical themes: empty diff, still valid.
        let same = current.preview(&current.clone());
        assert!(same.changed.is_empty());
        assert!(same.validation.is_valid());
    }

    #[test]
    fn themes_share_layout_and_motion() {
        let night = Theme::zug_night();
        for other in [Theme::glacier(), Theme::black_ice(), Theme::firn()] {
            assert_eq!(other.layout, night.layout, "{} layout", other.name);
            assert_eq!(other.motion, night.motion, "{} motion", other.name);
            assert_eq!(other.lint, night.lint, "{} lint", other.name);
            assert_eq!(other.type_, night.type_, "{} type", other.name);
        }
    }
}
