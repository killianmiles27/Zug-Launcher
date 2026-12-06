//! `zug-ui` — the only place colours, sizes and motion are defined.
//!
//! The values are loaded verbatim from `docs/spec/design-tokens.toml`
//! (`include_str!` + serde), so UI code must read [`Tokens`] instead of
//! hard-coding values (AGENTS.md §8). Editing the token file rebuilds this
//! crate, which keeps the spec and the pixels in sync.
//!
//! Two themes ship: **Birch Paper** (light, the default — [`ThemeMode::Light`])
//! and **Moonlit Pine** (dark). Views paint from [`active_palette`] /
//! [`Tokens::palette`], and [`set_active_theme`] switches the process-wide
//! mode; no view has to know a hex value.

mod color;
mod tokens;

pub use color::Rgba;
pub use tokens::{
    active_palette, active_theme, set_active_theme, toggle_active_theme, ColorTokens,
    DarkColorTokens, GlassTokens, LayoutTokens, LightColorTokens, LintTokens, MotionTokens,
    RadiiTokens, ResolvedPalette, ShadowTokens, SpringTokens, StudioDarkTokens, ThemeMode,
    ThemeTestGuard, TokenError, Tokens, TypeStyle, TypeTokens,
};

/// The canonical design-token file, embedded at compile time.
pub const DESIGN_TOKENS_TOML: &str = include_str!("../../../docs/spec/design-tokens.toml");
