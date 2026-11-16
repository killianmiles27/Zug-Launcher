//! Always-on-top / transparency toggles (WIN-19).
//!
//! State is pure ([`TopmostState`], [`OpacityState`]); the
//! writes go through the dry-run-gated helpers in
//! [`crate::win32`] (`SetWindowPos(HWND_TOPMOST/HWND_NOTOPMOST)`
//! for the z-order toggle, `SetLayeredWindowAttributes` with
//! `LWA_ALPHA` for opacity steps).

use crate::errors::WmError;
use crate::types::ApplyOutcome;
use crate::win32;

/// Always-on-top toggle state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TopmostState {
    /// Whether the window is currently topmost.
    pub enabled: bool,
}

impl TopmostState {
    /// Not-topmost state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Flips the state and returns the new value.
    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        self.enabled
    }

    /// Sets the state explicitly.
    pub fn set(&mut self, enabled: bool) -> bool {
        self.enabled = enabled;
        self.enabled
    }

    /// Applies the state (`HWND_TOPMOST` / `HWND_NOTOPMOST`).
    pub fn apply(&self, hwnd: isize) -> Result<ApplyOutcome, WmError> {
        win32::set_topmost_gated(hwnd, self.enabled)
    }
}

/// Window opacity: Win32 alpha (`255` opaque, lower more
/// transparent). Steps of [`OpacityState::STEP`] between
/// [`OpacityState::MIN`] and [`OpacityState::OPAQUE`]; going
/// below `MIN` is refused so the window can never vanish
/// entirely underneath the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct OpacityState {
    /// Current Win32 alpha.
    pub alpha: u8,
}

impl OpacityState {
    /// Fully opaque.
    pub const OPAQUE: u8 = 255;
    /// Minimum alpha kept (ghost window, still usable).
    pub const MIN: u8 = 25;
    /// One step of the opacity ladder.
    pub const STEP: u8 = 25;

    /// Opaque state.
    pub fn opaque() -> Self {
        Self {
            alpha: Self::OPAQUE,
        }
    }

    /// State at `alpha`, clamped to `MIN..=OPAQUE` (0 clamps to
    /// `MIN`; callers that mean "remove transparency" should
    /// pass `255`).
    pub fn new(alpha: u8) -> Self {
        Self {
            alpha: alpha.clamp(Self::MIN, Self::OPAQUE),
        }
    }

    /// Transparency as a percent (`100` = opaque, `0` = ghost).
    pub fn percent(&self) -> u8 {
        ((u32::from(self.alpha) * 100) / u32::from(Self::OPAQUE)) as u8
    }

    /// One opacity step: `up` moves toward opaque, otherwise
    /// toward transparent. Returns the new alpha.
    pub fn step(&mut self, up: bool) -> u8 {
        self.alpha = if up {
            // saturating_add already caps at u8::MAX (255) for alpha <= 255.
            self.alpha.saturating_add(Self::STEP)
        } else {
            self.alpha.saturating_sub(Self::STEP).max(Self::MIN)
        };
        self.alpha
    }

    /// Whether fully opaque (transparency off).
    pub fn is_opaque(&self) -> bool {
        self.alpha == Self::OPAQUE
    }

    /// Applies the opacity (`SetLayeredWindowAttributes`,
    /// `LWA_ALPHA`).
    pub fn apply(&self, hwnd: isize) -> Result<ApplyOutcome, WmError> {
        win32::set_opacity_gated(hwnd, self.alpha)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topmost_toggles_and_sets() {
        let mut state = TopmostState::new();
        assert!(!state.enabled);
        assert!(state.toggle());
        assert!(state.enabled);
        assert!(!state.toggle());
        assert!(state.set(true));
        assert!(!state.set(false));
    }

    #[test]
    fn opacity_steps_clamp_between_ghost_and_opaque() {
        assert_eq!(OpacityState::opaque().alpha, 255);
        assert_eq!(OpacityState::new(0).alpha, OpacityState::MIN, "clamps up");
        assert_eq!(OpacityState::new(204).percent(), 80);
        assert_eq!(OpacityState::opaque().percent(), 100);
        let mut state = OpacityState::opaque();
        assert_eq!(state.step(false), 230);
        assert_eq!(state.step(false), 205);
        assert_eq!(state.step(true), 230);
        assert!(!state.is_opaque());
        // Saturates instead of wrapping or vanishing.
        let mut ghost = OpacityState::new(OpacityState::MIN);
        assert_eq!(ghost.step(false), OpacityState::MIN);
        let mut full = OpacityState::opaque();
        assert_eq!(full.step(true), 255);
        assert!(OpacityState::opaque().is_opaque());
    }

    #[test]
    fn overlay_writes_are_dry_run_gated_and_logged() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let hwnd: isize = 0x1001_A001;
        let mut topmost = TopmostState::new();
        assert!(topmost.apply(hwnd).unwrap().dry_run, "off before toggle");
        topmost.toggle();
        assert!(topmost.apply(hwnd).unwrap().dry_run);
        let mut opacity = OpacityState::opaque();
        opacity.step(false);
        assert_eq!(opacity.alpha, 230);
        assert!(opacity.apply(hwnd).unwrap().dry_run);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].api, "SetWindowPos");
        assert!(
            entries[0].detail.contains("HWND_NOTOPMOST"),
            "{:?}",
            entries[0].detail
        );
        assert_eq!(entries[1].api, "SetWindowPos");
        assert!(
            entries[1].detail.contains("HWND_TOPMOST"),
            "{:?}",
            entries[1].detail
        );
        assert_eq!(entries[2].api, "SetLayeredWindowAttributes");
        assert!(
            entries[2].detail.contains("opacity=230"),
            "{:?}",
            entries[2].detail
        );
        assert!(entries[2].detail.contains("LWA_ALPHA"));
        // Bad handles refuse.
        assert_eq!(
            TopmostState::new().apply(0),
            Err(crate::errors::WmError::InvalidHwnd)
        );
        assert_eq!(
            OpacityState::opaque().apply(0),
            Err(crate::errors::WmError::InvalidHwnd)
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
