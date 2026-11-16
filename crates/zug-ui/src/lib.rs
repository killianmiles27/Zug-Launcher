//! `zug-ui` — the only place colours, sizes and motion are defined.
//!
//! The values are loaded verbatim from `docs/spec/design-tokens.toml`
//! (`include_str!` + serde), so UI code must read [`Tokens`] instead of
//! hard-coding values (AGENTS.md §8). Editing the token file rebuilds this
//! crate, which keeps the spec and the pixels in sync.

mod color;
mod tokens;

pub use color::Rgba;
pub use tokens::{
    ColorTokens, GlassTokens, LayoutTokens, LintTokens, MotionTokens, ShadowTokens, SpringTokens,
    TokenError, Tokens, TypeStyle, TypeTokens,
};

/// The canonical design-token file, embedded at compile time.
pub const DESIGN_TOKENS_TOML: &str = include_str!("../../../docs/spec/design-tokens.toml");
