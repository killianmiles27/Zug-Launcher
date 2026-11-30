//! Themes & theme editor (DATA-04).
//!
//! A theme is a TOML document of design tokens in exactly the shape of
//! `docs/spec/design-tokens.toml` (`[color]`, `[color_light]`, `[color_dark]`,
//! `[studio_dark]`, `[glass]`, `[type]`, `[layout]`, `[radii]`, `[motion]`,
//! `[lint]`) plus a top-level `name`. The Settings UI theme editor (outside
//! this crate) builds and validates themes through this module:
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
//!   theme documents: `'Zug Night'` (the canonical one; token-for-token the
//!   values in `docs/spec/design-tokens.toml`, which now carries the Birch
//!   Paper (light) `[color]` table, the Moonlit Pine `[color_dark]` table and
//!   the shared radii), `'Glacier'`, `'Black Ice'`, and `'Firn'`. The
//!   in-app look is chosen with [`zug_ui::ThemeMode`](ThemeMode) — light is
//!   Birch Paper, dark is Moonlit Pine.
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
    /// The `[color]` table: the default (light, Birch Paper) palette.
    pub color: ColorTokens,
    /// The `[color_light]` table: Birch Paper roles the default table lacks.
    pub color_light: LightColorTokens,
    /// The `[color_dark]` table: Moonlit Pine.
    pub color_dark: DarkColorTokens,
    /// The `[studio_dark]` table: Moonlit Pine category accents.
    pub studio_dark: StudioDarkTokens,
    /// The `[glass]` table.
    pub glass: GlassTokens,
    /// The `[type]` table.
    #[serde(rename = "type")]
    pub type_: TypeTokens,
    /// The `[layout]` table.
    pub layout: LayoutTokens,
    /// The `[radii]` table: the four allowed corner radii.
    pub radii: RadiiTokens,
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

/// The `[color_light]` table: Birch Paper roles the default `[color]` table
/// does not carry. Values are `#RRGGBB` or `#RRGGBBAA` hex strings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightColorTokens {
    /// Settings sidebar, footer bar, secondary chrome.
    pub rail: String,
    /// Surface-2: hover wash, inset chips.
    pub surface: String,
    /// Settings cards, action panel, previews.
    pub card: String,
    /// Hovered primary button.
    pub accent_hover: String,
    /// Pressed primary button.
    pub accent_active: String,
    /// Focus rings, caret.
    pub accent_focus: String,
    /// Ink/icons on solid accent fills.
    pub accent_ink: String,
    /// 1 px border around a selected row.
    pub accent_border: String,
    /// Copper presence dot / warm highlight.
    pub presence: String,
    /// Footer bar background.
    pub footer_bg: String,
    /// Studio category: commands, docs, core actions.
    pub studio_doc: String,
    /// Studio category: presentations, media, display.
    pub studio_slides: String,
    /// Studio category: calculator, data, utilities.
    pub studio_sheet: String,
    /// Studio category: apps, files, window management.
    pub studio_design: String,
    /// Studio category: notes, snippets, clipboard.
    pub studio_whiteboard: String,
}

impl LightColorTokens {
    /// Every `(name, hex)` pair, in file order.
    pub fn entries(&self) -> [(&'static str, &str); 15] {
        [
            ("rail", self.rail.as_str()),
            ("surface", self.surface.as_str()),
            ("card", self.card.as_str()),
            ("accent_hover", self.accent_hover.as_str()),
            ("accent_active", self.accent_active.as_str()),
            ("accent_focus", self.accent_focus.as_str()),
            ("accent_ink", self.accent_ink.as_str()),
            ("accent_border", self.accent_border.as_str()),
            ("presence", self.presence.as_str()),
            ("footer_bg", self.footer_bg.as_str()),
            ("studio_doc", self.studio_doc.as_str()),
            ("studio_slides", self.studio_slides.as_str()),
            ("studio_sheet", self.studio_sheet.as_str()),
            ("studio_design", self.studio_design.as_str()),
            ("studio_whiteboard", self.studio_whiteboard.as_str()),
        ]
    }
}

/// The `[color_dark]` table: Moonlit Pine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DarkColorTokens {
    /// Window canvas (opaque).
    pub bg: String,
    /// Compact (bar-only) surface.
    pub compact_bg: String,
    /// Sidebar / footer / secondary chrome.
    pub rail: String,
    /// Surface-2: hover wash, inset wells.
    pub surface: String,
    /// Elevated cards and previews.
    pub card: String,
    /// Primary text.
    pub ink: String,
    /// Secondary text, descriptions, hints.
    pub muted: String,
    /// 1 px window rim and card borders.
    pub border: String,
    /// Horizontal rules.
    pub divider: String,
    /// Mint-emerald brand accent.
    pub accent: String,
    /// Solid primary-button fill and active toggles.
    pub accent_btn: String,
    /// Hovered primary button.
    pub accent_hover: String,
    /// Pressed primary button.
    pub accent_active: String,
    /// Focus rings and caret.
    pub accent_focus: String,
    /// High-contrast ink on mint surfaces.
    pub accent_ink: String,
    /// Selected row fill.
    pub accent_soft: String,
    /// 1 px selected-row border.
    pub accent_border: String,
    /// Lantern-amber presence / warm highlight.
    pub presence: String,
    /// Row hover wash.
    pub row_hover: String,
    /// Keycap background.
    pub kbd_bg: String,
    /// Keycap border.
    pub kbd_border: String,
    /// Tag chip background.
    pub tag_bg: String,
    /// Tag chip text.
    pub tag_text: String,
    /// Footer bar background.
    pub footer_bg: String,
    /// Danger state.
    pub danger: String,
    /// Success state.
    pub success: String,
    /// Warning state.
    pub warning: String,
}

impl DarkColorTokens {
    /// Every `(name, hex)` pair, in file order.
    pub fn entries(&self) -> [(&'static str, &str); 27] {
        [
            ("bg", self.bg.as_str()),
            ("compact_bg", self.compact_bg.as_str()),
            ("rail", self.rail.as_str()),
            ("surface", self.surface.as_str()),
            ("card", self.card.as_str()),
            ("ink", self.ink.as_str()),
            ("muted", self.muted.as_str()),
            ("border", self.border.as_str()),
            ("divider", self.divider.as_str()),
            ("accent", self.accent.as_str()),
            ("accent_btn", self.accent_btn.as_str()),
            ("accent_hover", self.accent_hover.as_str()),
            ("accent_active", self.accent_active.as_str()),
            ("accent_focus", self.accent_focus.as_str()),
            ("accent_ink", self.accent_ink.as_str()),
            ("accent_soft", self.accent_soft.as_str()),
            ("accent_border", self.accent_border.as_str()),
            ("presence", self.presence.as_str()),
            ("row_hover", self.row_hover.as_str()),
            ("kbd_bg", self.kbd_bg.as_str()),
            ("kbd_border", self.kbd_border.as_str()),
            ("tag_bg", self.tag_bg.as_str()),
            ("tag_text", self.tag_text.as_str()),
            ("footer_bg", self.footer_bg.as_str()),
            ("danger", self.danger.as_str()),
            ("success", self.success.as_str()),
            ("warning", self.warning.as_str()),
        ]
    }
}

/// The `[studio_dark]` table: Moonlit Pine category accents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioDarkTokens {
    /// Commands, docs, core actions.
    pub doc: String,
    /// Presentations, media, display.
    pub slides: String,
    /// Calculator, data, utilities.
    pub sheet: String,
    /// Apps, files, window management.
    pub design: String,
    /// Notes, snippets, clipboard.
    pub whiteboard: String,
}

impl StudioDarkTokens {
    /// Every `(name, hex)` pair, in file order.
    pub fn entries(&self) -> [(&'static str, &str); 5] {
        [
            ("doc", self.doc.as_str()),
            ("slides", self.slides.as_str()),
            ("sheet", self.sheet.as_str()),
            ("design", self.design.as_str()),
            ("whiteboard", self.whiteboard.as_str()),
        ]
    }
}

/// The `[radii]` table: the four corner radii the design system allows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadiiTokens {
    /// Inputs, buttons, keycaps, chips, icon tiles.
    pub control: f32,
    /// Settings cards, list rows, preview panes.
    pub card: f32,
    /// Outer window, popovers, modals.
    pub modal: f32,
    /// Toggles, status dots, presence pills.
    pub pill: f32,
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
    /// Backdrop blur in logical px. Always `0.0` (DESIGN.md: no blur).
    #[serde(default)]
    pub blur_px: f32,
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
    /// Editorial serif family (page titles, prose, calculator answers).
    #[serde(default)]
    pub family_serif: String,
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
        for (name, hex) in self.color_light.entries() {
            if !is_hex_color(hex) {
                errors.push(format!(
                    "color_light.{name} must be #RRGGBB or #RRGGBBAA hex (got {hex:?})"
                ));
            }
        }
        for (name, hex) in self.color_dark.entries() {
            if !is_hex_color(hex) {
                errors.push(format!(
                    "color_dark.{name} must be #RRGGBB or #RRGGBBAA hex (got {hex:?})"
                ));
            }
        }
        for (name, hex) in self.studio_dark.entries() {
            if !is_hex_color(hex) {
                errors.push(format!(
                    "studio_dark.{name} must be #RRGGBB or #RRGGBBAA hex (got {hex:?})"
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
        for (name, value) in [
            ("control", self.radii.control),
            ("card", self.radii.card),
            ("modal", self.radii.modal),
            ("pill", self.radii.pill),
        ] {
            if value < 0.0 {
                errors.push(format!("radii.{name} must be >= 0 (got {value})"));
            }
        }
        if self.radii.control > self.radii.card || self.radii.card > self.radii.modal {
            errors.push(format!(
                "radii must grow control ({}) <= card ({}) <= modal ({})",
                self.radii.control, self.radii.card, self.radii.modal
            ));
        }
        if (self.layout.window_radius - self.radii.modal).abs() > f32::EPSILON {
            errors.push(format!(
                "layout.window_radius ({}) must equal radii.modal ({})",
                self.layout.window_radius, self.radii.modal
            ));
        }
        if (self.layout.row_radius - self.radii.card).abs() > f32::EPSILON {
            errors.push(format!(
                "layout.row_radius ({}) must equal radii.card ({})",
                self.layout.row_radius, self.radii.card
            ));
        }
        // DESIGN.md: solid surfaces, `backdrop = none`. A non-zero blur is a
        // look change, not a tweak, so it has to come with a design decision.
        if self.glass.blur_px != 0.0 {
            errors.push(format!(
                "glass.blur_px must be 0 (got {}); DESIGN.md forbids backdrop blur",
                self.glass.blur_px
            ));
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
        if self.type_.family_serif.trim().is_empty() {
            errors.push("type.family_serif must not be empty".to_owned());
        }
        if self.type_.family_mono.trim().is_empty() {
            errors.push("type.family_mono must not be empty".to_owned());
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
        for ((name, from), (_, to)) in self
            .color_light
            .entries()
            .into_iter()
            .zip(candidate.color_light.entries())
        {
            if from != to {
                push(
                    format!("color_light.{name}"),
                    from.to_owned(),
                    to.to_owned(),
                );
            }
        }
        for ((name, from), (_, to)) in self
            .color_dark
            .entries()
            .into_iter()
            .zip(candidate.color_dark.entries())
        {
            if from != to {
                push(format!("color_dark.{name}"), from.to_owned(), to.to_owned());
            }
        }
        for ((name, from), (_, to)) in self
            .studio_dark
            .entries()
            .into_iter()
            .zip(candidate.studio_dark.entries())
        {
            if from != to {
                push(
                    format!("studio_dark.{name}"),
                    from.to_owned(),
                    to.to_owned(),
                );
            }
        }
        let glass_pairs: [(&str, String, String); 6] = [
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
                "glass.blur_px",
                render_f32(self.glass.blur_px),
                render_f32(candidate.glass.blur_px),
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
                "type.family_serif",
                self.type_.family_serif.clone(),
                candidate.type_.family_serif.clone(),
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
            ("radii.control", self.radii.control, candidate.radii.control),
            ("radii.card", self.radii.card, candidate.radii.card),
            ("radii.modal", self.radii.modal, candidate.radii.modal),
            ("radii.pill", self.radii.pill, candidate.radii.pill),
        ] {
            push(field.into(), render_f32(from), render_f32(to));
        }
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

    /// `'Zug Night'` — the canonical shipped document: token-for-token
    /// `docs/spec/design-tokens.toml` (see module docs and the
    /// `zug_night_matches_repo_token_file` test). Its `[color]` table is the
    /// Birch Paper (light) default; Moonlit Pine travels beside it in
    /// `[color_dark]`, exactly like the repo file.
    pub fn zug_night() -> Self {
        Self::shipped("Zug Night", NIGHT_COLOR)
    }

    /// `'Glacier'` — cooler paper and a steel-blue accent.
    pub fn glacier() -> Self {
        Self::shipped("Glacier", GLACIER_COLOR)
    }

    /// `'Black Ice'` — near-black canvas, icy text, steel accent.
    pub fn black_ice() -> Self {
        Self::shipped("Black Ice", BLACK_ICE_COLOR)
    }

    /// `'Firn'` — the light theme: pale window, dark text, glacier accent.
    pub fn firn() -> Self {
        Self::shipped("Firn", FIRN_COLOR)
    }

    fn from_toml_str(text: &str) -> Self {
        Self::parse(text).expect("shipped theme TOML must parse")
    }

    /// Builds a shipped theme from its `[color]` table. Every other table is
    /// shared, so the four documents differ by look only.
    fn shipped(name: &str, color: &str) -> Self {
        Self::from_toml_str(&format!("name = \"{name}\"\n{color}\n{SHARED_TABLES}"))
    }
}

// Shipped theme documents. `'Zug Night'`'s token values are verbatim from
// docs/spec/design-tokens.toml (the repo file adds only comments and the
// top-level `name` here); the others change the `[color]` palette only,
// keeping every other table identical so only the look differs.

/// `'Zug Night'` `[color]` — Birch Paper, the repo default.
const NIGHT_COLOR: &str = r##"
[color]
window_tint = "#F5F7F3FF"
window_tint_compact = "#FFFFFFFF"
glass_border = "#D5DFD5FF"
glass_rim_top = "#D5DFD5FF"
glass_sheen = "#00000000"
accent = "#236F58FF"
accent_strong = "#1B5946FF"
accent_soft = "#236F581A"
row_hover = "#EDF2ECFF"
text_primary = "#18211EFF"
text_secondary = "#5E7169FF"
text_tertiary = "#5E7169FF"
divider = "#D5DFD5FF"
kbd_bg = "#E3EBE3FF"
kbd_border = "#C9D6C9FF"
tag_bg = "#E9EFE9FF"
tag_text = "#236F58FF"
danger = "#C43232FF"
success = "#1E7A4CFF"
warning = "#B86622FF"
"##;

/// `'Glacier'` `[color]` — cool paper, steel-blue accent.
const GLACIER_COLOR: &str = r##"
[color]
window_tint = "#F3F6FAFF"
window_tint_compact = "#FFFFFFFF"
glass_border = "#D3DCE8FF"
glass_rim_top = "#D3DCE8FF"
glass_sheen = "#00000000"
accent = "#2F6BFF"
accent_strong = "#1E4FD6"
accent_soft = "#2F6BFF1A"
row_hover = "#EAF0F8FF"
text_primary = "#141E33FF"
text_secondary = "#4D5B73FF"
text_tertiary = "#4D5B73FF"
divider = "#D3DCE8FF"
kbd_bg = "#E5EDF8FF"
kbd_border = "#C8D6E8FF"
tag_bg = "#E9EFF9FF"
tag_text = "#2F6BFFFF"
danger = "#C43232FF"
success = "#1E7A4CFF"
warning = "#B86622FF"
"##;

/// `'Black Ice'` `[color]` — near-black canvas, icy text, steel accent.
const BLACK_ICE_COLOR: &str = r##"
[color]
window_tint = "#0F1215FF"
window_tint_compact = "#161A1EFF"
glass_border = "#2A3138FF"
glass_rim_top = "#2A3138FF"
glass_sheen = "#00000000"
accent = "#7FB4FFFF"
accent_strong = "#5A8CFFFF"
accent_soft = "#7FB4FF26"
row_hover = "#1B2126FF"
text_primary = "#F2F6FAFF"
text_secondary = "#A7B4C2FF"
text_tertiary = "#A7B4C2FF"
divider = "#2A3138FF"
kbd_bg = "#1A1F24FF"
kbd_border = "#2E363EFF"
tag_bg = "#1B2126FF"
tag_text = "#8FBFFFFF"
danger = "#FF5C6CFF"
success = "#3DDC97FF"
warning = "#FFB547FF"
"##;

/// `'Firn'` `[color]` — pale window, dark text, glacier accent.
const FIRN_COLOR: &str = r##"
[color]
window_tint = "#F4F7FBFF"
window_tint_compact = "#FFFFFFFF"
glass_border = "#D6E0ECFF"
glass_rim_top = "#D6E0ECFF"
glass_sheen = "#00000000"
accent = "#2F6BFFFF"
accent_strong = "#1E4FD6FF"
accent_soft = "#2F6BFF1A"
row_hover = "#EDF2FAFF"
text_primary = "#141E33FF"
text_secondary = "#4A5870FF"
text_tertiary = "#4A5870FF"
divider = "#D6E0ECFF"
kbd_bg = "#EAF0F8FF"
kbd_border = "#CDD9E8FF"
tag_bg = "#EDF2FAFF"
tag_text = "#1E4FD6FF"
danger = "#D93647FF"
success = "#0E9F6EFF"
warning = "#B97A0FFF"
"##;

/// Tables every shipped theme shares verbatim: the two palette companions,
/// studio accents, radii, glass, type, layout, motion and lint.
const SHARED_TABLES: &str = r##"
[color_light]
rail = "#E9EFE9FF"
surface = "#EDF2ECFF"
card = "#FFFFFFFF"
accent_hover = "#1B5946FF"
accent_active = "#144738FF"
accent_focus = "#2A8C6EFF"
accent_ink = "#FFFFFFFF"
accent_border = "#236F5840"
presence = "#D4843EFF"
footer_bg = "#E9EFE9FF"
studio_doc = "#236F58FF"
studio_slides = "#B86622FF"
studio_sheet = "#2F7D4AFF"
studio_design = "#495E8AFF"
studio_whiteboard = "#6E5B43FF"

[color_dark]
bg = "#0B1110FF"
compact_bg = "#0F1614FF"
rail = "#0F1614FF"
surface = "#141F1CFF"
card = "#141F1CFF"
ink = "#ECF3F0FF"
muted = "#7D948BFF"
border = "#1E2E2AFF"
divider = "#1E2E2AFF"
accent = "#4CC9A0FF"
accent_btn = "#2F9675FF"
accent_hover = "#37A983FF"
accent_active = "#287F63FF"
accent_focus = "#4CC9A0FF"
accent_ink = "#071410FF"
accent_soft = "#4CC9A01F"
accent_border = "#4CC9A045"
presence = "#E8A054FF"
row_hover = "#192723FF"
kbd_bg = "#192622FF"
kbd_border = "#283C36FF"
tag_bg = "#4CC9A01F"
tag_text = "#4CC9A0FF"
footer_bg = "#0F1614FF"
danger = "#F47878FF"
success = "#4CC9A0FF"
warning = "#E8A054FF"

[studio_dark]
doc = "#4CC9A0FF"
slides = "#E8A054FF"
sheet = "#67D48CFF"
design = "#8FA9E0FF"
whiteboard = "#C9B08AFF"

[radii]
control = 5
card = 8
modal = 10
pill = 999

[glass]
rim_fade_fraction = 0.0
sheen_angle_deg = 0.0
noise_opacity = 0.0
blur_px = 0.0
shadow_outer = { y = 24, blur = 64, color = "#0000008C" }
shadow_inner = { y = 2, blur = 8, color = "#00000059" }

[type]
family = "Archivo"
family_fallback = "Segoe UI"
family_serif = "Newsreader"
family_mono = "JetBrains Mono"
search_input = { size = 17, weight = 500, color = "text_primary" }
row_title = { size = 14, weight = 600, color = "text_primary" }
row_subtitle = { size = 12.5, weight = 400, color = "text_secondary" }
section_header = { size = 11.5, weight = 600, color = "text_tertiary" }
type_tag = { size = 12, weight = 400, color = "text_tertiary" }
placeholder = "Search for apps and commands…"

[layout]
window_width = 750
window_height = 474
compact_height = 64
favorites_strip = 44
window_radius = 10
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
            assert_eq!(other.radii, night.radii, "{} radii", other.name);
            assert_eq!(
                other.color_dark, night.color_dark,
                "{} dark palette",
                other.name
            );
        }
    }

    #[test]
    fn repo_token_file_carries_both_palettes_and_the_radii() {
        let repo = Theme::parse(REPO_TOKENS).expect("repo token file parses");
        // Birch Paper (light, default) and its companion roles.
        assert_eq!(repo.color.window_tint, "#F5F7F3FF");
        assert_eq!(repo.color.accent, "#236F58FF");
        assert_eq!(repo.color_light.rail, "#E9EFE9FF");
        assert_eq!(repo.color_light.card, "#FFFFFFFF");
        // Moonlit Pine and its category accents.
        assert_eq!(repo.color_dark.bg, "#0B1110FF");
        assert_eq!(repo.color_dark.card, "#141F1CFF");
        assert_eq!(repo.color_dark.accent, "#4CC9A0FF");
        assert_eq!(repo.studio_dark.doc, "#4CC9A0FF");
        // Radii, typography and the no-blur rule.
        assert_eq!(repo.radii.control, 5.0);
        assert_eq!(repo.radii.card, 8.0);
        assert_eq!(repo.radii.modal, 10.0);
        assert_eq!(repo.radii.pill, 999.0);
        assert_eq!(repo.layout.window_radius, repo.radii.modal);
        assert_eq!(repo.layout.row_radius, repo.radii.card);
        assert_eq!(repo.type_.family, "Archivo");
        assert_eq!(repo.type_.family_serif, "Newsreader");
        assert_eq!(repo.type_.family_mono, "JetBrains Mono");
        assert_eq!(repo.glass.blur_px, 0.0);
        // The repo file has no top-level `name` (it is the token source, not a
        // saved theme), so validation may report only that one problem.
        let errors = repo.validate().errors;
        assert!(
            errors.iter().all(|e| e.contains("theme name")),
            "token tables must validate: {errors:?}"
        );
    }

    #[test]
    fn validation_rejects_palette_radii_and_blur_drift() {
        let mut theme = Theme::zug_night();
        theme.color_dark.ink = "not-a-colour".to_owned();
        theme.radii.modal = 4.0;
        theme.glass.blur_px = 8.0;
        theme.type_.family_serif = String::new();
        let errors = theme.validate().errors;
        assert!(
            errors.iter().any(|e| e.contains("color_dark.ink")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("radii must grow")),
            "{errors:?}"
        );
        assert!(errors.iter().any(|e| e.contains("blur_px")), "{errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("family_serif")),
            "{errors:?}"
        );

        // The live-preview diff covers the new tables too.
        let mut candidate = Theme::glacier();
        candidate.radii.pill = 24.0;
        candidate.color_dark.ink = "#FFFFFF".to_owned();
        let changed = Theme::zug_night().diff(&candidate);
        assert!(
            changed.iter().any(|c| c.path == "radii.pill"),
            "{changed:?}"
        );
        assert!(
            changed.iter().any(|c| c.path == "color_dark.ink"),
            "{changed:?}"
        );
    }
}
