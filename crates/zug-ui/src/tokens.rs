use std::{fmt, sync::OnceLock};

use serde::Deserialize;

use crate::Rgba;

/// Error raised when the design-token file is malformed or violates the token
/// contract (unknown colour reference, spacing off the 4 px grid, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenError {
    message: String,
}

impl TokenError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TokenError {}

impl From<toml::de::Error> for TokenError {
    fn from(err: toml::de::Error) -> Self {
        Self::new(format!("invalid design tokens: {err}"))
    }
}

/// The typed form of `docs/spec/design-tokens.toml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tokens {
    pub color: ColorTokens,
    pub glass: GlassTokens,
    #[serde(rename = "type")]
    pub type_: TypeTokens,
    pub layout: LayoutTokens,
    pub motion: MotionTokens,
    pub lint: LintTokens,
}

impl Tokens {
    /// Parses the token file embedded in this crate.
    pub fn load() -> Result<Self, TokenError> {
        Self::parse(crate::DESIGN_TOKENS_TOML)
    }

    /// Parses any token document, then enforces the semantic rules that keep
    /// the UI lintable (colour references resolve, spacing sits on the grid).
    pub fn parse(raw: &str) -> Result<Self, TokenError> {
        let tokens: Self = toml::from_str(raw)?;
        tokens.validate()?;
        Ok(tokens)
    }

    /// Process-wide tokens, parsed once on first use.
    ///
    /// The token file is compiled into the binary, so a failure here is a build
    /// bug caught by the unit tests rather than a runtime condition.
    pub fn get() -> &'static Self {
        static TOKENS: OnceLock<Tokens> = OnceLock::new();
        TOKENS.get_or_init(|| {
            Self::load().unwrap_or_else(|err| panic!("embedded design tokens are invalid: {err}"))
        })
    }

    fn validate(&self) -> Result<(), TokenError> {
        if self.layout.window_width <= 0.0 || self.layout.window_height <= 0.0 {
            return Err(TokenError::new(
                "window_width and window_height must be > 0",
            ));
        }
        if self.lint.grid <= 0.0 {
            return Err(TokenError::new("lint.grid must be > 0"));
        }
        if self.layout.spacing.is_empty() {
            return Err(TokenError::new("layout.spacing must not be empty"));
        }
        for spacing in &self.layout.spacing {
            if *spacing <= 0.0 || (*spacing % self.lint.grid).abs() > f32::EPSILON {
                return Err(TokenError::new(format!(
                    "layout.spacing value {spacing} is not a positive multiple of lint.grid ({})",
                    self.lint.grid
                )));
            }
        }
        for pair in self.layout.spacing.windows(2) {
            if pair[0] >= pair[1] {
                return Err(TokenError::new(
                    "layout.spacing must be strictly increasing",
                ));
            }
        }

        for (name, style) in self.type_.styles() {
            if style.size <= 0.0 {
                return Err(TokenError::new(format!(
                    "type.{name}.size must be > 0 (got {})",
                    style.size
                )));
            }
            if style.resolve_color(&self.color).is_none() {
                return Err(TokenError::new(format!(
                    "type.{name} references unknown colour {:?}",
                    style.color
                )));
            }
        }

        Ok(())
    }
}

/// The `[color]` table. Every value is a validated `#RRGGBBAA` colour.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorTokens {
    pub window_tint: Rgba,
    pub window_tint_compact: Rgba,
    pub glass_border: Rgba,
    pub glass_rim_top: Rgba,
    pub glass_sheen: Rgba,
    pub accent: Rgba,
    pub accent_strong: Rgba,
    pub accent_soft: Rgba,
    pub row_hover: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_tertiary: Rgba,
    pub divider: Rgba,
    pub kbd_bg: Rgba,
    pub kbd_border: Rgba,
    pub tag_bg: Rgba,
    pub tag_text: Rgba,
    pub danger: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
}

impl ColorTokens {
    /// Resolves the name used by a `[type]` token such as `"text_primary"`.
    pub fn by_name(&self, name: &str) -> Option<Rgba> {
        Some(match name {
            "window_tint" => self.window_tint,
            "window_tint_compact" => self.window_tint_compact,
            "glass_border" => self.glass_border,
            "glass_rim_top" => self.glass_rim_top,
            "glass_sheen" => self.glass_sheen,
            "accent" => self.accent,
            "accent_strong" => self.accent_strong,
            "accent_soft" => self.accent_soft,
            "row_hover" => self.row_hover,
            "text_primary" => self.text_primary,
            "text_secondary" => self.text_secondary,
            "text_tertiary" => self.text_tertiary,
            "divider" => self.divider,
            "kbd_bg" => self.kbd_bg,
            "kbd_border" => self.kbd_border,
            "tag_bg" => self.tag_bg,
            "tag_text" => self.tag_text,
            "danger" => self.danger,
            "success" => self.success,
            "warning" => self.warning,
            _ => return None,
        })
    }
}

/// The `[glass]` table: rim/sheen/noise and the two shadows.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlassTokens {
    pub rim_fade_fraction: f32,
    pub sheen_angle_deg: f32,
    pub noise_opacity: f32,
    pub shadow_outer: ShadowTokens,
    pub shadow_inner: ShadowTokens,
}

/// One glass shadow. `y`/`blur` are logical px.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShadowTokens {
    pub y: f32,
    pub blur: f32,
    pub color: Rgba,
}

/// The `[type]` table. Colours are resolved lazily through
/// [`TypeStyle::resolve_color`] so a style cannot drift from the colour table.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeTokens {
    pub family: String,
    pub family_fallback: String,
    pub family_mono: String,
    pub search_input: TypeStyle,
    pub row_title: TypeStyle,
    pub row_subtitle: TypeStyle,
    pub section_header: TypeStyle,
    pub type_tag: TypeStyle,
    pub placeholder: String,
}

impl TypeTokens {
    /// Every named text style, for validation and ui-lint.
    pub fn styles(&self) -> [(&'static str, &TypeStyle); 5] {
        [
            ("search_input", &self.search_input),
            ("row_title", &self.row_title),
            ("row_subtitle", &self.row_subtitle),
            ("section_header", &self.section_header),
            ("type_tag", &self.type_tag),
        ]
    }
}

/// Size in logical px, weight as a CSS-style number and a colour-table key.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeStyle {
    pub size: f32,
    pub weight: u16,
    pub color: String,
}

impl TypeStyle {
    /// The colour this style names, or `None` if the reference is unknown.
    pub fn resolve_color(&self, colors: &ColorTokens) -> Option<Rgba> {
        colors.by_name(&self.color)
    }
}

/// The `[layout]` table. Sizes are logical px at 100% scale.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutTokens {
    pub window_width: f32,
    pub window_height: f32,
    pub compact_height: f32,
    pub favorites_strip: f32,
    pub window_radius: f32,
    pub search_bar_height: f32,
    pub logo_size: f32,
    pub row_height: f32,
    pub row_icon: f32,
    pub row_radius: f32,
    pub footer_height: f32,
    pub spacing: Vec<f32>,
    pub min_hit_target: f32,
    pub top_offset_fraction: f32,
}

/// The `[motion]` table. Durations are milliseconds.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionTokens {
    pub open_ms: u32,
    pub open_scale_from: f32,
    pub close_ms: u32,
    pub compact_expand_ms: u32,
    pub list_fade_delay_ms: u32,
    pub selection_spring: SpringTokens,
    pub rim_sweep_ms: u32,
    pub rim_sweep_opacity: f32,
}

/// Spring parameters handed to the selection animation.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringTokens {
    pub stiffness: f32,
    pub damping: f32,
}

/// The `[lint]` table, shared with `cargo xtask ui-lint`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LintTokens {
    pub min_contrast_text: f32,
    pub min_contrast_icon: f32,
    pub grid: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_the_repo_token_file() {
        let tokens = Tokens::load().expect("docs/spec/design-tokens.toml must parse");

        assert_eq!(tokens.layout.window_width, 750.0);
        assert_eq!(tokens.layout.window_height, 474.0);
        assert_eq!(tokens.layout.window_radius, 12.0);
        assert_eq!(tokens.layout.row_height, 40.0);
        assert_eq!(tokens.layout.spacing, vec![4.0, 8.0, 12.0, 16.0, 24.0]);
        assert_eq!(tokens.color.accent.to_hex(), 0x4C8D_FFFF);
        assert_eq!(tokens.color.window_tint.a, 0xB8);
        assert_eq!(tokens.type_.family, "Segoe UI Variable Text");
        assert_eq!(tokens.type_.row_title.size, 14.0);
        assert_eq!(tokens.type_.row_title.weight, 600);
        assert_eq!(tokens.motion.open_ms, 110);
        assert_eq!(tokens.lint.grid, 4.0);
    }

    #[test]
    fn type_tokens_resolve_to_colour_tokens() {
        let tokens = Tokens::load().expect("tokens parse");
        for (name, style) in tokens.type_.styles() {
            assert!(
                style.resolve_color(&tokens.color).is_some(),
                "type.{name} colour {:?} does not resolve",
                style.color
            );
        }
        assert_eq!(
            tokens.type_.row_title.resolve_color(&tokens.color),
            Some(tokens.color.text_primary)
        );
        assert_eq!(
            tokens.type_.row_subtitle.resolve_color(&tokens.color),
            Some(tokens.color.text_secondary)
        );
    }

    #[test]
    fn get_parses_once_and_is_stable() {
        let first = Tokens::get();
        let second = Tokens::get();
        assert!(std::ptr::eq(first, second));
        assert_eq!(first.color.accent, second.color.accent);
    }

    #[test]
    fn rejects_an_invalid_colour() {
        let raw = crate::DESIGN_TOKENS_TOML.replacen("\"#4C8DFF\"", "\"4C8DFF\"", 1);
        let err = Tokens::parse(&raw).expect_err("missing '#' must be rejected");
        assert!(err.to_string().contains("must start with '#'"), "{err}");
    }

    #[test]
    fn rejects_unknown_type_colour_reference() {
        let raw = crate::DESIGN_TOKENS_TOML.replacen(
            "color = \"text_secondary\"",
            "color = \"text_vapor\"",
            1,
        );
        let err = Tokens::parse(&raw).expect_err("unknown colour reference must be rejected");
        assert!(err.to_string().contains("text_vapor"), "{err}");
    }

    #[test]
    fn rejects_spacing_off_the_lint_grid() {
        let raw = crate::DESIGN_TOKENS_TOML.replacen(
            "spacing              = [4, 8, 12, 16, 24]",
            "spacing              = [4, 8, 10, 16, 24]",
            1,
        );
        let err = Tokens::parse(&raw).expect_err("off-grid spacing must be rejected");
        assert!(err.to_string().contains("lint.grid"), "{err}");
    }

    #[test]
    fn rejects_unknown_keys() {
        let raw = crate::DESIGN_TOKENS_TOML.replacen(
            "window_width         = 750",
            "window_width         = 750\nmystery_size         = 12",
            1,
        );
        let err = Tokens::parse(&raw).expect_err("unknown token keys must be rejected");
        assert!(err.to_string().contains("mystery_size"), "{err}");
    }
}
