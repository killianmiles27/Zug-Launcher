//! SRCH-14 — Color detection & conversion.
//!
//! Raycast parity (`docs/spec/features/SRCH-14.md`): typing a color
//! (`#hex`, `rgb(…)`, `hsl(…)`, `oklch(…)`) previews it and offers
//! "copy as …" rows for the other formats. Same, plus Rust / WinUI /
//! CSS-var copy forms and a screen color picker command.
//!
//! * [`detect_color`] — classifies the raw query as [`DetectedColor`]
//!   or `None`. Parsing is [`csscolorparser::parse`]; detection is
//!   gated to the spec forms (`#…`, `rgb(…)`, `rgba(…)`, `hsl(…)`,
//!   `hsla(…)`, `oklch(…)`, `oklcha(…)`) so plain words, named colors
//!   (`red`) and domains never surface color rows. HSL/OKLCH strings
//!   are rendered through [`palette`] (`Srgb` -> `Hsl` / `Oklch`), so
//!   the two crates cannot drift.
//! * [`ColorConversions`] — every copy form of one color: Hex, RGB,
//!   HSL, OKLCH, Rust `Rgba`, WinUI `Color.FromArgb`, CSS var.
//! * [`color_actions`] — [`SearchItem`] copy rows for a detected
//!   color, one per format; [`prepend_color_actions`] leads a ranked
//!   list with them on color queries (same glue shape as
//!   [`crate::urls`]).
//! * [`pick_screen_color`] — the screen picker: `GetPixel` gated by
//!   dry-run ([`zug_platform::skip_if_dry_run`]). In lab/dry-run it
//!   records `GetPixel x=… y=…` and returns the deterministic
//!   [`PICKER_FIXTURE`] color without touching the screen; the real
//!   `GetPixel` read lives in `zug-platform` behind
//!   [`pick_screen_color_with_sampler`].
//!
//! [`skip_if_dry_run`]: zug_platform::skip_if_dry_run

use std::io;

use csscolorparser::parse;
use palette::{FromColor, Hsl, Oklch, Srgb};

use crate::item::{ItemKind, SearchItem};
use crate::rank::ScoredItem;
use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};

/// Stable id of the "copy as hex" action.
pub const COLOR_COPY_HEX_ID: &str = "color-copy-hex";
/// Stable id of the "copy as rgb" action.
pub const COLOR_COPY_RGB_ID: &str = "color-copy-rgb";
/// Stable id of the "copy as hsl" action.
pub const COLOR_COPY_HSL_ID: &str = "color-copy-hsl";
/// Stable id of the "copy as oklch" action.
pub const COLOR_COPY_OKLCH_ID: &str = "color-copy-oklch";
/// Stable id of the "copy as rust rgba" action.
pub const COLOR_COPY_RUST_ID: &str = "color-copy-rust-rgba";
/// Stable id of the "copy as winui" action.
pub const COLOR_COPY_WINUI_ID: &str = "color-copy-winui";
/// Stable id of the "copy as css var" action.
pub const COLOR_COPY_CSS_VAR_ID: &str = "color-copy-css-var";
/// Stable id of the screen picker command.
pub const PICK_SCREEN_COLOR_ID: &str = "pick-screen-color";

/// Deterministic color returned by the picker in dry-run ([`pick_screen_color`]).
///
/// Glacier blue `#4C8DFF` (`docs/spec/design-tokens.toml`) at full opacity,
/// so lab snapshots are stable.
pub const PICKER_FIXTURE: DetectedColor = DetectedColor {
    r: 0x4C,
    g: 0x8D,
    b: 0xFF,
    a: 1.0,
};

/// One copyable color: sRGB channels `0..=255` plus alpha `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetectedColor {
    /// Red channel `0..=255`.
    pub r: u8,
    /// Green channel `0..=255`.
    pub g: u8,
    /// Blue channel `0..=255`.
    pub b: u8,
    /// Alpha `0.0..=1.0` (`1.0` opaque).
    pub a: f32,
}

impl DetectedColor {
    /// Builds from `0..=255` channels and `0.0..=1.0` alpha (clamped).
    pub fn new(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r,
            g,
            b,
            a: a.clamp(0.0, 1.0),
        }
    }

    /// Alpha on the `0..=255` scale (WinUI / Rust `Rgba` form).
    pub fn alpha_255(&self) -> u8 {
        (self.a * 255.0 + 0.5) as u8
    }

    /// The [`palette::Srgb`] view of this color (alpha ignored).
    fn srgb(&self) -> Srgb<f32> {
        Srgb::new(
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
        )
    }

    /// Every copy form of this color.
    pub fn conversions(&self) -> ColorConversions {
        let srgb = self.srgb();
        let hsl = Hsl::from_color(srgb);
        let oklch = Oklch::from_color(srgb);
        let hsl_hue: f32 = hsl.hue.into_degrees();
        let oklch_hue: f32 = oklch.hue.into_degrees();
        let (r, g, b) = (self.r, self.g, self.b);
        let alpha = self.alpha_255();
        let alpha_css = format_alpha(self.a);
        ColorConversions {
            hex: if alpha < 255 {
                format!("#{r:02x}{g:02x}{b:02x}{alpha:02x}")
            } else {
                format!("#{r:02x}{g:02x}{b:02x}")
            },
            rgb: if alpha < 255 {
                format!("rgba({r}, {g}, {b}, {alpha_css})")
            } else {
                format!("rgb({r}, {g}, {b})")
            },
            hsl: if alpha < 255 {
                format!(
                    "hsla({:.0}, {:.0}%, {:.0}%, {alpha_css})",
                    hsl_hue,
                    hsl.saturation * 100.0,
                    hsl.lightness * 100.0
                )
            } else {
                format!(
                    "hsl({:.0}, {:.0}%, {:.0}%)",
                    hsl_hue,
                    hsl.saturation * 100.0,
                    hsl.lightness * 100.0
                )
            },
            oklch: if alpha < 255 {
                format!(
                    "oklch({:.3} {:.3} {:.0} / {alpha_css})",
                    oklch.l, oklch.chroma, oklch_hue
                )
            } else {
                format!("oklch({:.3} {:.3} {:.0})", oklch.l, oklch.chroma, oklch_hue)
            },
            rust_rgba: format!("Rgba({r}, {g}, {b}, {alpha})"),
            winui: format!("Color.FromArgb({alpha}, {r}, {g}, {b})"),
            css_var: format!("--zug-color: {};", self.conversions_hex()),
        }
    }

    fn conversions_hex(&self) -> String {
        let alpha = self.alpha_255();
        if alpha < 255 {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, alpha)
        } else {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        }
    }
}

/// Every copy form of one color (the "Copy as …" row targets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorConversions {
    /// `#rrggbb` (`#rrggbbaa` with alpha).
    pub hex: String,
    /// `rgb(r, g, b)` (`rgba(…)` with alpha).
    pub rgb: String,
    /// `hsl(h, s%, l%)` (`hsla(…)` with alpha).
    pub hsl: String,
    /// `oklch(l c h)` (`… / a` with alpha).
    pub oklch: String,
    /// `Rgba(r, g, b, a)` with `a` on the `0..=255` scale.
    pub rust_rgba: String,
    /// `Color.FromArgb(a, r, g, b)` with `a` on the `0..=255` scale.
    pub winui: String,
    /// `--zug-color: #rrggbb;`
    pub css_var: String,
}

fn format_alpha(a: f32) -> String {
    let trimmed = format!("{:.2}", a.clamp(0.0, 1.0));
    trimmed
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

/// Spec-form gate for [`detect_color`]: `#…`, `rgb(`/`rgba(`, `hsl(`/
/// `hsla(`, `oklch(`/`oklcha(` (case-insensitive, trimmed).
fn has_color_form(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('#') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    ["rgb(", "rgba(", "hsl(", "hsla(", "oklch(", "oklcha("]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Classifies `query` as a color in one of the spec forms.
///
/// Returns `None` for plain words, named colors, malformed values
/// (`#xyz`, `rgb(255, 0)`) and empty input.
pub fn detect_color(query: &str) -> Option<DetectedColor> {
    if !has_color_form(query) {
        return None;
    }
    let parsed = parse(query.trim()).ok()?;
    let [r, g, b, a] = parsed.to_array();
    let r8 = (r * 255.0 + 0.5) as u8;
    let g8 = (g * 255.0 + 0.5) as u8;
    let b8 = (b * 255.0 + 0.5) as u8;
    Some(DetectedColor::new(r8, g8, b8, a))
}

/// Whether `query` is a color query (see [`detect_color`]).
pub fn is_color_query(query: &str) -> bool {
    detect_color(query).is_some()
}

/// The screen picker command row.
pub fn pick_screen_color_row() -> SearchItem {
    SearchItem::new(PICK_SCREEN_COLOR_ID, "Pick screen color", ItemKind::Command)
        .subtitle("Sample a color from the screen (GetPixel)")
        .keywords([
            "pick".to_owned(),
            "screen".to_owned(),
            "color".to_owned(),
            "picker".to_owned(),
            "getpixel".to_owned(),
        ])
        .frecency(0.0)
        .popularity_prior(0.05)
}

/// "Copy as …" [`SearchItem`]s for `color`, one per format.
pub fn color_actions(color: &DetectedColor) -> Vec<SearchItem> {
    let conv = color.conversions();
    vec![
        SearchItem::new(
            COLOR_COPY_HEX_ID,
            format!("Copy as Hex: {}", conv.hex),
            ItemKind::Command,
        )
        .subtitle("Copy the hex value")
        .keywords(["copy".to_owned(), "hex".to_owned()])
        .popularity_prior(0.05),
        SearchItem::new(
            COLOR_COPY_RGB_ID,
            format!("Copy as RGB: {}", conv.rgb),
            ItemKind::Command,
        )
        .subtitle("Copy the rgb value")
        .keywords(["copy".to_owned(), "rgb".to_owned()])
        .popularity_prior(0.05),
        SearchItem::new(
            COLOR_COPY_HSL_ID,
            format!("Copy as HSL: {}", conv.hsl),
            ItemKind::Command,
        )
        .subtitle("Copy the hsl value")
        .keywords(["copy".to_owned(), "hsl".to_owned()])
        .popularity_prior(0.05),
        SearchItem::new(
            COLOR_COPY_OKLCH_ID,
            format!("Copy as OKLCH: {}", conv.oklch),
            ItemKind::Command,
        )
        .subtitle("Copy the oklch value")
        .keywords(["copy".to_owned(), "oklch".to_owned()])
        .popularity_prior(0.05),
        SearchItem::new(
            COLOR_COPY_RUST_ID,
            format!("Copy as Rust: {}", conv.rust_rgba),
            ItemKind::Command,
        )
        .subtitle("Copy the Rust Rgba value")
        .keywords(["copy".to_owned(), "rust".to_owned(), "rgba".to_owned()])
        .popularity_prior(0.05),
        SearchItem::new(
            COLOR_COPY_WINUI_ID,
            format!("Copy as WinUI: {}", conv.winui),
            ItemKind::Command,
        )
        .subtitle("Copy the WinUI Color value")
        .keywords(["copy".to_owned(), "winui".to_owned(), "fromargb".to_owned()])
        .popularity_prior(0.05),
        SearchItem::new(
            COLOR_COPY_CSS_VAR_ID,
            format!("Copy as CSS var: {}", conv.css_var),
            ItemKind::Command,
        )
        .subtitle("Copy the CSS variable")
        .keywords(["copy".to_owned(), "css".to_owned(), "var".to_owned()])
        .popularity_prior(0.05),
    ]
}

fn color_scored(item: SearchItem) -> ScoredItem {
    let frecency = (item.frecency as f64 * 0.35).min(0.35);
    ScoredItem {
        item: item.clone(),
        breakdown: ScoreBreakdown {
            total: 0.9 + item.kind.type_prior(),
            tier: 1,
            match_score: 1.0,
            field: FieldKind::Title,
            field_weight: 0.90,
            position_bonus: 0.25,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty: 0.0,
            frecency,
            query_learning: 0.0,
            type_prior: item.kind.type_prior(),
            popularity_prior: item.popularity_prior as f64,
            vendor_penalty: 0.0,
            sensitivity_min: Sensitivity::Medium.min_score(),
        },
    }
}

/// Prepends color copy actions for `query` to `ranked` (color queries
/// only; otherwise `ranked` is returned unchanged).
pub fn prepend_color_actions(ranked: Vec<ScoredItem>, query: &str) -> Vec<ScoredItem> {
    let Some(color) = detect_color(query) else {
        return ranked;
    };
    let mut out: Vec<ScoredItem> = color_actions(&color)
        .into_iter()
        .map(color_scored)
        .collect();
    out.extend(ranked);
    out
}

/// Samples the screen at `(x, y)` with the caller's `sampler`.
///
/// The sampler stands in for the real `GetPixel` read in
/// `zug-platform`; behavior is identical to [`pick_screen_color`]
/// (dry-run records `GetPixel` and returns [`PICKER_FIXTURE`]
/// without calling the sampler). Unit tests inject a pure sampler.
pub fn pick_screen_color_with_sampler(
    x: i32,
    y: i32,
    sampler: impl FnOnce(i32, i32) -> DetectedColor,
) -> io::Result<DetectedColor> {
    if zug_platform::skip_if_dry_run("GetPixel", format!("x={x} y={y} screen=primary")) {
        return Ok(PICKER_FIXTURE);
    }
    Ok(sampler(x, y))
}

/// Samples the screen at `(x, y)` via `GetPixel` ([`pick_screen_color_with_sampler`]).
///
/// In lab/dry-run this records `GetPixel` and returns
/// [`PICKER_FIXTURE`]. Outside dry-run the real `GetPixel` read is
/// supplied by `zug-platform`; this crate has no Win32 dependency, so
/// the non-dry-run path returns an error instead of silently sampling
/// the wrong thing (see [`pick_screen_color_with_sampler`].
pub fn pick_screen_color(x: i32, y: i32) -> io::Result<DetectedColor> {
    if zug_platform::skip_if_dry_run("GetPixel", format!("x={x} y={y} screen=primary")) {
        return Ok(PICKER_FIXTURE);
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "GetPixel requires the zug-platform sampler outside dry-run",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_forms_detect_and_convert() {
        let hex = detect_color("#4C8DFF").expect("hex");
        assert_eq!((hex.r, hex.g, hex.b, hex.a), (0x4C, 0x8D, 0xFF, 1.0));
        assert_eq!(hex.conversions().hex, "#4c8dff");

        let rgb = detect_color("rgb(76, 141, 255)").expect("rgb");
        assert_eq!(rgb, hex);
        let rgb_space = detect_color("rgb(76 141 255)").expect("space rgb");
        assert_eq!(rgb_space, hex);

        let hsl = detect_color("hsl(218, 100%, 65%)").expect("hsl");
        assert!(
            (i32::from(hsl.r) - 0x4C).abs() <= 2
                && (i32::from(hsl.g) - 0x8D).abs() <= 2
                && (i32::from(hsl.b) - 0xFF).abs() <= 2,
            "hsl -> {hsl:?}"
        );
        let oklch = detect_color("oklch(0.706 0.152 247)").expect("oklch");
        assert!(
            oklch.r != 0 || oklch.g != 0 || oklch.b != 0,
            "non-empty color"
        );

        for bad in [
            "red",
            "blue",
            "arc",
            "",
            "   ",
            "#xyz",
            "rgb(255, 0)",
            "open red",
        ] {
            assert!(detect_color(bad).is_none(), "{bad:?} must not be a color");
            assert!(!is_color_query(bad));
        }
    }

    #[test]
    fn conversions_round_trip_through_palette() {
        let color = DetectedColor::new(0x4C, 0x8D, 0xFF, 1.0);
        let conv = color.conversions();
        assert_eq!(conv.rust_rgba, "Rgba(76, 141, 255, 255)");
        assert_eq!(conv.winui, "Color.FromArgb(255, 76, 141, 255)");
        assert_eq!(conv.css_var, "--zug-color: #4c8dff;");
        assert!(conv.hsl.starts_with("hsl("), "{}", conv.hsl);
        assert!(conv.oklch.starts_with("oklch("), "{}", conv.oklch);
        // HSL/OKLCH strings must re-parse to (nearly) the same color.
        let back_hsl = detect_color(&conv.hsl).expect("hsl round trip");
        assert!(
            (i32::from(back_hsl.r) - 0x4C).abs() <= 2
                && (i32::from(back_hsl.g) - 0x8D).abs() <= 2
                && (i32::from(back_hsl.b) - 0xFF).abs() <= 2,
            "hsl {:?} -> {back_hsl:?}",
            conv.hsl
        );
        let back_oklch = detect_color(&conv.oklch).expect("oklch round trip");
        assert!(
            (i32::from(back_oklch.r) - 0x4C).abs() <= 3
                && (i32::from(back_oklch.g) - 0x8D).abs() <= 3
                && (i32::from(back_oklch.b) - 0xFF).abs() <= 3,
            "oklch {:?} -> {back_oklch:?}",
            conv.oklch
        );
        // Alpha is carried through hex and rgb.
        let translucent = DetectedColor::new(255, 0, 0, 0.5).conversions();
        assert_eq!(translucent.hex, "#ff000080");
        assert!(
            translucent.rgb.starts_with("rgba(255, 0, 0,"),
            "{}",
            translucent.rgb
        );
        assert!(translucent.hsl.starts_with("hsla("), "{}", translucent.hsl);
    }

    #[test]
    fn color_actions_lead_a_color_query_but_not_plain() {
        let ranked = vec![ScoredItem {
            item: SearchItem::new("arc", "Arc", ItemKind::App),
            breakdown: ScoreBreakdown {
                total: 0.50,
                tier: 2,
                match_score: 0.50,
                field: FieldKind::Title,
                field_weight: 0.90,
                position_bonus: 0.0,
                typo_penalty: 0.0,
                gap_penalty: 0.0,
                length_penalty: 0.0,
                frecency: 0.0,
                query_learning: 0.0,
                type_prior: 0.10,
                popularity_prior: 0.0,
                vendor_penalty: 0.0,
                sensitivity_min: 0.40,
            },
        }];
        let prepended = prepend_color_actions(ranked.clone(), "#ff0000");
        assert_eq!(prepended.len(), 8);
        assert_eq!(prepended[0].item.id, COLOR_COPY_HEX_ID);
        assert!(prepended[0].item.title.contains("#ff0000"));
        assert_eq!(prepended[7].title(), "Arc");
        let unchanged = prepend_color_actions(ranked, "arc");
        assert_eq!(unchanged.len(), 1);
    }

    #[test]
    fn picker_is_dry_run_only_in_lab() {
        let _guard = crate::SEARCH_LAB_SWITCH.lock().expect("lab switch mutex");
        zug_platform::set_lab_mode(true);
        assert!(zug_platform::dry_run_enabled());
        zug_platform::log().clear();
        let picked = pick_screen_color(10, 20).expect("dry-run pick");
        assert_eq!(picked, PICKER_FIXTURE);
        let sampled =
            pick_screen_color_with_sampler(1, 2, |_x, _y| DetectedColor::new(1, 2, 3, 1.0));
        assert_eq!(sampled.expect("dry-run sampler"), PICKER_FIXTURE);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].api, "GetPixel");
        assert!(entries[0].detail.contains("x=10"));
        assert!(entries[0].detail.contains("y=20"));
        zug_platform::log().clear();
        set_lab_mode_and_pick_without_dry_run();
        assert!(pick_screen_color_row().id == PICK_SCREEN_COLOR_ID);
    }

    fn set_lab_mode_and_pick_without_dry_run() {
        zug_platform::set_lab_mode(false);
        // Outside dry-run there is no sampler: an error, never a sample.
        assert!(pick_screen_color(0, 0).is_err());
    }
}
