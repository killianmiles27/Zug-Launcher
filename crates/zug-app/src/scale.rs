//! CORE-11 — interface size (S / M / L) and free 90–130% scaling.
//!
//! Three presets plus a continuous slider, all deriving from **one**
//! scale token ([`scale_factor`], `pct / 100`):
//!
//! * **Presets** ([`InterfaceSize`]): `Small = 90`, `Medium = 100`,
//!   `Large = 120` — the Raycast three-size parity target inside the
//!   spec's 90–130% range.
//! * **Free scale** ([`clamp_scale_pct`]): any integer percent is
//!   clamped to 90–130; [`ScaledMetrics`] derives *every* layout and
//!   type metric from that one factor (`token * factor`), from the
//!   750×474 window down to font sizes and spacing steps.
//!
//! At 100% ([`ScaledMetrics::for_scale(100)`]) every derived value is
//! exactly the token file's value. Lab's layout dump stays at 100%
//! scale, so scenarios remain lint-clean; the scaled metrics feed the
//! coordinator's settings wiring (`config.interface_scale_pct` maps
//! through [`from_config_pct`], which clamps the config's wider 50–200
//! range onto the launcher's 90–130 range).
//!
//! Nothing here reads the wall clock or the registry: it is pure math
//! over [`Tokens::get`], so it is testable on any host.

use zug_ui::Tokens;

// ── Range ──

/// Minimum interface scale, percent.
pub const SCALE_MIN_PCT: u32 = 90;
/// Maximum interface scale, percent.
pub const SCALE_MAX_PCT: u32 = 130;

// ── Presets ──

/// The three Raycast interface sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InterfaceSize {
    /// Small (90%).
    Small,
    /// Medium (100%).
    #[default]
    Medium,
    /// Large (120%).
    Large,
}

impl InterfaceSize {
    /// Every preset in size order.
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    /// Scale percent for this preset (90 / 100 / 120).
    pub fn scale_pct(self) -> u32 {
        match self {
            Self::Small => 90,
            Self::Medium => 100,
            Self::Large => 120,
        }
    }

    /// Scale factor for this preset (0.90 / 1.00 / 1.20).
    pub fn factor(self) -> f32 {
        self.scale_pct() as f32 / 100.0
    }

    /// Short label (`S`, `M`, `L`).
    pub fn short(self) -> &'static str {
        match self {
            Self::Small => "S",
            Self::Medium => "M",
            Self::Large => "L",
        }
    }

    /// Long label (`Small`, `Medium`, `Large`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }

    /// Parses `S`/`M`/`L`, `small`/`medium`/`large` and `90`/`100`/`120`
    /// (case-insensitive, trimmed). `None` for unknown values.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        match raw.as_str() {
            "s" | "small" | "90" | "90%" => Some(Self::Small),
            "m" | "medium" | "100" | "100%" => Some(Self::Medium),
            "l" | "large" | "120" | "120%" => Some(Self::Large),
            _ => None,
        }
    }
}

// ── Clamp / factor ──

/// Clamps `pct` onto the launcher's 90–130% range.
pub fn clamp_scale_pct(pct: u32) -> u32 {
    pct.clamp(SCALE_MIN_PCT, SCALE_MAX_PCT)
}

/// Clamps a signed value (config/slider math) onto 90–130%.
pub fn clamp_scale_pct_i32(pct: i32) -> u32 {
    pct.clamp(SCALE_MIN_PCT as i32, SCALE_MAX_PCT as i32) as u32
}

/// Scale factor for a percent (`clamp_scale_pct(pct) / 100`).
pub fn scale_factor(pct: u32) -> f32 {
    clamp_scale_pct(pct) as f32 / 100.0
}

/// Scale factor for a preset.
pub fn scale_factor_for(size: InterfaceSize) -> f32 {
    size.factor()
}

/// Nearest preset for a percent: `< 95` is `Small`, `< 110` is
/// `Medium`, otherwise `Large` (midpoints between 90/100 and 100/120).
pub fn nearest_preset(pct: u32) -> InterfaceSize {
    let pct = clamp_scale_pct(pct);
    if pct < 95 {
        InterfaceSize::Small
    } else if pct < 110 {
        InterfaceSize::Medium
    } else {
        InterfaceSize::Large
    }
}

/// Percent for a preset (inverse of [`nearest_preset`] at the exact values).
pub fn scale_for_preset(size: InterfaceSize) -> u32 {
    size.scale_pct()
}

// ── Derived metrics ──

/// Every layout/type metric at one scale, derived as `token * factor`.
///
/// At 100% this is exactly the token file. Scaled values are logical px
/// at the scaled size (ui-lint validates lab at 100% only).
#[derive(Clone, Debug, PartialEq)]
pub struct ScaledMetrics {
    /// The clamped percent this was derived from.
    pub scale_pct: u32,
    /// `scale_pct / 100`.
    pub factor: f32,
    /// Window width.
    pub window_width: f32,
    /// Window height.
    pub window_height: f32,
    /// Compact bar height.
    pub compact_height: f32,
    /// Window corner radius.
    pub window_radius: f32,
    /// Search bar height.
    pub search_bar_height: f32,
    /// Logo slot edge.
    pub logo_size: f32,
    /// Result row height.
    pub row_height: f32,
    /// Row icon slot edge.
    pub row_icon: f32,
    /// Row corner radius.
    pub row_radius: f32,
    /// Footer height.
    pub footer_height: f32,
    /// Favorites strip height.
    pub favorites_strip: f32,
    /// Minimum hit target.
    pub min_hit_target: f32,
    /// Search input font size.
    pub search_input_size: f32,
    /// Row title font size.
    pub row_title_size: f32,
    /// Row subtitle font size.
    pub row_subtitle_size: f32,
    /// Section header font size.
    pub section_header_size: f32,
    /// Type tag font size.
    pub type_tag_size: f32,
    /// Spacing steps (each `token * factor`).
    pub spacing: Vec<f32>,
}

fn scaled(value: f32, factor: f32) -> f32 {
    value * factor
}

impl ScaledMetrics {
    /// Metrics for a percent (clamped to 90–130%).
    pub fn for_scale(pct: u32) -> Self {
        Self::for_factor(scale_factor(pct), clamp_scale_pct(pct))
    }

    /// Metrics for a preset.
    pub fn for_size(size: InterfaceSize) -> Self {
        Self::for_scale(size.scale_pct())
    }

    /// Metrics for a raw factor, clamped to 0.90–1.30. `scale_pct` is
    /// the rounded percent of the clamped factor.
    pub fn for_factor(factor: f32, scale_pct: u32) -> Self {
        let factor = if factor.is_nan() {
            1.0
        } else {
            factor.clamp(0.90, 1.30)
        };
        let scale_pct = clamp_scale_pct(scale_pct);
        let tokens = Tokens::get();
        let layout = &tokens.layout;
        let type_ = &tokens.type_;
        Self {
            scale_pct,
            factor,
            window_width: scaled(layout.window_width, factor),
            window_height: scaled(layout.window_height, factor),
            compact_height: scaled(layout.compact_height, factor),
            window_radius: scaled(layout.window_radius, factor),
            search_bar_height: scaled(layout.search_bar_height, factor),
            logo_size: scaled(layout.logo_size, factor),
            row_height: scaled(layout.row_height, factor),
            row_icon: scaled(layout.row_icon, factor),
            row_radius: scaled(layout.row_radius, factor),
            footer_height: scaled(layout.footer_height, factor),
            favorites_strip: scaled(layout.favorites_strip, factor),
            min_hit_target: scaled(layout.min_hit_target, factor),
            search_input_size: scaled(type_.search_input.size, factor),
            row_title_size: scaled(type_.row_title.size, factor),
            row_subtitle_size: scaled(type_.row_subtitle.size, factor),
            section_header_size: scaled(type_.section_header.size, factor),
            type_tag_size: scaled(type_.type_tag.size, factor),
            spacing: layout
                .spacing
                .iter()
                .map(|step| scaled(*step, factor))
                .collect(),
        }
    }

    /// `(window_width, window_height)` at this scale.
    pub fn window_size(&self) -> (f32, f32) {
        (self.window_width, self.window_height)
    }

    /// Nearest preset for this scale.
    pub fn preset(&self) -> InterfaceSize {
        nearest_preset(self.scale_pct)
    }
}

/// Metrics for a percent (free-function form of [`ScaledMetrics::for_scale`]).
pub fn metrics_for_scale(pct: u32) -> ScaledMetrics {
    ScaledMetrics::for_scale(pct)
}

/// Metrics for a preset (free-function form of [`ScaledMetrics::for_size`]).
pub fn metrics_for_size(size: InterfaceSize) -> ScaledMetrics {
    ScaledMetrics::for_size(size)
}

/// Window size at a percent.
pub fn window_size_for_scale(pct: u32) -> (f32, f32) {
    metrics_for_scale(pct).window_size()
}

/// Row height at a percent.
pub fn row_height_for_scale(pct: u32) -> f32 {
    metrics_for_scale(pct).row_height
}

/// Metrics from a `config.toml` `interface_scale_pct` (50–200 range):
/// clamped onto 90–130% first, so out-of-range configs degrade to the
/// nearest launcher size instead of a broken layout.
pub fn from_config_pct(config_pct: u32) -> ScaledMetrics {
    metrics_for_scale(clamp_scale_pct(config_pct))
}

/// Nearest preset for a `config.toml` percent.
pub fn preset_from_config(config_pct: u32) -> InterfaceSize {
    nearest_preset(config_pct)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() < 1e-4
    }

    #[test]
    fn presets_sit_inside_the_spec_range() {
        assert_eq!(SCALE_MIN_PCT, 90);
        assert_eq!(SCALE_MAX_PCT, 130);
        assert_eq!(InterfaceSize::ALL.len(), 3);
        let percents: Vec<u32> = InterfaceSize::ALL
            .iter()
            .map(|size| size.scale_pct())
            .collect();
        assert_eq!(percents, vec![90, 100, 120]);
        for size in InterfaceSize::ALL {
            assert!((SCALE_MIN_PCT..=SCALE_MAX_PCT).contains(&size.scale_pct()));
        }
        assert_eq!(InterfaceSize::Small.short(), "S");
        assert_eq!(InterfaceSize::Medium.short(), "M");
        assert_eq!(InterfaceSize::Large.short(), "L");
        assert_eq!(InterfaceSize::Small.label(), "Small");
        assert_eq!(InterfaceSize::Large.label(), "Large");
        assert_eq!(InterfaceSize::parse("s"), Some(InterfaceSize::Small));
        assert_eq!(InterfaceSize::parse("Medium"), Some(InterfaceSize::Medium));
        assert_eq!(InterfaceSize::parse("LARGE"), Some(InterfaceSize::Large));
        assert_eq!(InterfaceSize::parse("90%"), Some(InterfaceSize::Small));
        assert_eq!(InterfaceSize::parse("120"), Some(InterfaceSize::Large));
        assert_eq!(InterfaceSize::parse("huge"), None);
        assert_eq!(InterfaceSize::Medium.factor(), 1.0);
        assert!(scale_factor_for(InterfaceSize::Small) < 1.0);
        assert!(scale_factor_for(InterfaceSize::Large) > 1.0);
    }

    #[test]
    fn clamp_and_factor_cover_the_whole_slider() {
        assert_eq!(clamp_scale_pct(0), 90);
        assert_eq!(clamp_scale_pct(89), 90);
        assert_eq!(clamp_scale_pct(90), 90);
        assert_eq!(clamp_scale_pct(100), 100);
        assert_eq!(clamp_scale_pct(130), 130);
        assert_eq!(clamp_scale_pct(131), 130);
        assert_eq!(clamp_scale_pct(u32::MAX), 130);
        assert_eq!(clamp_scale_pct_i32(-100), 90);
        assert_eq!(clamp_scale_pct_i32(115), 115);
        assert_eq!(clamp_scale_pct_i32(999), 130);

        assert!((scale_factor(90) - 0.90).abs() < 1e-6);
        assert!((scale_factor(100) - 1.0).abs() < 1e-6);
        assert!((scale_factor(130) - 1.30).abs() < 1e-6);
        assert!((scale_factor(50) - 0.90).abs() < 1e-6, "clamps first");
        assert!((scale_factor(200) - 1.30).abs() < 1e-6, "clamps first");
        // Monotonic: the slider never goes backwards.
        let mut previous = scale_factor(90);
        for pct in 91..=130 {
            let factor = scale_factor(pct);
            assert!(factor >= previous);
            previous = factor;
        }
    }

    #[test]
    fn nearest_preset_uses_the_midpoints() {
        assert_eq!(nearest_preset(90), InterfaceSize::Small);
        assert_eq!(nearest_preset(94), InterfaceSize::Small);
        assert_eq!(nearest_preset(95), InterfaceSize::Medium);
        assert_eq!(nearest_preset(100), InterfaceSize::Medium);
        assert_eq!(nearest_preset(109), InterfaceSize::Medium);
        assert_eq!(nearest_preset(110), InterfaceSize::Large);
        assert_eq!(nearest_preset(120), InterfaceSize::Large);
        assert_eq!(nearest_preset(130), InterfaceSize::Large);
        assert_eq!(nearest_preset(0), InterfaceSize::Small, "clamps first");
        assert_eq!(nearest_preset(999), InterfaceSize::Large, "clamps first");
        for size in InterfaceSize::ALL {
            assert_eq!(
                nearest_preset(scale_for_preset(size)),
                size,
                "exact presets resolve to themselves"
            );
            assert_eq!(scale_for_preset(size), size.scale_pct());
        }
    }

    #[test]
    fn metrics_at_100_percent_are_exactly_the_tokens() {
        let tokens = Tokens::get();
        let at100 = ScaledMetrics::for_scale(100);
        assert_eq!(at100.scale_pct, 100);
        assert!((at100.factor - 1.0).abs() < 1e-6);
        assert!(approx(at100.window_width, tokens.layout.window_width));
        assert!(approx(at100.window_height, tokens.layout.window_height));
        assert_eq!(at100.window_width, 750.0);
        assert_eq!(at100.window_height, 474.0);
        assert!(approx(at100.row_height, tokens.layout.row_height));
        assert_eq!(at100.row_height, 40.0);
        assert!(approx(
            at100.search_input_size,
            tokens.type_.search_input.size
        ));
        assert_eq!(at100.search_input_size, 18.0);
        assert!(approx(at100.row_title_size, tokens.type_.row_title.size));
        assert_eq!(at100.row_title_size, 14.0);
        assert_eq!(at100.spacing, tokens.layout.spacing);
        assert_eq!(at100.window_size(), (750.0, 474.0));
        assert_eq!(at100.preset(), InterfaceSize::Medium);
    }

    #[test]
    fn every_metric_derives_from_the_one_factor() {
        let tokens = Tokens::get();
        for pct in [90, 95, 100, 115, 120, 130] {
            let metrics = metrics_for_scale(pct);
            let factor = scale_factor(pct);
            assert!(
                approx(metrics.factor, factor),
                "pct {pct}: factor must be pct/100"
            );
            assert!(approx(
                metrics.window_width,
                tokens.layout.window_width * factor
            ));
            assert!(approx(
                metrics.window_height,
                tokens.layout.window_height * factor
            ));
            assert!(approx(
                metrics.row_height,
                tokens.layout.row_height * factor
            ));
            assert!(approx(
                metrics.search_bar_height,
                tokens.layout.search_bar_height * factor
            ));
            assert!(approx(
                metrics.footer_height,
                tokens.layout.footer_height * factor
            ));
            assert!(approx(
                metrics.row_title_size,
                tokens.type_.row_title.size * factor
            ));
            assert!(approx(
                metrics.search_input_size,
                tokens.type_.search_input.size * factor
            ));
            assert!(approx(metrics.logo_size, tokens.layout.logo_size * factor));
            for (scaled_step, token_step) in
                metrics.spacing.iter().zip(tokens.layout.spacing.iter())
            {
                assert!(approx(*scaled_step, token_step * factor));
            }
            assert_eq!(metrics.preset(), nearest_preset(pct));
        }
        // Spot values: 120% window and row, 90% window.
        let (w120, h120) = window_size_for_scale(120);
        assert!(approx(w120, 900.0) && approx(h120, 568.8));
        assert!(approx(row_height_for_scale(120), 48.0));
        let (w90, h90) = window_size_for_scale(90);
        assert!(approx(w90, 675.0) && approx(h90, 426.6));
        assert_eq!(metrics_for_size(InterfaceSize::Small).scale_pct, 90);
        assert_eq!(metrics_for_size(InterfaceSize::Large).row_height, 48.0);
        // Factor form clamps too, and NaN degrades to 100%.
        assert_eq!(ScaledMetrics::for_factor(2.0, 200).scale_pct, 130);
        assert!(approx(ScaledMetrics::for_factor(f32::NAN, 100).factor, 1.0));
    }

    #[test]
    fn config_values_clamp_onto_the_launcher_range() {
        // config.toml allows 50-200; the launcher uses 90-130.
        assert_eq!(from_config_pct(50).scale_pct, 90);
        assert_eq!(from_config_pct(100).scale_pct, 100);
        assert_eq!(from_config_pct(200).scale_pct, 130);
        assert_eq!(preset_from_config(50), InterfaceSize::Small);
        assert_eq!(preset_from_config(100), InterfaceSize::Medium);
        assert_eq!(preset_from_config(200), InterfaceSize::Large);
    }
}
