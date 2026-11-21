//! Embedded SVG assets (DESK-03, UI-POLISH).
//!
//! The Zugspitze glyph ships verbatim from `assets/zug-glyph.svg` and the
//! UI icon set ships from `assets/icons/*.svg` (24×24 `currentColor` line
//! icons). Both are embedded at compile time and served to GPUI via this
//! [`gpui::AssetSource`], so `gpui::svg().path("zug-glyph.svg")` and
//! `gpui::svg().path("icons/sparkles.svg")` paint crisp vectors without a
//! file at runtime. Headless unit tests use GPUI's empty `()` source,
//! where the SVG element sizes to its box and paints nothing — still no
//! `"Z"` letter anywhere.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Asset path the view requests for the glyph (`gpui::svg().path(...)`).
pub const GLYPH_PATH: &str = "zug-glyph.svg";

/// The glyph SVG bytes, embedded at compile time.
pub const GLYPH_SVG: &[u8] = include_bytes!("../../../assets/zug-glyph.svg");

/// Every embedded UI icon: (asset path, SVG bytes), from `assets/icons/`.
pub const ICONS: &[(&str, &[u8])] = &[
    (
        "icons/arrow-left.svg",
        include_bytes!("../../../assets/icons/arrow-left.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../../../assets/icons/search.svg"),
    ),
    (
        "icons/sparkles.svg",
        include_bytes!("../../../assets/icons/sparkles.svg"),
    ),
    (
        "icons/clipboard.svg",
        include_bytes!("../../../assets/icons/clipboard.svg"),
    ),
    (
        "icons/folder.svg",
        include_bytes!("../../../assets/icons/folder.svg"),
    ),
    (
        "icons/file.svg",
        include_bytes!("../../../assets/icons/file.svg"),
    ),
    (
        "icons/settings.svg",
        include_bytes!("../../../assets/icons/settings.svg"),
    ),
    (
        "icons/command.svg",
        include_bytes!("../../../assets/icons/command.svg"),
    ),
    (
        "icons/app-grid.svg",
        include_bytes!("../../../assets/icons/app-grid.svg"),
    ),
    (
        "icons/calculator.svg",
        include_bytes!("../../../assets/icons/calculator.svg"),
    ),
    (
        "icons/window-split.svg",
        include_bytes!("../../../assets/icons/window-split.svg"),
    ),
    (
        "icons/link.svg",
        include_bytes!("../../../assets/icons/link.svg"),
    ),
    (
        "icons/snippet.svg",
        include_bytes!("../../../assets/icons/snippet.svg"),
    ),
    (
        "icons/emoji.svg",
        include_bytes!("../../../assets/icons/emoji.svg"),
    ),
    (
        "icons/display.svg",
        include_bytes!("../../../assets/icons/display.svg"),
    ),
    (
        "icons/audio.svg",
        include_bytes!("../../../assets/icons/audio.svg"),
    ),
    (
        "icons/system.svg",
        include_bytes!("../../../assets/icons/system.svg"),
    ),
    (
        "icons/keyboard.svg",
        include_bytes!("../../../assets/icons/keyboard.svg"),
    ),
    (
        "icons/cloud.svg",
        include_bytes!("../../../assets/icons/cloud.svg"),
    ),
    (
        "icons/globe.svg",
        include_bytes!("../../../assets/icons/globe.svg"),
    ),
    (
        "icons/puzzle.svg",
        include_bytes!("../../../assets/icons/puzzle.svg"),
    ),
    (
        "icons/info.svg",
        include_bytes!("../../../assets/icons/info.svg"),
    ),
    (
        "icons/moon.svg",
        include_bytes!("../../../assets/icons/moon.svg"),
    ),
    (
        "icons/power.svg",
        include_bytes!("../../../assets/icons/power.svg"),
    ),
    (
        "icons/refresh.svg",
        include_bytes!("../../../assets/icons/refresh.svg"),
    ),
    (
        "icons/gamepad.svg",
        include_bytes!("../../../assets/icons/gamepad.svg"),
    ),
    (
        "icons/code.svg",
        include_bytes!("../../../assets/icons/code.svg"),
    ),
    (
        "icons/target.svg",
        include_bytes!("../../../assets/icons/target.svg"),
    ),
    (
        "icons/shield.svg",
        include_bytes!("../../../assets/icons/shield.svg"),
    ),
    (
        "icons/provider-opencode-go.svg",
        include_bytes!("../../../assets/icons/provider-opencode-go.svg"),
    ),
    (
        "icons/provider-openrouter.svg",
        include_bytes!("../../../assets/icons/provider-openrouter.svg"),
    ),
    (
        "icons/provider-openai-codex.svg",
        include_bytes!("../../../assets/icons/provider-openai-codex.svg"),
    ),
    (
        "icons/provider-ollama.svg",
        include_bytes!("../../../assets/icons/provider-ollama.svg"),
    ),
    (
        "icons/provider-anthropic.svg",
        include_bytes!("../../../assets/icons/provider-anthropic.svg"),
    ),
    (
        "icons/provider-mistral.svg",
        include_bytes!("../../../assets/icons/provider-mistral.svg"),
    ),
    (
        "icons/provider-command-code.svg",
        include_bytes!("../../../assets/icons/provider-command-code.svg"),
    ),
    (
        "icons/provider-custom.svg",
        include_bytes!("../../../assets/icons/provider-custom.svg"),
    ),
];

/// GPUI asset source serving the embedded Zug glyph and icon set.
#[derive(Clone, Copy, Debug, Default)]
pub struct ZugAssets;

impl AssetSource for ZugAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == GLYPH_PATH || path.ends_with("/zug-glyph.svg") {
            return Ok(Some(Cow::Borrowed(GLYPH_SVG)));
        }
        for (asset_path, bytes) in ICONS {
            if path == *asset_path || path.ends_with(*asset_path) {
                return Ok(Some(Cow::Borrowed(*bytes)));
            }
        }
        Ok(None)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.is_empty() || path == "." {
            let mut assets = vec![SharedString::from(GLYPH_PATH)];
            assets.extend(
                ICONS
                    .iter()
                    .map(|(asset_path, _)| SharedString::from(*asset_path)),
            );
            return Ok(assets);
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_the_embedded_glyph_and_icons() {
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

        let listed = assets.list("").expect("list");
        assert_eq!(listed.first().map(|s| s.as_str()), Some(GLYPH_PATH));
        assert_eq!(
            listed.len(),
            1 + ICONS.len(),
            "list must serve the glyph plus every icon"
        );
        assert!(assets.list("other").expect("list").is_empty());
    }

    #[test]
    fn every_embedded_icon_is_non_empty_svg_bytes() {
        let assets = ZugAssets;
        let mut seen = std::collections::HashSet::new();
        for (path, embedded) in ICONS {
            assert!(seen.insert(*path), "duplicate asset path {path}");
            let loaded = assets
                .load(path)
                .expect("load must succeed")
                .expect("icon must be present");
            assert_eq!(loaded.as_ref(), *embedded, "{path} serves its bytes");
            assert!(!loaded.is_empty(), "{path} must not be empty");
            let text = std::str::from_utf8(loaded.as_ref()).expect("icon is utf-8");
            assert!(
                text.starts_with("<svg") && text.contains("</svg>"),
                "{path} must be a whole <svg> document"
            );
            assert!(
                text.contains("viewBox=\"0 0 24 24\""),
                "{path} must use the 24x24 icon viewBox"
            );
            assert!(
                text.contains("currentColor"),
                "{path} must tint via currentColor"
            );
            assert!(
                assets.list("").expect("list").iter().any(|p| p == path),
                "{path} must appear in list"
            );
        }
        assert_eq!(ICONS.len(), 37, "the full icon set must ship");
    }
}
