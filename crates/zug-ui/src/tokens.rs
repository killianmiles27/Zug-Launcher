use std::{
    fmt,
    sync::{
        atomic::{AtomicU8, Ordering},
        Mutex, MutexGuard, OnceLock,
    },
};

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
    /// Default theme colours: Birch Paper (light).
    pub color: ColorTokens,
    /// Light-only roles that have no value in the default table.
    pub color_light: LightColorTokens,
    /// Moonlit Pine (dark) palette.
    pub color_dark: DarkColorTokens,
    /// Moonlit Pine category accents.
    pub studio_dark: StudioDarkTokens,
    pub glass: GlassTokens,
    #[serde(rename = "type")]
    pub type_: TypeTokens,
    pub layout: LayoutTokens,
    pub radii: RadiiTokens,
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

    /// Resolves every semantic colour for `mode`.
    ///
    /// This is the single source of concrete colours for views: call it with
    /// [`active_theme`] (or [`active_palette`]) instead of reading
    /// [`Tokens::color`] directly, so swapping themes repaints everything.
    pub fn palette(&self, mode: ThemeMode) -> ResolvedPalette {
        let color = &self.color;
        match mode {
            ThemeMode::Light => ResolvedPalette {
                mode,
                bg: color.window_tint,
                compact_bg: color.window_tint_compact,
                rail: self.color_light.rail,
                surface: self.color_light.surface,
                card: self.color_light.card,
                ink: color.text_primary,
                muted: color.text_secondary,
                border: color.glass_border,
                divider: color.divider,
                accent: color.accent,
                accent_btn: color.accent,
                accent_hover: self.color_light.accent_hover,
                accent_active: self.color_light.accent_active,
                accent_focus: self.color_light.accent_focus,
                accent_ink: self.color_light.accent_ink,
                accent_soft: color.accent_soft,
                accent_border: self.color_light.accent_border,
                row_hover: color.row_hover,
                presence: self.color_light.presence,
                kbd_bg: color.kbd_bg,
                kbd_border: color.kbd_border,
                tag_bg: color.tag_bg,
                tag_text: color.tag_text,
                studio_doc: self.color_light.studio_doc,
                studio_slides: self.color_light.studio_slides,
                studio_sheet: self.color_light.studio_sheet,
                studio_design: self.color_light.studio_design,
                studio_whiteboard: self.color_light.studio_whiteboard,
                danger: color.danger,
                success: color.success,
                warning: color.warning,
                footer_bg: self.color_light.footer_bg,
            },
            ThemeMode::Dark => {
                let dark = &self.color_dark;
                let studio = &self.studio_dark;
                ResolvedPalette {
                    mode,
                    bg: dark.bg,
                    compact_bg: dark.compact_bg,
                    rail: dark.rail,
                    surface: dark.surface,
                    card: dark.card,
                    ink: dark.ink,
                    muted: dark.muted,
                    border: dark.border,
                    divider: dark.divider,
                    accent: dark.accent,
                    accent_btn: dark.accent_btn,
                    accent_hover: dark.accent_hover,
                    accent_active: dark.accent_active,
                    accent_focus: dark.accent_focus,
                    accent_ink: dark.accent_ink,
                    accent_soft: dark.accent_soft,
                    accent_border: dark.accent_border,
                    row_hover: dark.row_hover,
                    presence: dark.presence,
                    kbd_bg: dark.kbd_bg,
                    kbd_border: dark.kbd_border,
                    tag_bg: dark.tag_bg,
                    tag_text: dark.tag_text,
                    studio_doc: studio.doc,
                    studio_slides: studio.slides,
                    studio_sheet: studio.sheet,
                    studio_design: studio.design,
                    studio_whiteboard: studio.whiteboard,
                    danger: dark.danger,
                    success: dark.success,
                    warning: dark.warning,
                    footer_bg: dark.footer_bg,
                }
            }
        }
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

        for (name, value) in [
            ("control", self.radii.control),
            ("card", self.radii.card),
            ("modal", self.radii.modal),
            ("pill", self.radii.pill),
        ] {
            if value < 0.0 {
                return Err(TokenError::new(format!(
                    "radii.{name} must be >= 0 (got {value})"
                )));
            }
        }
        if self.radii.control > self.radii.card || self.radii.card > self.radii.modal {
            return Err(TokenError::new(format!(
                "radii must grow control ({}) <= card ({}) <= modal ({})",
                self.radii.control, self.radii.card, self.radii.modal
            )));
        }
        if (self.layout.window_radius - self.radii.modal).abs() > f32::EPSILON {
            return Err(TokenError::new(format!(
                "layout.window_radius ({}) must equal radii.modal ({})",
                self.layout.window_radius, self.radii.modal
            )));
        }
        if (self.layout.row_radius - self.radii.card).abs() > f32::EPSILON {
            return Err(TokenError::new(format!(
                "layout.row_radius ({}) must equal radii.card ({})",
                self.layout.row_radius, self.radii.card
            )));
        }

        // DESIGN.md: solid surfaces, `backdrop = none`. A non-zero blur is a
        // look change, not a tweak, so it has to come with a design decision.
        if self.glass.blur_px != 0.0 {
            return Err(TokenError::new(format!(
                "glass.blur_px must be 0 (got {}); DESIGN.md forbids backdrop blur",
                self.glass.blur_px
            )));
        }

        for (name, family) in [
            ("family", &self.type_.family),
            ("family_serif", &self.type_.family_serif),
            ("family_mono", &self.type_.family_mono),
        ] {
            if family.trim().is_empty() {
                return Err(TokenError::new(format!("type.{name} must not be empty")));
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

/// The two shipped themes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// Birch Paper — paper-and-ink daylight. The recommended default.
    #[default]
    Light,
    /// Moonlit Pine — forest twilight.
    Dark,
}

impl ThemeMode {
    const LIGHT_CODE: u8 = 0;
    const DARK_CODE: u8 = 1;

    /// `light` / `dark`, the strings `config.toml` stores.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Parses `light` / `dark` (case-insensitive, trimmed).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn is_dark(self) -> bool {
        self == Self::Dark
    }

    /// The other theme.
    pub fn toggled(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    const fn code(self) -> u8 {
        match self {
            Self::Light => Self::LIGHT_CODE,
            Self::Dark => Self::DARK_CODE,
        }
    }

    const fn from_code(code: u8) -> Self {
        if code == Self::DARK_CODE {
            Self::Dark
        } else {
            Self::Light
        }
    }
}

/// Every semantic colour a view paints, resolved for one [`ThemeMode`].
///
/// Views read this instead of [`Tokens::color`], so a theme switch is a single
/// [`set_active_theme`] call plus a repaint — no per-view colour branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedPalette {
    /// The theme this palette was resolved for.
    pub mode: ThemeMode,
    /// Window canvas (opaque, no backdrop).
    pub bg: Rgba,
    /// Compact search-bar surface.
    pub compact_bg: Rgba,
    /// Sidebar / footer bar / secondary chrome.
    pub rail: Rgba,
    /// Surface-2: hover wash, inset wells.
    pub surface: Rgba,
    /// Elevated cards, action panel, previews.
    pub card: Rgba,
    /// Primary text.
    pub ink: Rgba,
    /// Subtitles, descriptions, section headers, hints.
    pub muted: Rgba,
    /// 1px window rim and card borders.
    pub border: Rgba,
    /// Horizontal rules.
    pub divider: Rgba,
    /// Brand accent (caret, mark, active toggle).
    pub accent: Rgba,
    /// Solid primary-button fill.
    pub accent_btn: Rgba,
    /// Hovered primary button / primary accent.
    pub accent_hover: Rgba,
    /// Pressed primary button / primary accent.
    pub accent_active: Rgba,
    /// Focus rings and caret.
    pub accent_focus: Rgba,
    /// Text/icons drawn on a solid accent fill.
    pub accent_ink: Rgba,
    /// Selected row fill.
    pub accent_soft: Rgba,
    /// 1px border around a selected row (pairs with [`Self::accent_soft`]).
    pub accent_border: Rgba,
    /// Row hover wash.
    pub row_hover: Rgba,
    /// Presence dot / warm highlight.
    pub presence: Rgba,
    /// Keycap background.
    pub kbd_bg: Rgba,
    /// Keycap border.
    pub kbd_border: Rgba,
    /// Tag chip background.
    pub tag_bg: Rgba,
    /// Tag chip text.
    pub tag_text: Rgba,
    /// Studio category: commands / docs / core actions.
    pub studio_doc: Rgba,
    /// Studio category: presentations / media / display.
    pub studio_slides: Rgba,
    /// Studio category: calculator / data / utilities.
    pub studio_sheet: Rgba,
    /// Studio category: apps / files / window management.
    pub studio_design: Rgba,
    /// Studio category: notes / snippets / clipboard.
    pub studio_whiteboard: Rgba,
    pub danger: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
    /// Footer bar background (usually the rail colour).
    pub footer_bg: Rgba,
}

/// Process-wide active theme. Views render light (Birch Paper) until a
/// preference or the system theme says otherwise.
static ACTIVE_THEME: AtomicU8 = AtomicU8::new(ThemeMode::Light.code());

/// The theme every view should render right now.
pub fn active_theme() -> ThemeMode {
    ThemeMode::from_code(ACTIVE_THEME.load(Ordering::Relaxed))
}

/// Sets the process-wide theme. Repaint after calling this.
pub fn set_active_theme(mode: ThemeMode) {
    ACTIVE_THEME.store(mode.code(), Ordering::Relaxed);
}

/// Convenience: `set_active_theme` + `repaint`.
pub fn toggle_active_theme() -> ThemeMode {
    let next = active_theme().toggled();
    set_active_theme(next);
    next
}

/// Serialises tests that read or move the process-wide theme.
///
/// [`set_active_theme`] is global to the test binary, so a test that asserts
/// an absolute palette colour and a test that switches themes can otherwise
/// run at the same time and see each other's writes. Every test that touches
/// the theme takes this guard first, which makes palette assertions
/// deterministic; [`ThemeTestGuard::set`] also restores the previous theme on
/// drop so a panicking assertion cannot leak a theme into the next test.
#[must_use = "hold the guard for as long as the theme must stay put"]
pub struct ThemeTestGuard {
    previous: ThemeMode,
    _lock: MutexGuard<'static, ()>,
}

impl ThemeTestGuard {
    /// Locks the theme without changing it.
    pub fn lock() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        Self {
            previous: active_theme(),
            _lock: lock,
        }
    }

    /// Locks the theme and switches the process to `mode`.
    pub fn set(mode: ThemeMode) -> Self {
        let guard = Self::lock();
        set_active_theme(mode);
        guard
    }
}

impl Drop for ThemeTestGuard {
    fn drop(&mut self) {
        set_active_theme(self.previous);
    }
}

/// The palette for [`active_theme`] from the embedded token file.
pub fn active_palette() -> ResolvedPalette {
    Tokens::get().palette(active_theme())
}

/// The `[color]` table: the Birch Paper (light) palette, and the default
/// theme. Every value is a validated `#RRGGBB(AA)` colour.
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

/// The `[color_light]` table: Birch Paper roles the default table lacks.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightColorTokens {
    pub rail: Rgba,
    pub surface: Rgba,
    pub card: Rgba,
    pub accent_hover: Rgba,
    pub accent_active: Rgba,
    pub accent_focus: Rgba,
    pub accent_ink: Rgba,
    pub accent_border: Rgba,
    pub presence: Rgba,
    pub footer_bg: Rgba,
    pub studio_doc: Rgba,
    pub studio_slides: Rgba,
    pub studio_sheet: Rgba,
    pub studio_design: Rgba,
    pub studio_whiteboard: Rgba,
}

/// The `[color_dark]` table: Moonlit Pine.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DarkColorTokens {
    pub bg: Rgba,
    pub compact_bg: Rgba,
    pub rail: Rgba,
    pub surface: Rgba,
    pub card: Rgba,
    pub ink: Rgba,
    pub muted: Rgba,
    pub border: Rgba,
    pub divider: Rgba,
    pub accent: Rgba,
    pub accent_btn: Rgba,
    pub accent_hover: Rgba,
    pub accent_active: Rgba,
    pub accent_focus: Rgba,
    pub accent_ink: Rgba,
    pub accent_soft: Rgba,
    pub accent_border: Rgba,
    pub presence: Rgba,
    pub row_hover: Rgba,
    pub kbd_bg: Rgba,
    pub kbd_border: Rgba,
    pub tag_bg: Rgba,
    pub tag_text: Rgba,
    pub footer_bg: Rgba,
    pub danger: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
}

/// The `[studio_dark]` table: Moonlit Pine category accents.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioDarkTokens {
    pub doc: Rgba,
    pub slides: Rgba,
    pub sheet: Rgba,
    pub design: Rgba,
    pub whiteboard: Rgba,
}

/// The `[glass]` table: rim/sheen/noise, blur and the two shadows.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlassTokens {
    pub rim_fade_fraction: f32,
    pub sheen_angle_deg: f32,
    pub noise_opacity: f32,
    /// Backdrop blur in logical px. Always `0.0` (DESIGN.md: no blur).
    pub blur_px: f32,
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
    pub family_serif: String,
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

/// The `[radii]` table: the four corner radii the design system allows.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadiiTokens {
    /// Inputs, buttons, keycaps, chips, icon tiles.
    pub control: f32,
    /// List rows, settings cards, preview panes.
    pub card: f32,
    /// Outer window, popovers, modals.
    pub modal: f32,
    /// Toggles, status dots, presence pills.
    pub pill: f32,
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

    fn tokens() -> &'static Tokens {
        Tokens::get()
    }

    #[test]
    fn loads_the_repo_token_file() {
        let tokens = Tokens::load().expect("docs/spec/design-tokens.toml must parse");

        assert_eq!(tokens.layout.window_width, 750.0);
        assert_eq!(tokens.layout.window_height, 474.0);
        assert_eq!(tokens.layout.window_radius, 10.0);
        assert_eq!(tokens.layout.row_radius, 8.0);
        assert_eq!(tokens.layout.row_height, 40.0);
        assert_eq!(tokens.layout.spacing, vec![4.0, 8.0, 12.0, 16.0, 24.0]);
        assert_eq!(tokens.radii.control, 5.0);
        assert_eq!(tokens.radii.card, 8.0);
        assert_eq!(tokens.radii.modal, 10.0);
        assert_eq!(tokens.radii.pill, 999.0);
        assert_eq!(tokens.type_.family, "Archivo");
        assert_eq!(tokens.type_.family_fallback, "Segoe UI");
        assert_eq!(tokens.type_.family_serif, "Newsreader");
        assert_eq!(tokens.type_.family_mono, "JetBrains Mono");
        assert_eq!(tokens.type_.search_input.size, 17.0);
        assert_eq!(tokens.type_.search_input.weight, 500);
        assert_eq!(tokens.type_.row_title.size, 14.0);
        assert_eq!(tokens.type_.row_title.weight, 600);
        assert_eq!(tokens.type_.row_subtitle.size, 12.5);
        assert_eq!(tokens.type_.section_header.size, 11.5);
        assert_eq!(tokens.type_.type_tag.size, 12.0);
        assert_eq!(tokens.motion.open_ms, 110);
        assert_eq!(tokens.lint.grid, 4.0);
        assert_eq!(tokens.glass.blur_px, 0.0);
        assert_eq!(tokens.glass.rim_fade_fraction, 0.0);
        assert_eq!(tokens.glass.sheen_angle_deg, 0.0);
        assert_eq!(tokens.glass.noise_opacity, 0.0);
    }

    #[test]
    fn birch_paper_is_the_default_palette() {
        let palette = tokens().palette(ThemeMode::Light);
        assert_eq!(palette.mode, ThemeMode::Light);
        assert_eq!(palette.bg, Rgba::new(0xF5, 0xF7, 0xF3, 0xFF));
        assert_eq!(palette.compact_bg, Rgba::new(0xFF, 0xFF, 0xFF, 0xFF));
        assert_eq!(palette.rail, Rgba::new(0xE9, 0xEF, 0xE9, 0xFF));
        assert_eq!(palette.surface, Rgba::new(0xED, 0xF2, 0xEC, 0xFF));
        assert_eq!(palette.card, Rgba::new(0xFF, 0xFF, 0xFF, 0xFF));
        assert_eq!(palette.ink, Rgba::new(0x18, 0x21, 0x1E, 0xFF));
        assert_eq!(palette.muted, Rgba::new(0x5E, 0x71, 0x69, 0xFF));
        assert_eq!(palette.border, Rgba::new(0xD5, 0xDF, 0xD5, 0xFF));
        assert_eq!(palette.divider, Rgba::new(0xD5, 0xDF, 0xD5, 0xFF));
        assert_eq!(palette.accent, Rgba::new(0x23, 0x6F, 0x58, 0xFF));
        assert_eq!(palette.accent_btn, palette.accent);
        assert_eq!(palette.accent_hover, Rgba::new(0x1B, 0x59, 0x46, 0xFF));
        assert_eq!(palette.accent_active, Rgba::new(0x14, 0x47, 0x38, 0xFF));
        assert_eq!(palette.accent_focus, Rgba::new(0x2A, 0x8C, 0x6E, 0xFF));
        assert_eq!(palette.accent_ink, Rgba::new(0xFF, 0xFF, 0xFF, 0xFF));
        assert_eq!(palette.accent_soft, Rgba::new(0x23, 0x6F, 0x58, 0x1A));
        assert_eq!(palette.accent_border, Rgba::new(0x23, 0x6F, 0x58, 0x40));
        assert_eq!(palette.row_hover, Rgba::new(0xED, 0xF2, 0xEC, 0xFF));
        assert_eq!(palette.presence, Rgba::new(0xD4, 0x84, 0x3E, 0xFF));
        assert_eq!(palette.kbd_bg, Rgba::new(0xE3, 0xEB, 0xE3, 0xFF));
        assert_eq!(palette.kbd_border, Rgba::new(0xC9, 0xD6, 0xC9, 0xFF));
        assert_eq!(palette.tag_bg, Rgba::new(0xE9, 0xEF, 0xE9, 0xFF));
        assert_eq!(palette.tag_text, Rgba::new(0x23, 0x6F, 0x58, 0xFF));
        assert_eq!(palette.studio_doc, Rgba::new(0x23, 0x6F, 0x58, 0xFF));
        assert_eq!(palette.studio_slides, Rgba::new(0xB8, 0x66, 0x22, 0xFF));
        assert_eq!(palette.studio_sheet, Rgba::new(0x2F, 0x7D, 0x4A, 0xFF));
        assert_eq!(palette.studio_design, Rgba::new(0x49, 0x5E, 0x8A, 0xFF));
        assert_eq!(palette.studio_whiteboard, Rgba::new(0x6E, 0x5B, 0x43, 0xFF));
        assert_eq!(palette.danger, Rgba::new(0xC4, 0x32, 0x32, 0xFF));
        assert_eq!(palette.success, Rgba::new(0x1E, 0x7A, 0x4C, 0xFF));
        assert_eq!(palette.warning, Rgba::new(0xB8, 0x66, 0x22, 0xFF));
        assert_eq!(palette.footer_bg, palette.rail);
    }

    #[test]
    fn moonlit_pine_is_the_dark_palette() {
        let palette = tokens().palette(ThemeMode::Dark);
        assert_eq!(palette.mode, ThemeMode::Dark);
        assert_eq!(palette.bg, Rgba::new(0x0B, 0x11, 0x10, 0xFF));
        assert_eq!(palette.compact_bg, Rgba::new(0x0F, 0x16, 0x14, 0xFF));
        assert_eq!(palette.rail, Rgba::new(0x0F, 0x16, 0x14, 0xFF));
        assert_eq!(palette.surface, Rgba::new(0x14, 0x1F, 0x1C, 0xFF));
        assert_eq!(palette.card, Rgba::new(0x14, 0x1F, 0x1C, 0xFF));
        assert_eq!(palette.ink, Rgba::new(0xEC, 0xF3, 0xF0, 0xFF));
        assert_eq!(palette.muted, Rgba::new(0x7D, 0x94, 0x8B, 0xFF));
        assert_eq!(palette.border, Rgba::new(0x1E, 0x2E, 0x2A, 0xFF));
        assert_eq!(palette.divider, Rgba::new(0x1E, 0x2E, 0x2A, 0xFF));
        assert_eq!(palette.accent, Rgba::new(0x4C, 0xC9, 0xA0, 0xFF));
        assert_eq!(palette.accent_btn, Rgba::new(0x2F, 0x96, 0x75, 0xFF));
        assert_eq!(palette.accent_ink, Rgba::new(0x07, 0x14, 0x10, 0xFF));
        assert_eq!(palette.accent_soft, Rgba::new(0x4C, 0xC9, 0xA0, 0x1F));
        assert_eq!(palette.row_hover, Rgba::new(0x19, 0x27, 0x23, 0xFF));
        assert_eq!(palette.presence, Rgba::new(0xE8, 0xA0, 0x54, 0xFF));
        assert_eq!(palette.kbd_bg, Rgba::new(0x19, 0x26, 0x22, 0xFF));
        assert_eq!(palette.kbd_border, Rgba::new(0x28, 0x3C, 0x36, 0xFF));
        assert_eq!(palette.tag_text, palette.accent);
        assert_eq!(palette.studio_slides, palette.presence);
        assert_eq!(palette.studio_sheet, Rgba::new(0x67, 0xD4, 0x8C, 0xFF));
        assert_eq!(palette.studio_design, Rgba::new(0x8F, 0xA9, 0xE0, 0xFF));
        assert_eq!(palette.studio_whiteboard, Rgba::new(0xC9, 0xB0, 0x8A, 0xFF));
        assert_eq!(palette.danger, Rgba::new(0xF4, 0x78, 0x78, 0xFF));
        assert_eq!(palette.success, palette.accent);
        assert_eq!(palette.warning, palette.presence);
        assert_eq!(palette.footer_bg, palette.rail);
    }

    #[test]
    fn theme_mode_strings_round_trip() {
        assert_eq!(ThemeMode::default(), ThemeMode::Light);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            assert_eq!(ThemeMode::parse(mode.as_str()), Some(mode));
            assert_eq!(mode.toggled().toggled(), mode);
        }
        assert_eq!(ThemeMode::parse(" DARK "), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::parse("system"), None);
    }

    #[test]
    fn active_theme_defaults_to_birch_paper_and_is_settable() {
        let restore = active_theme();
        let _guard = ThemeTestGuard::lock();
        // The process starts light: Birch Paper is the recommended default.
        assert_eq!(ThemeMode::default(), ThemeMode::Light);

        set_active_theme(ThemeMode::Light);
        assert_eq!(active_theme(), ThemeMode::Light);
        assert_eq!(active_palette().ink, tokens().palette(ThemeMode::Light).ink);
        assert_eq!(active_palette().bg, tokens().color.window_tint);

        set_active_theme(ThemeMode::Dark);
        assert_eq!(active_theme(), ThemeMode::Dark);
        let dark = active_palette();
        assert_eq!(dark.mode, ThemeMode::Dark);
        assert_eq!(dark.bg, tokens().color_dark.bg);
        assert_eq!(toggle_active_theme(), ThemeMode::Light);
        assert_eq!(active_theme(), ThemeMode::Light);

        set_active_theme(restore);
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
        let raw = crate::DESIGN_TOKENS_TOML.replacen("\"#236F58FF\"", "\"236F58FF\"", 1);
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

    #[test]
    fn rejects_backdrop_blur() {
        let raw = crate::DESIGN_TOKENS_TOML.replacen(
            "blur_px              = 0.0",
            "blur_px              = 8.0",
            1,
        );
        let err = Tokens::parse(&raw).expect_err("backdrop blur must be rejected");
        assert!(err.to_string().contains("blur"), "{err}");
    }

    #[test]
    fn rejects_layout_radii_that_drift_from_the_radii_table() {
        let raw = crate::DESIGN_TOKENS_TOML.replacen(
            "window_radius        = 10",
            "window_radius        = 12",
            1,
        );
        let err = Tokens::parse(&raw).expect_err("window radius drift must be rejected");
        assert!(err.to_string().contains("radii.modal"), "{err}");
    }

    #[test]
    fn rejects_radii_out_of_order() {
        let raw = crate::DESIGN_TOKENS_TOML.replacen(
            "modal                = 10",
            "modal                = 4",
            1,
        );
        let err = Tokens::parse(&raw).expect_err("radii order must be enforced");
        assert!(err.to_string().contains("radii must grow"), "{err}");
    }
}

#[cfg(test)]
mod contrast {
    use super::*;

    /// WCAG 2.x AA body text / icon floors (`[lint]`).
    const TEXT: f32 = 4.5;
    const ICON: f32 = 3.0;

    /// `(foreground, fg role, background, bg role)`.
    type Pair = (Rgba, &'static str, Rgba, &'static str);

    /// The backdrop a translucent fill actually shows on (`tag_bg` has alpha in
    /// Moonlit Pine, so it is measured over the card beneath it).
    fn opaque(fill: Rgba, under: Rgba) -> Rgba {
        if fill.a == 0xFF {
            fill
        } else {
            fill.over(under)
        }
    }

    fn text_pairs(p: &ResolvedPalette) -> Vec<Pair> {
        vec![
            (p.ink, "ink", p.bg, "bg"),
            (p.ink, "ink", p.rail, "rail"),
            (p.ink, "ink", p.surface, "surface"),
            (p.ink, "ink", p.card, "card"),
            (p.ink, "ink", p.kbd_bg, "kbd_bg"),
            (p.muted, "muted", p.bg, "bg"),
            (p.muted, "muted", p.surface, "surface"),
            (p.muted, "muted", p.card, "card"),
            (p.accent, "accent", p.bg, "bg"),
            (p.accent, "accent", p.card, "card"),
            (p.accent_ink, "accent_ink", p.accent, "accent"),
            (p.accent_ink, "accent_ink", p.accent_hover, "accent_hover"),
            (p.tag_text, "tag_text", opaque(p.tag_bg, p.card), "tag_bg"),
            (p.danger, "danger", p.bg, "bg"),
            (p.success, "success", p.bg, "bg"),
        ]
    }

    fn icon_pairs(p: &ResolvedPalette) -> Vec<Pair> {
        vec![
            (p.accent, "accent", p.bg, "bg"),
            (p.accent, "accent", p.card, "card"),
            (p.accent_focus, "accent_focus", p.bg, "bg"),
            (p.danger, "danger", p.bg, "bg"),
            (p.success, "success", p.bg, "bg"),
            (p.warning, "warning", p.bg, "bg"),
            (p.studio_doc, "studio_doc", p.card, "card"),
            (p.studio_slides, "studio_slides", p.card, "card"),
            (p.studio_sheet, "studio_sheet", p.card, "card"),
            (p.studio_design, "studio_design", p.card, "card"),
            (p.studio_whiteboard, "studio_whiteboard", p.card, "card"),
        ]
    }

    /// Pairs DESIGN.md ships that measure *below* the floor on the exact hex
    /// pair. They are asserted as still-failing so the gap stays visible and
    /// nobody quietly widens the floor; fixing the hex must delete the entry
    /// (the test then fails and names it).
    ///
    /// Light `muted` on `rail` is 4.45:1, on `kbd_bg` 4.27:1 and on a selected
    /// row (`accent_soft` over `bg`) 4.19:1; `presence` is a dot, so it is held
    /// to the 3.0 icon floor and measures 2.72:1 on `bg` and 2.93:1 on `card`.
    /// In dark, `accent_ink` on the pressed `accent_active` button is 3.86:1.
    fn known_gaps(p: ResolvedPalette) -> Vec<(Pair, f32)> {
        match p.mode {
            ThemeMode::Light => vec![
                ((p.muted, "muted", p.rail, "rail"), TEXT),
                ((p.muted, "muted", p.kbd_bg, "kbd_bg"), TEXT),
                (
                    (
                        p.muted,
                        "muted",
                        opaque(p.accent_soft, p.bg),
                        "accent_soft/bg",
                    ),
                    TEXT,
                ),
                ((p.presence, "presence", p.bg, "bg"), ICON),
                ((p.presence, "presence", p.card, "card"), ICON),
            ],
            ThemeMode::Dark => vec![(
                (p.accent_ink, "accent_ink", p.accent_active, "accent_active"),
                TEXT,
            )],
        }
    }

    fn check(pairs: &[Pair], floor: f32, mode: ThemeMode, kind: &str) {
        let mut failures = Vec::new();
        for &(fg, fg_name, bg, bg_name) in pairs {
            let ratio = fg.contrast_ratio_over(bg);
            if ratio < floor {
                failures.push(format!(
                    "{mode:?} {kind} {fg_name} on {bg_name}: {ratio:.2}:1 < {floor}:1"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn birch_paper_text_meets_wcag_aa() {
        check(
            &text_pairs(&Tokens::get().palette(ThemeMode::Light)),
            TEXT,
            ThemeMode::Light,
            "text",
        );
    }

    #[test]
    fn moonlit_pine_text_meets_wcag_aa() {
        check(
            &text_pairs(&Tokens::get().palette(ThemeMode::Dark)),
            TEXT,
            ThemeMode::Dark,
            "text",
        );
    }

    #[test]
    fn birch_paper_icons_and_studio_meet_three_to_one() {
        check(
            &icon_pairs(&Tokens::get().palette(ThemeMode::Light)),
            ICON,
            ThemeMode::Light,
            "icon",
        );
    }

    #[test]
    fn moonlit_pine_icons_and_studio_meet_three_to_one() {
        check(
            &icon_pairs(&Tokens::get().palette(ThemeMode::Dark)),
            ICON,
            ThemeMode::Dark,
            "icon",
        );
    }

    #[test]
    fn known_design_gaps_are_still_open() {
        let tokens = Tokens::get();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let palette = tokens.palette(mode);
            for ((fg, fg_name, bg, bg_name), floor) in known_gaps(palette) {
                let ratio = fg.contrast_ratio_over(bg);
                assert!(
                    ratio < floor,
                    "{mode:?} {fg_name} on {bg_name} now measures {ratio:.2}:1 and clears \
                     {floor}:1 — remove it from known_gaps and add it to the checked pairs"
                );
            }
        }
    }
}
