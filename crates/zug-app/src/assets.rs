//! Embedded SVG assets (DESK-03).
//!
//! The Zugspitze glyph ships verbatim from `assets/zug-glyph.svg` and is
//! served to GPUI via this [`gpui::AssetSource`], so
//! `gpui::svg().path("zug-glyph.svg")` paints the crisp vector logo
//! without a file at runtime. Headless unit tests use GPUI's empty
//! `()` source, where the SVG element sizes to its box and paints
//! nothing — still no `"Z"` letter anywhere.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Asset path the view requests (`gpui::svg().path(...)`).
pub const GLYPH_PATH: &str = "zug-glyph.svg";

/// The glyph SVG bytes, embedded at compile time.
pub const GLYPH_SVG: &[u8] = include_bytes!("../../../assets/zug-glyph.svg");

/// GPUI asset source serving the embedded Zug glyph.
#[derive(Clone, Copy, Debug, Default)]
pub struct ZugAssets;

impl AssetSource for ZugAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == GLYPH_PATH || path.ends_with("/zug-glyph.svg") {
            return Ok(Some(Cow::Borrowed(GLYPH_SVG)));
        }
        Ok(None)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.is_empty() || path == "." {
            return Ok(vec![SharedString::from(GLYPH_PATH)]);
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_the_embedded_glyph_only() {
        let assets = ZugAssets;
        let loaded = assets.load(GLYPH_PATH).expect("load must succeed");
        let bytes = loaded.expect("glyph must be present");
        assert!(!bytes.is_empty(), "embedded SVG must not be empty");
        assert_eq!(bytes.as_ref(), GLYPH_SVG);
        assert!(
            std::str::from_utf8(bytes.as_ref())
                .expect("glyph is utf-8")
                .contains("<svg"),
            "glyph bytes are the Zug SVG"
        );
        assert!(assets.load("missing.svg").expect("load").is_none());
        assert_eq!(
            assets.list("").expect("list"),
            vec![SharedString::from(GLYPH_PATH)]
        );
        assert!(assets.list("other").expect("list").is_empty());
    }
}
