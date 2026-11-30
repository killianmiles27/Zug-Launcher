use std::fmt;

use serde::de::{self, Deserialize, Deserializer};

use crate::TokenError;

/// An sRGB colour with straight (non-premultiplied) alpha, as written in
/// `docs/spec/design-tokens.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self::new(0, 0, 0, 0);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parses `#RRGGBB` (opaque) or `#RRGGBBAA`. The leading `#` is required.
    pub fn parse(raw: &str) -> Result<Self, TokenError> {
        let hex = raw
            .strip_prefix('#')
            .ok_or_else(|| TokenError::new(format!("colour {raw:?} must start with '#'")))?;
        if hex.len() != 6 && hex.len() != 8 {
            return Err(TokenError::new(format!(
                "colour {raw:?} must be #RRGGBB or #RRGGBBAA"
            )));
        }
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(TokenError::new(format!(
                "colour {raw:?} contains a non-hex digit"
            )));
        }

        let byte = |offset: usize| {
            u8::from_str_radix(&hex[offset..offset + 2], 16)
                .map_err(|_| TokenError::new(format!("colour {raw:?} has an invalid byte")))
        };

        Ok(Self {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if hex.len() == 8 { byte(6)? } else { 0xFF },
        })
    }

    /// `0xRRGGBBAA`, the layout `gpui::rgba` and Win32 colour helpers expect.
    pub const fn to_hex(self) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | (self.a as u32)
    }

    /// Alpha in `0.0..=1.0`, for blend and shadow code.
    pub fn alpha_f32(self) -> f32 {
        f32::from(self.a) / 255.0
    }

    /// Straight-alpha composite of `self` over `backdrop` (the backdrop is
    /// treated as opaque, which is how surfaces stack in the launcher).
    pub fn over(self, backdrop: Self) -> Self {
        let alpha = self.alpha_f32();
        let mix = |fore: u8, back: u8| -> u8 {
            (alpha * f32::from(fore) + (1.0 - alpha) * f32::from(back)).round() as u8
        };
        Self::new(
            mix(self.r, backdrop.r),
            mix(self.g, backdrop.g),
            mix(self.b, backdrop.b),
            0xFF,
        )
    }

    /// WCAG 2.x relative luminance of the RGB channels (alpha ignored).
    pub fn relative_luminance(self) -> f32 {
        let channel = |value: u8| -> f32 {
            let c = f32::from(value) / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG 2.x contrast ratio of `self` drawn over `backdrop`.
    ///
    /// `self` is composited first, so a translucent tint is measured against
    /// what actually shows on screen. `backdrop` must already be opaque —
    /// flatten a translucent surface over what it sits on first
    /// (`accent_soft.over(card)`), because a translucent backdrop flattened
    /// over itself is not the colour the user sees.
    pub fn contrast_ratio_over(self, backdrop: Self) -> f32 {
        let fg = self.over(backdrop).relative_luminance();
        let bg = backdrop.over(backdrop).relative_luminance();
        let (light, dark) = if fg >= bg { (fg, bg) } else { (bg, fg) };
        (light + 0.05) / (dark + 0.05)
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "#{:02X}{:02X}{:02X}{:02X}",
            self.r, self.g, self.b, self.a
        )
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rgb_and_rgba_hex() {
        assert_eq!(
            Rgba::parse("#4C8DFF").unwrap(),
            Rgba::new(0x4C, 0x8D, 0xFF, 0xFF)
        );
        assert_eq!(
            Rgba::parse("#060A16B8").unwrap(),
            Rgba::new(0x06, 0x0A, 0x16, 0xB8)
        );
        assert_eq!(Rgba::parse("#060A16b8").unwrap().a, 0xB8);
    }

    #[test]
    fn rejects_malformed_hex() {
        for raw in ["4C8DFF", "#4C8DF", "#4C8DFF0", "#GGGGGG", "#4C8DFF00FF", ""] {
            assert!(
                Rgba::parse(raw).is_err(),
                "{raw:?} should not be a valid colour"
            );
        }
    }

    #[test]
    fn round_trips_through_to_hex() {
        let colour = Rgba::new(0x06, 0x0A, 0x16, 0xB8);
        assert_eq!(colour.to_hex(), 0x060A_16B8);
        assert_eq!(colour.to_string(), "#060A16B8");
        assert!((colour.alpha_f32() - 0.72).abs() < 0.01);
    }

    #[test]
    fn composites_straight_alpha_over_an_opaque_backdrop() {
        let white_half = Rgba::new(0xFF, 0xFF, 0xFF, 0x80);
        let over_black = white_half.over(Rgba::new(0, 0, 0, 0xFF));
        assert_eq!(over_black, Rgba::new(0x80, 0x80, 0x80, 0xFF));

        let opaque = Rgba::new(0x12, 0x34, 0x56, 0xFF);
        assert_eq!(opaque.over(Rgba::new(0xFF, 0xFF, 0xFF, 0xFF)), opaque);
    }

    #[test]
    fn contrast_ratio_matches_wcag_extremes() {
        let black = Rgba::new(0, 0, 0, 0xFF);
        let white = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);
        assert!((white.contrast_ratio_over(black) - 21.0).abs() < 0.01);
        assert!((black.contrast_ratio_over(black) - 1.0).abs() < 0.001);
        assert!((white.contrast_ratio_over(white) - 1.0).abs() < 0.001);
        // Order does not matter: the ratio is symmetric.
        assert!(
            (black.contrast_ratio_over(white) - white.contrast_ratio_over(black)).abs() < 0.001
        );
    }
}
