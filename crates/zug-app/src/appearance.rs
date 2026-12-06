//! CORE-10 — dark / light / follow-system appearance controller.
//!
//! Two layers, one decision.
//!
//! The platform layer ([`zug_platform::appearance`]) reads the system
//! apps theme (`AppsUseLightTheme`, `0` = dark) and classifies
//! `WM_SETTINGCHANGE` broadcasts. The window proc forwards
//! `ImmersiveColorSet` to [`AppearanceController::handle_setting_change`],
//! which re-resolves only for the theme broadcast.
//!
//! The app layer (this module) resolves [`ThemePreference`]
//! (`System`/`Dark`/`Light`) + the cached system value to
//! [`EffectiveTheme`] through [`resolve_effective`].
//! [`AppearanceController`] holds the resulting state with
//! **zero-flicker transitions**: the effective theme is a single
//! field reassigned atomically — the version counter moves only when
//! the effective theme actually changes, so a repeated `system dark`
//! report or a non-theme broadcast never repaints.
//!
//! [`resolve_palette`] turns an effective theme into concrete token
//! colours by delegating to [`Tokens::get().palette`](Tokens::palette):
//! [`EffectiveTheme::Light`] is Birch Paper, [`EffectiveTheme::Dark`] is
//! Moonlit Pine — the same [`zug_ui::ResolvedPalette`] every view paints, so
//! there is exactly one place the look is defined (`design-tokens.toml`) and
//! no second, drifting light companion table here.
//!
//! [`AppearanceController::apply_to_ui`] publishes the effective theme to
//! [`zug_ui::set_active_theme`], which is what `active_palette()` reads,
//! so a theme switch repaints the whole shell on the next frame.

use zug_ui::{set_active_theme, Rgba, ThemeMode, Tokens};

/// The `zug_ui` theme mode for an effective theme.
pub fn theme_mode(theme: EffectiveTheme) -> ThemeMode {
    match theme {
        EffectiveTheme::Dark => ThemeMode::Dark,
        EffectiveTheme::Light => ThemeMode::Light,
    }
}

// ── Preferences ──

/// The user-facing theme picker (`system`, `dark`, `light`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePreference {
    /// Follow the system apps theme.
    #[default]
    System,
    /// Always dark.
    Dark,
    /// Always light.
    Light,
}

impl ThemePreference {
    /// Stable config string (`system`, `dark`, `light`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// Config string → preference. Case-insensitive, trimmed; `None` for
    /// unknown values (the caller falls back to [`ThemePreference::System`]).
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        match raw.as_str() {
            "system" | "follow" | "follow-system" | "follow_system" | "" => Some(Self::System),
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    /// `true` when this is the follow-system option.
    pub fn is_system(&self) -> bool {
        *self == Self::System
    }

    /// `true` when this pins dark.
    pub fn is_dark(&self) -> bool {
        *self == Self::Dark
    }

    /// `true` when this pins light.
    pub fn is_light(&self) -> bool {
        *self == Self::Light
    }
}

/// Parses a `config.toml` theme string, falling back to
/// [`ThemePreference::System`] for unknown values.
pub fn theme_from_config(theme: &str) -> ThemePreference {
    ThemePreference::parse(theme).unwrap_or(ThemePreference::System)
}

/// The effective theme the shell paints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EffectiveTheme {
    /// Dark glass (the token file's palette).
    #[default]
    Dark,
    /// Light companion palette.
    Light,
}

impl EffectiveTheme {
    /// `true` when this is the dark theme.
    pub fn is_dark(&self) -> bool {
        *self == Self::Dark
    }

    /// `true` when this is the light theme.
    pub fn is_light(&self) -> bool {
        *self == Self::Light
    }

    /// `dark` / `light`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// Resolves the effective theme from the picker + the system value.
///
/// `System` follows `system_dark`; `Dark`/`Light` pin regardless. Pure —
/// no registry reads, so tests and lab can replay it deterministically.
pub fn resolve_effective(preference: ThemePreference, system_dark: bool) -> EffectiveTheme {
    match preference {
        ThemePreference::System => {
            if system_dark {
                EffectiveTheme::Dark
            } else {
                EffectiveTheme::Light
            }
        }
        ThemePreference::Dark => EffectiveTheme::Dark,
        ThemePreference::Light => EffectiveTheme::Light,
    }
}

/// Whether the system apps theme is dark, via the platform query.
///
/// Dry-run (lab) returns the default/override without touching the
/// registry — see `zug_platform::appearance`.
pub fn system_is_dark() -> bool {
    zug_platform::appearance::system_is_dark().dark
}

/// The current effective theme for `preference`, querying the system
/// theme live.
pub fn current_effective(preference: ThemePreference) -> EffectiveTheme {
    resolve_effective(preference, system_is_dark())
}

/// Whether the effective theme is `theme` (helper for `paint` sites).
pub fn is_effective(preference: ThemePreference, system_dark: bool, theme: EffectiveTheme) -> bool {
    resolve_effective(preference, system_dark) == theme
}

// ── Token resolver ──

/// The full `zug_ui` palette for an effective theme.
///
/// This is the single resolver: Birch Paper (`#F5F7F3`) and Moonlit Pine
/// (`#0B1110`) both arrive from `design-tokens.toml`, so the app can never
/// paint a colour the design system does not own.
pub fn resolved_palette_for(theme: EffectiveTheme) -> zug_ui::ResolvedPalette {
    Tokens::get().palette(theme_mode(theme))
}

/// The concrete colours an appearance decision paints, for callers that only
/// need the handful of roles the shell historically took from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedPalette {
    /// The effective theme this palette belongs to.
    pub theme: EffectiveTheme,
    /// The full resolved palette (canvas, rail, accent, studio colours…).
    pub palette: zug_ui::ResolvedPalette,
    /// Window canvas (`palette.bg`).
    pub window_tint: Rgba,
    /// Primary ink (`palette.ink`).
    pub text_primary: Rgba,
    /// Secondary ink (`palette.muted`).
    pub text_secondary: Rgba,
    /// Tertiary ink (`palette.muted`: the tokens keep a single muted ink).
    pub text_tertiary: Rgba,
    /// Selected-row fill (`palette.accent_soft`).
    pub accent_soft: Rgba,
}

/// Resolves the palette for `preference` + `system_dark`.
pub fn resolve_palette(preference: ThemePreference, system_dark: bool) -> ResolvedPalette {
    let theme = resolve_effective(preference, system_dark);
    palette_for(theme)
}

/// The palette for an already-effective theme (delegated to the token file).
pub fn palette_for(theme: EffectiveTheme) -> ResolvedPalette {
    let palette = resolved_palette_for(theme);
    ResolvedPalette {
        theme,
        palette,
        window_tint: palette.bg,
        text_primary: palette.ink,
        text_secondary: palette.muted,
        text_tertiary: palette.muted,
        accent_soft: palette.accent_soft,
    }
}

/// Window tint for `theme` (dark = token, light = companion).
pub fn window_tint(theme: EffectiveTheme) -> Rgba {
    palette_for(theme).window_tint
}

/// Primary text for `theme`.
pub fn text_primary(theme: EffectiveTheme) -> Rgba {
    palette_for(theme).text_primary
}

/// Whether `theme` prefers a dark DWM frame (the caller applies
/// `DWMWA_USE_IMMERSIVE_DARK_MODE`).
pub fn prefers_dark_frame(theme: EffectiveTheme) -> bool {
    theme.is_dark()
}

// ── Controller (zero-flicker state) ──

/// Holds the theme decision with zero-flicker transitions.
///
/// `effective` is a single field reassigned atomically on each change;
/// `version` increments only when the effective theme actually differs,
/// so the view can skip repaints for no-op reports (same system value
/// twice, non-theme broadcasts, re-selecting the same picker value).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceController {
    preference: ThemePreference,
    system_dark: bool,
    effective: EffectiveTheme,
    version: u64,
    transitions: u64,
}

impl AppearanceController {
    /// A controller resolved from `preference` + `system_dark` at
    /// version 0 (no transitions yet).
    pub fn new(preference: ThemePreference, system_dark: bool) -> Self {
        let effective = resolve_effective(preference, system_dark);
        Self {
            preference,
            system_dark,
            effective,
            version: 0,
            transitions: 0,
        }
    }

    /// A controller from a `config.toml` theme string + system value.
    pub fn from_config(theme: &str, system_dark: bool) -> Self {
        Self::new(theme_from_config(theme), system_dark)
    }

    /// The picker value.
    pub fn preference(&self) -> ThemePreference {
        self.preference
    }

    /// The cached system value (`true` = dark).
    pub fn system_dark(&self) -> bool {
        self.system_dark
    }

    /// The effective theme the shell paints.
    pub fn effective(&self) -> EffectiveTheme {
        self.effective
    }

    /// Palette for the current effective theme.
    pub fn palette(&self) -> ResolvedPalette {
        palette_for(self.effective)
    }

    /// Publishes the effective theme to `zug_ui` (the palette every view
    /// reads) and returns it. Call after a transition, then repaint.
    pub fn apply_to_ui(&self) -> ThemeMode {
        let mode = theme_mode(self.effective);
        set_active_theme(mode);
        mode
    }

    /// Monotonic counter that moves only on real theme changes.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// How many effective-theme changes have happened.
    pub fn transitions(&self) -> u64 {
        self.transitions
    }

    /// Re-resolves and, when the effective theme changed, swaps it
    /// atomically. Returns `true` when a transition happened.
    fn reresolve(&mut self) -> bool {
        let next = resolve_effective(self.preference, self.system_dark);
        if next == self.effective {
            return false;
        }
        self.effective = next;
        self.version = self.version.saturating_add(1);
        self.transitions = self.transitions.saturating_add(1);
        true
    }

    /// Sets the picker value. Returns `true` when the effective theme
    /// changed (a repaint is needed); repeated selects are no-ops.
    pub fn set_preference(&mut self, preference: ThemePreference) -> bool {
        self.preference = preference;
        self.reresolve()
    }

    /// Sets the picker from a config string. Returns `true` when the
    /// effective theme changed; unknown strings fall back to `System`.
    pub fn set_preference_str(&mut self, theme: &str) -> bool {
        self.set_preference(theme_from_config(theme))
    }

    /// Applies a freshly read system value. Returns `true` when the
    /// effective theme changed; re-reporting the same value is a no-op.
    pub fn set_system_dark(&mut self, system_dark: bool) -> bool {
        self.system_dark = system_dark;
        self.reresolve()
    }

    /// Handles one `WM_SETTINGCHANGE` broadcast: only the theme
    /// broadcast (`ImmersiveColorSet`, see the platform classifier)
    /// re-reads — `system_dark` is the freshly queried value when the
    /// broadcast is a theme change. Returns `true` when the effective
    /// theme changed.
    pub fn handle_setting_change(
        &mut self,
        msg: u32,
        param: Option<&str>,
        system_dark: bool,
    ) -> bool {
        if !zug_platform::appearance::is_theme_change_message(msg, param) {
            return false;
        }
        self.set_system_dark(system_dark)
    }

    /// Handles a theme broadcast by querying the system live, then
    /// applying the result. Returns `true` when the effective theme
    /// changed.
    pub fn handle_setting_change_live(&mut self, msg: u32, param: Option<&str>) -> bool {
        if !zug_platform::appearance::is_theme_change_message(msg, param) {
            return false;
        }
        let system_dark = zug_platform::appearance::system_is_dark().dark;
        self.set_system_dark(system_dark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_parsing_is_forgiving_and_round_trips() {
        assert_eq!(
            ThemePreference::parse("system"),
            Some(ThemePreference::System)
        );
        assert_eq!(
            ThemePreference::parse("SYSTEM"),
            Some(ThemePreference::System)
        );
        assert_eq!(
            ThemePreference::parse(" dark "),
            Some(ThemePreference::Dark)
        );
        assert_eq!(ThemePreference::parse("Dark"), Some(ThemePreference::Dark));
        assert_eq!(
            ThemePreference::parse("light"),
            Some(ThemePreference::Light)
        );
        assert_eq!(
            ThemePreference::parse("LIGHT"),
            Some(ThemePreference::Light)
        );
        assert_eq!(
            ThemePreference::parse("follow"),
            Some(ThemePreference::System)
        );
        assert_eq!(ThemePreference::parse(""), Some(ThemePreference::System));
        assert_eq!(ThemePreference::parse("mystery"), None);
        assert_eq!(theme_from_config("mystery"), ThemePreference::System);
        assert_eq!(theme_from_config("light"), ThemePreference::Light);
        assert_eq!(ThemePreference::System.as_str(), "system");
        assert_eq!(ThemePreference::Dark.as_str(), "dark");
        assert_eq!(ThemePreference::Light.as_str(), "light");
        assert_eq!(
            ThemePreference::parse(ThemePreference::Light.as_str()),
            Some(ThemePreference::Light)
        );
        assert!(ThemePreference::System.is_system());
        assert!(ThemePreference::Dark.is_dark());
        assert!(ThemePreference::Light.is_light());
    }

    #[test]
    fn resolve_follows_the_matrix() {
        // System follows the flag.
        assert_eq!(
            resolve_effective(ThemePreference::System, true),
            EffectiveTheme::Dark
        );
        assert_eq!(
            resolve_effective(ThemePreference::System, false),
            EffectiveTheme::Light
        );
        // Pins ignore the flag.
        assert_eq!(
            resolve_effective(ThemePreference::Dark, false),
            EffectiveTheme::Dark
        );
        assert_eq!(
            resolve_effective(ThemePreference::Light, true),
            EffectiveTheme::Light
        );
        assert!(EffectiveTheme::Dark.is_dark());
        assert!(EffectiveTheme::Light.is_light());
        assert_eq!(EffectiveTheme::Dark.as_str(), "dark");
        assert_eq!(EffectiveTheme::Light.as_str(), "light");
        assert!(is_effective(
            ThemePreference::System,
            true,
            EffectiveTheme::Dark
        ));
        assert!(!is_effective(
            ThemePreference::System,
            true,
            EffectiveTheme::Light
        ));
    }

    #[test]
    fn dark_palette_is_moonlit_pine() {
        let palette = palette_for(EffectiveTheme::Dark);
        let tokens = Tokens::get();
        let expected = tokens.palette(ThemeMode::Dark);
        assert_eq!(palette.theme, EffectiveTheme::Dark);
        assert_eq!(palette.palette, expected);
        assert_eq!(palette.window_tint, expected.bg);
        assert_eq!(palette.window_tint.to_hex(), 0x0B12_20FF);
        assert_eq!(palette.text_primary, expected.ink);
        assert_eq!(palette.text_secondary, expected.muted);
        assert_eq!(palette.text_tertiary, expected.muted);
        assert_eq!(palette.accent_soft, expected.accent_soft);
        assert_eq!(palette.window_tint.to_hex(), 0x0B12_20FF);
        assert_eq!(palette.text_primary.to_hex(), 0xF1F5_F9FF);
        // Resolved from System + dark system agrees with the pin.
        assert_eq!(
            resolve_palette(ThemePreference::System, true),
            resolve_palette(ThemePreference::Dark, true)
        );
        assert_eq!(window_tint(EffectiveTheme::Dark), expected.bg);
        assert_eq!(text_primary(EffectiveTheme::Dark), expected.ink);
        assert_eq!(theme_mode(EffectiveTheme::Dark), ThemeMode::Dark);
        assert!(prefers_dark_frame(EffectiveTheme::Dark));
        assert!(!prefers_dark_frame(EffectiveTheme::Light));
    }

    #[test]
    fn light_palette_is_birch_paper() {
        let palette = palette_for(EffectiveTheme::Light);
        let expected = Tokens::get().palette(ThemeMode::Light);
        assert_eq!(palette.theme, EffectiveTheme::Light);
        assert_eq!(palette.palette, expected);
        assert_eq!(palette.window_tint, expected.bg);
        assert_eq!(palette.text_primary, expected.ink);
        assert_eq!(palette.window_tint.to_hex(), 0xF4F7_FCFF);
        assert_eq!(palette.text_primary.to_hex(), 0x0F17_2AFF);
        assert_eq!(theme_mode(EffectiveTheme::Light), ThemeMode::Light);
        // Light primary text must be dark (readable on the light canvas)
        // and the light canvas itself must be light — luminance check.
        let luminance = |c: Rgba| {
            let f = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
        };
        assert!(
            luminance(palette.window_tint) > 0.7,
            "light window tint must stay light"
        );
        assert!(
            luminance(palette.text_primary) < 0.1,
            "light primary text must stay dark"
        );
        assert_eq!(
            resolve_palette(ThemePreference::System, false),
            resolve_palette(ThemePreference::Light, true)
        );
    }

    #[test]
    fn controller_transitions_only_on_real_changes() {
        // Zero-flicker: version moves only when the effective theme does.
        let mut ctrl = AppearanceController::new(ThemePreference::System, true);
        assert_eq!(ctrl.effective(), EffectiveTheme::Dark);
        assert_eq!(ctrl.version(), 0);
        assert_eq!(ctrl.transitions(), 0);

        // Re-reporting the same system value is a no-op (no flicker).
        assert!(!ctrl.set_system_dark(true));
        assert_eq!(ctrl.version(), 0);
        assert_eq!(ctrl.transitions(), 0);

        // System flips -> light, one atomic transition.
        assert!(ctrl.set_system_dark(false));
        assert_eq!(ctrl.effective(), EffectiveTheme::Light);
        assert_eq!(ctrl.version(), 1);
        assert_eq!(ctrl.transitions(), 1);
        assert_eq!(
            ctrl.palette().window_tint,
            palette_for(EffectiveTheme::Light).window_tint
        );

        // Pinning dark while the system is light transitions back.
        assert!(ctrl.set_preference(ThemePreference::Dark));
        assert_eq!(ctrl.effective(), EffectiveTheme::Dark);
        assert_eq!(ctrl.version(), 2);

        // Re-selecting the same pin is a no-op (no flicker).
        assert!(!ctrl.set_preference(ThemePreference::Dark));
        assert_eq!(ctrl.version(), 2);

        // While pinned, system flips do not repaint.
        assert!(!ctrl.set_system_dark(true));
        assert_eq!(ctrl.effective(), EffectiveTheme::Dark);
        assert_eq!(ctrl.version(), 2);
        assert_eq!(ctrl.transitions(), 2);

        // Back to System picks up the (now dark) system value with no
        // change — still no flicker.
        assert!(!ctrl.set_preference(ThemePreference::System));
        assert_eq!(ctrl.effective(), EffectiveTheme::Dark);
        assert_eq!(ctrl.version(), 2);

        // Config-string path behaves identically.
        assert!(ctrl.set_preference_str("light"));
        assert_eq!(ctrl.effective(), EffectiveTheme::Light);
        assert_eq!(ctrl.version(), 3);
        assert!(ctrl.preference().is_light());
        assert!(!ctrl.set_preference_str("light"));
        assert_eq!(ctrl.version(), 3);
        // Unknown strings fall back to System.
        assert!(ctrl.set_preference_str("nope"));
        // System value is still dark=false from above? No: last system
        // report was true, so System resolves dark.
        assert_eq!(ctrl.effective(), EffectiveTheme::Dark);
        assert_eq!(ctrl.version(), 4);
    }

    #[test]
    fn setting_change_only_reacts_to_the_theme_broadcast() {
        use zug_platform::appearance::{IMMERSIVE_COLOR_SET, WM_SETTINGCHANGE};

        let mut ctrl = AppearanceController::new(ThemePreference::System, true);
        // Non-theme broadcast: ignored, even with a flipped system value.
        assert!(!ctrl.handle_setting_change(WM_SETTINGCHANGE, Some("Locale"), false));
        assert_eq!(ctrl.effective(), EffectiveTheme::Dark);
        assert!(ctrl.system_dark());
        assert_eq!(ctrl.version(), 0);
        // Non-setting-change message: ignored.
        assert!(!ctrl.handle_setting_change(0x000F, Some(IMMERSIVE_COLOR_SET), false));
        assert_eq!(ctrl.effective(), EffectiveTheme::Dark);
        // Theme broadcast with a flipped system value: one transition.
        assert!(ctrl.handle_setting_change(WM_SETTINGCHANGE, Some(IMMERSIVE_COLOR_SET), false));
        assert_eq!(ctrl.effective(), EffectiveTheme::Light);
        assert_eq!(ctrl.version(), 1);
        // Same broadcast again with the same value: no flicker.
        assert!(!ctrl.handle_setting_change(WM_SETTINGCHANGE, Some(IMMERSIVE_COLOR_SET), false));
        assert_eq!(ctrl.version(), 1);
        // Pinned: theme broadcasts still no-op.
        ctrl.set_preference(ThemePreference::Light);
        assert!(!ctrl.handle_setting_change(WM_SETTINGCHANGE, Some(IMMERSIVE_COLOR_SET), true));
        assert_eq!(ctrl.effective(), EffectiveTheme::Light);
    }

    #[test]
    fn live_change_never_repaints_for_non_theme_broadcasts() {
        let mut ctrl = AppearanceController::new(ThemePreference::System, true);
        assert!(!ctrl.handle_setting_change_live(0x000F, Some("ImmersiveColorSet")));
        assert!(!ctrl.handle_setting_change_live(0x001A, Some("Locale")));
        assert_eq!(ctrl.version(), 0);
        assert_eq!(
            AppearanceController::from_config("dark", true).effective(),
            EffectiveTheme::Dark
        );
        assert_eq!(
            AppearanceController::from_config("dark", false).effective(),
            EffectiveTheme::Dark
        );
    }
}
