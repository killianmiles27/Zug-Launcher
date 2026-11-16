//! Tunable layout constants (WIN-04/05/06).
//!
//! `WmConfig` carries every number the planner needs that settings can
//! change: the "Almost Maximize" percentage (spec WIN-05 says 90%, the
//! task allows 85%/90%), the "Reasonable Size" cap (spec WIN-06: 60%
//! up to 1025×900), the move/resize steps and the make-larger factor.
//! Pure data: no Win32, unit-testable on any host.

/// Tunables for the pure layout planner.
#[derive(Clone, Debug, PartialEq)]
pub struct WmConfig {
    /// "Almost Maximize" share of the work area, `50..=100` (percent).
    pub almost_max_percent: u8,
    /// "Reasonable Size" share of the work area (`0.0..=1.0`).
    pub reasonable_percent: f32,
    /// "Reasonable Size" maximum width in physical pixels.
    pub reasonable_max_width: i32,
    /// "Reasonable Size" maximum height in physical pixels.
    pub reasonable_max_height: i32,
    /// Pixel step for Move Up/Down/Left/Right (WIN-06).
    pub move_step_px: i32,
    /// Pixel step for Increase/Decrease width/height (WIN-06).
    pub resize_step_px: i32,
    /// Scale factor for Make Larger / Make Smaller (WIN-04).
    pub scale_step: f32,
}

impl Default for WmConfig {
    /// Spec defaults: Almost Maximize 90%, Reasonable 60% capped at
    /// 1025×900, move step 100 px, resize step 50 px, scale ×1.2.
    fn default() -> Self {
        Self {
            almost_max_percent: 90,
            reasonable_percent: 0.6,
            reasonable_max_width: 1025,
            reasonable_max_height: 900,
            move_step_px: 100,
            resize_step_px: 50,
            scale_step: 1.2,
        }
    }
}

impl WmConfig {
    /// The Almost Maximize percentage clamped to a sane `50..=100` band.
    pub fn almost_max_percent_clamped(&self) -> u8 {
        self.almost_max_percent.clamp(50, 100)
    }

    /// The Reasonable Size share clamped to `0.1..=1.0`.
    pub fn reasonable_percent_clamped(&self) -> f32 {
        self.reasonable_percent.clamp(0.1, 1.0)
    }

    /// The Make Larger scale factor (larger than `1.0`).
    pub fn scale_up(&self) -> f32 {
        if self.scale_step > 1.0 {
            self.scale_step
        } else {
            1.2
        }
    }

    /// The Make Smaller scale factor (smaller than `1.0`).
    pub fn scale_down(&self) -> f32 {
        1.0 / self.scale_up()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_specs() {
        let config = WmConfig::default();
        assert_eq!(config.almost_max_percent, 90);
        assert_eq!(config.reasonable_percent, 0.6);
        assert_eq!(config.reasonable_max_width, 1025);
        assert_eq!(config.reasonable_max_height, 900);
        assert_eq!(config.move_step_px, 100);
        assert_eq!(config.resize_step_px, 50);
    }

    #[test]
    fn clamps_keep_percentage_sane() {
        let wild = WmConfig {
            almost_max_percent: 120,
            reasonable_percent: 5.0,
            ..WmConfig::default()
        };
        assert_eq!(wild.almost_max_percent_clamped(), 100);
        assert_eq!(wild.reasonable_percent_clamped(), 1.0);
        let tiny = WmConfig {
            almost_max_percent: 10,
            reasonable_percent: 0.0,
            ..WmConfig::default()
        };
        assert_eq!(tiny.almost_max_percent_clamped(), 50);
        assert_eq!(tiny.reasonable_percent_clamped(), 0.1);
    }

    #[test]
    fn scale_steps_are_reciprocals() {
        let config = WmConfig::default();
        assert!((config.scale_up() - 1.2).abs() < 1e-6);
        assert!((config.scale_down() * config.scale_up() - 1.0).abs() < 1e-6);
        // A bogus factor below 1 falls back to the default.
        let bogus = WmConfig {
            scale_step: 0.5,
            ..WmConfig::default()
        };
        assert!((bogus.scale_up() - 1.2).abs() < 1e-6);
    }
}
