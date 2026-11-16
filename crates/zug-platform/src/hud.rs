//! CORE-21 — Win32 layered topmost no-activate floating HUD window.
//!
//! This module owns the Win32 half of "Toasts & HUD": the small floating
//! pill window that appears near the bottom-center of a monitor while the
//! launcher window itself is closed (e.g. "Copied to clipboard"). The app
//! side (`zug-app::hud`) owns the pill model and its GPUI look; this side
//! owns the window contract:
//!
//! * **Descriptor** — [`HudDescriptor`] carries the exact creation/show
//!   parameters: the extended style [`HUD_EX_STYLE`]
//!   (`WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_LAYERED`),
//!   the window class [`HUD_CLASS_NAME`], and the physical-pixel rect.
//! * **Geometry** — [`MonitorArea`] is the pure work-area rect, and
//!   [`bottom_center_rect`] is the bottom-center placement rule (centered
//!   on `rcWork` minus the taskbar, [`HUD_BOTTOM_MARGIN`] above the
//!   work-area bottom, clamped inside the area). Pure and host-independent,
//!   like [`crate::monitor`] geometry, so secondary monitors and
//!   negative-origin virtual-desktop coordinates are unit-testable.
//! * **Lifetime** — [`show_hud`], [`hide_hud`] and [`destroy_hud`] are
//!   dry-run aware: in dry-run (which lab mode always is) the intent is
//!   recorded through [`crate::skip_if_dry_run`] and no `HWND` is touched;
//!   in a real run the call executes and is recorded through
//!   [`crate::applied`]. There is no focus or topmost flicker in lab, ever.
//!
//! `hwnd == 0` means "no window to drive" (headless test context): the
//! wrappers refuse with [`HudMode::Unsupported`] and never reach the OS.
//! In dry-run a null handle still records the intent, so lab evidence shows
//! what would have happened.

use crate::{applied, skip_if_dry_run, SideEffect};

use super::monitor::WorkArea;

// ---------------------------------------------------------------------------
// Extended-style bits (mirrored from `windows::Win32::UI::WindowsAndMessaging`,
// kept available on every host so tests can assert on the bit patterns).
// ---------------------------------------------------------------------------

/// `WS_EX_NOACTIVATE`: the HUD never becomes the foreground window.
pub const WS_EX_NOACTIVATE: i64 = 0x0800_0000;
/// `WS_EX_TOPMOST`: the HUD stays above every non-topmost window.
pub const WS_EX_TOPMOST: i64 = 0x0000_0008;
/// `WS_EX_TRANSPARENT`: mouse input falls through (clicks reach the window below).
pub const WS_EX_TRANSPARENT: i64 = 0x0000_0020;
/// `WS_EX_LAYERED`: the HUD is rendered as a layered window (alpha-capable).
pub const WS_EX_LAYERED: i64 = 0x0008_0000;

/// The combined extended style for the floating HUD window.
pub const HUD_EX_STYLE: i64 = WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_LAYERED;

/// The Win32 class name for the floating HUD window.
pub const HUD_CLASS_NAME: &str = "ZugHud";
/// Gap in physical pixels between the HUD bottom edge and the work-area
/// bottom (the taskbar edge). Generous enough to clear a typical taskbar
/// while still reading as "above the bar" from the phone-center position.
pub const HUD_BOTTOM_MARGIN: i32 = 48;

// ---------------------------------------------------------------------------
// Pure geometry.
// ---------------------------------------------------------------------------

/// A work area (`rcWork`: monitor minus taskbar), inclusive-exclusive like
/// [`WorkArea`]: `right`/`bottom` are one past the last pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MonitorArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl MonitorArea {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Wraps a [`WorkArea`] from [`crate::monitor`].
    pub fn from_work_area(area: WorkArea) -> Self {
        Self::new(area.left, area.top, area.right, area.bottom)
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    /// Whether this rect lies fully inside `area` (size permitting).
    pub fn is_inside(&self, area: MonitorArea) -> bool {
        self.left >= area.left
            && self.top >= area.top
            && self.right <= area.right
            && self.bottom <= area.bottom
    }
}

/// A placed HUD rect, in **physical** pixels of the virtual desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HudRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl HudRect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    /// Whether this rect lies fully inside `area` (size permitting).
    pub fn is_inside(&self, area: MonitorArea) -> bool {
        self.x >= area.left
            && self.y >= area.top
            && self.right() <= area.right
            && self.bottom() <= area.bottom
    }
}

/// Bottom-center placement: horizontally centered on `area`, the pill's
/// bottom edge [`bottom_margin`] above the work-area bottom.
///
/// `rect.bottom() == area.bottom - bottom_margin` whenever the pill fits.
/// A pill wider than the work area pins to the work-area left edge; a pill
/// taller than the work area pins to the work-area top. Negative origins
/// (secondary monitors left of the primary) work because all math is
/// relative to `area.left`.
pub fn bottom_center_rect(
    area: MonitorArea,
    pill_width: i32,
    pill_height: i32,
    bottom_margin: i32,
) -> HudRect {
    let work_width = area.width();
    let work_height = area.height();

    let mut x = area.left + (work_width - pill_width) / 2;
    if pill_width <= work_width {
        x = x.clamp(area.left, area.right - pill_width);
    } else {
        x = area.left;
    }

    let mut y = area.bottom - bottom_margin - pill_height;
    if pill_height <= work_height {
        y = y.clamp(area.top, area.bottom - pill_height);
    } else {
        y = area.top;
    }

    HudRect::new(x, y, pill_width, pill_height)
}

/// The floating HUD window descriptor for a pill of `pill_width` x
/// `pill_height` physical pixels on `area` (bottom-center placement).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudDescriptor {
    /// Combined [`HUD_EX_STYLE`] bits.
    pub ex_style: i64,
    /// Physical-pixel rect from [`bottom_center_rect`].
    pub rect: HudRect,
    /// Win32 class name ([`HUD_CLASS_NAME`]).
    pub class_name: &'static str,
}

impl HudDescriptor {
    /// Descriptor for a pill on `area` with the default
    /// [`HUD_BOTTOM_MARGIN`].
    pub fn for_area(area: MonitorArea, pill_width: i32, pill_height: i32) -> Self {
        Self::for_area_with_margin(area, pill_width, pill_height, HUD_BOTTOM_MARGIN)
    }

    /// Descriptor with an explicit bottom margin.
    pub fn for_area_with_margin(
        area: MonitorArea,
        pill_width: i32,
        pill_height: i32,
        bottom_margin: i32,
    ) -> Self {
        Self {
            ex_style: HUD_EX_STYLE,
            rect: bottom_center_rect(area, pill_width, pill_height, bottom_margin),
            class_name: HUD_CLASS_NAME,
        }
    }
}

// ---------------------------------------------------------------------------
// Evidence.
// ---------------------------------------------------------------------------

/// How a HUD window call was carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudMode {
    /// Dry-run: the intent was logged, no OS call was made.
    DryRun,
    /// Applied: the real Win32 call ran.
    Applied,
    /// Unsupported: no window handle, or a non-Windows build outside dry-run.
    Unsupported,
}

/// Evidence of one HUD window Win32 call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HudCall {
    /// The exact call that was (or would be) made.
    pub effect: SideEffect,
    /// Whether it was suppressed, executed, or refused.
    pub mode: HudMode,
    /// `true` when the call succeeded (for dry-run intents, `true` means the
    /// intent was recorded — there is nothing to fail).
    pub ok: bool,
}

impl HudCall {
    /// `true` when this call was a dry-run record.
    pub fn is_dry_run(&self) -> bool {
        self.mode == HudMode::DryRun
    }

    /// `true` when the real Win32 call actually ran.
    pub fn is_applied(&self) -> bool {
        self.mode == HudMode::Applied
    }
}

fn unsupported(api: impl Into<String>, detail: String) -> HudCall {
    HudCall {
        effect: SideEffect::new(api, detail),
        mode: HudMode::Unsupported,
        ok: false,
    }
}

/// The exact show intent for `hwnd` at `rect`: `SetWindowPos` (topmost,
/// `SWP_NOACTIVATE | SWP_SHOWWINDOW`) plus `ShowWindow(SW_SHOWNOACTIVATE)`,
/// with the [`HUD_EX_STYLE`] bits already applied at creation.
pub fn hud_show_effect(hwnd: isize, rect: HudRect) -> SideEffect {
    SideEffect::new(
        "ShowWindow",
        format!(
            "hwnd=0x{hwnd:X} cmd=SW_SHOWNOACTIVATE set_pos=SetWindowPos x={} y={} cx={} cy={} z=HWND_TOPMOST flags=SWP_NOACTIVATE|SWP_SHOWWINDOW ex_style=0x{HUD_EX_STYLE:X}",
            rect.x, rect.y, rect.width, rect.height,
        ),
    )
}

/// The exact hide intent for `hwnd`.
pub fn hud_hide_effect(hwnd: isize) -> SideEffect {
    SideEffect::new("ShowWindow", format!("hwnd=0x{hwnd:X} cmd=SW_HIDE"))
}

/// The exact destroy intent for `hwnd`.
pub fn hud_destroy_effect(hwnd: isize) -> SideEffect {
    SideEffect::new("DestroyWindow", format!("hwnd=0x{hwnd:X}"))
}

/// Places `hwnd` at `rect` in the global topmost band and shows it without
/// activation (`SW_SHOWNOACTIVATE`).
///
/// Dry-run logs `ShowWindow` and returns [`HudMode::DryRun`]; a real run on
/// Windows calls `SetWindowPos` + `ShowWindow`, records the call in
/// [`crate::applied`] and returns [`HudMode::Applied`].
pub fn show_hud(hwnd: isize, rect: HudRect) -> HudCall {
    let effect = hud_show_effect(hwnd, rect);
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return HudCall {
            effect,
            mode: HudMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported(effect.api.clone(), "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{
                SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
                SW_SHOWNOACTIVATE,
            },
        };
        let handle = HWND(hwnd as *mut _);
        // SAFETY: Win32 validates the supplied window handle.
        let placed = unsafe {
            SetWindowPos(
                handle,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        // SAFETY: Win32 validates the supplied window handle.
        let shown = unsafe { ShowWindow(handle, SW_SHOWNOACTIVATE) }.as_bool();
        applied().record(effect.api.clone(), effect.detail.clone());
        HudCall {
            effect,
            mode: HudMode::Applied,
            ok: placed.is_ok() && shown,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

/// Hides `hwnd` with `ShowWindow(SW_HIDE)` (hidden, not destroyed, so the
/// next toast is another show — never a recreate).
pub fn hide_hud(hwnd: isize) -> HudCall {
    let effect = hud_hide_effect(hwnd);
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return HudCall {
            effect,
            mode: HudMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported(effect.api.clone(), "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{ShowWindow, SW_HIDE},
        };
        // SAFETY: Win32 validates the supplied window handle.
        let ok = unsafe { ShowWindow(HWND(hwnd as *mut _), SW_HIDE) }.as_bool();
        applied().record(effect.api.clone(), effect.detail.clone());
        HudCall {
            effect,
            mode: HudMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

/// Destroys `hwnd` (`DestroyWindow`). Ends the HUD window's life; later
/// toasts create a fresh window.
pub fn destroy_hud(hwnd: isize) -> HudCall {
    let effect = hud_destroy_effect(hwnd);
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return HudCall {
            effect,
            mode: HudMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported(effect.api.clone(), "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::DestroyWindow};
        // SAFETY: Win32 validates the supplied window handle.
        let ok = unsafe { DestroyWindow(HWND(hwnd as *mut _)) }.is_ok();
        applied().record(effect.api.clone(), effect.detail.clone());
        HudCall {
            effect,
            mode: HudMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LAB_SWITCH;

    // Lab mode is process-wide, so tests that toggle it run one at a time
    // (see `crate::LAB_SWITCH`).

    #[test]
    fn ex_style_carries_every_required_bit() {
        assert_eq!(WS_EX_NOACTIVATE, 0x0800_0000);
        assert_eq!(WS_EX_TOPMOST, 0x0000_0008);
        assert_eq!(WS_EX_TRANSPARENT, 0x0000_0020);
        assert_eq!(WS_EX_LAYERED, 0x0008_0000);
        for bit in [
            WS_EX_NOACTIVATE,
            WS_EX_TOPMOST,
            WS_EX_TRANSPARENT,
            WS_EX_LAYERED,
        ] {
            assert_eq!(HUD_EX_STYLE & bit, bit, "HUD_EX_STYLE must carry {bit:#X}");
        }
        // The exact combination the spec names (plus LAYERED for alpha).
        assert_eq!(
            HUD_EX_STYLE,
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_LAYERED
        );
        assert_eq!(HUD_CLASS_NAME, "ZugHud");
    }

    #[test]
    fn monitor_area_wraps_work_area() {
        let area = MonitorArea::from_work_area(WorkArea::new(1920, 0, 3360, 900));
        assert_eq!(area, MonitorArea::new(1920, 0, 3360, 900));
        assert_eq!(area.width(), 1440);
        assert_eq!(area.height(), 900);
    }

    #[test]
    fn primary_monitor_is_bottom_centered() {
        // 1920x1040 work area (bottom taskbar excluded), 360x44 pill.
        let rect = bottom_center_rect(MonitorArea::new(0, 0, 1920, 1040), 360, 44, 48);
        // x = (1920 - 360) / 2 = 780; y = 1040 - 48 - 44 = 948.
        assert_eq!(rect, HudRect::new(780, 948, 360, 44));
        assert!(rect.is_inside(MonitorArea::new(0, 0, 1920, 1040)));
        assert_eq!(rect.bottom(), 1040 - 48);
    }

    #[test]
    fn secondary_monitor_to_the_right_centers_on_its_own_origin() {
        // 1440x900 at x=1920..3360 (matches fake_windows monitor 1).
        let rect = bottom_center_rect(MonitorArea::new(1920, 0, 3360, 900), 360, 44, 48);
        assert_eq!(rect.x, 1920 + (1440 - 360) / 2);
        assert_eq!(rect.x, 2460);
        assert_eq!(rect.y, 900 - 48 - 44);
        assert!(rect.is_inside(MonitorArea::new(1920, 0, 3360, 900)));
    }

    #[test]
    fn secondary_monitor_left_of_primary_uses_negative_origin() {
        let rect = bottom_center_rect(MonitorArea::new(-1440, 0, 0, 900), 360, 44, 48);
        assert_eq!(rect.x, -1440 + (1440 - 360) / 2);
        assert_eq!(rect.x, -900);
        assert!(rect.is_inside(MonitorArea::new(-1440, 0, 0, 900)));
    }

    #[test]
    fn bottom_margin_is_measured_from_the_work_area_bottom() {
        // Top taskbar: work starts at y=40; the pill sits 48 above y=1080.
        let rect = bottom_center_rect(MonitorArea::new(0, 40, 1920, 1080), 360, 44, 48);
        assert_eq!(rect.bottom(), 1080 - 48);
        assert!(rect.is_inside(MonitorArea::new(0, 40, 1920, 1080)));
    }

    #[test]
    fn oversized_pill_pins_to_the_work_area_origin() {
        // Wider than the work area: origin pins left, size is never shrunk.
        let rect = bottom_center_rect(MonitorArea::new(0, 0, 1920, 1040), 2000, 44, 48);
        assert_eq!(rect, HudRect::new(0, 1040 - 48 - 44, 2000, 44));

        // Taller than the work area: origin pins to the top.
        let rect = bottom_center_rect(MonitorArea::new(0, 0, 1920, 100), 360, 600, 48);
        assert_eq!(rect, HudRect::new(780, 0, 360, 600));
    }

    #[test]
    fn descriptor_matches_the_geometry_rule() {
        let area = MonitorArea::new(0, 0, 1920, 1040);
        let descriptor = HudDescriptor::for_area(area, 360, 44);
        assert_eq!(descriptor.ex_style, HUD_EX_STYLE);
        assert_eq!(
            descriptor.rect,
            bottom_center_rect(area, 360, 44, HUD_BOTTOM_MARGIN)
        );
        assert_eq!(descriptor.class_name, HUD_CLASS_NAME);
    }

    #[test]
    fn effect_strings_are_the_assertion_surface() {
        let rect = HudRect::new(780, 948, 360, 44);
        assert_eq!(
            hud_show_effect(0x1234, rect),
            SideEffect::new(
                "ShowWindow",
                format!(
                    "hwnd=0x1234 cmd=SW_SHOWNOACTIVATE set_pos=SetWindowPos x=780 y=948 cx=360 cy=44 z=HWND_TOPMOST flags=SWP_NOACTIVATE|SWP_SHOWWINDOW ex_style=0x{HUD_EX_STYLE:X}"
                )
            )
        );
        assert_eq!(
            hud_hide_effect(0x1234),
            SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );
        assert_eq!(
            hud_destroy_effect(0x1234),
            SideEffect::new("DestroyWindow", "hwnd=0x1234")
        );
    }

    #[test]
    fn dry_run_logs_show_hide_destroy_without_touching_applied() {
        let _guard = LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let area = MonitorArea::new(0, 0, 1920, 1040);
        let rect = bottom_center_rect(area, 360, 44, HUD_BOTTOM_MARGIN);

        crate::set_lab_mode(true);
        crate::log().clear();
        crate::applied().take();

        let show = show_hud(0x1234, rect);
        assert_eq!(show.mode, HudMode::DryRun);
        assert!(show.is_dry_run());
        assert!(show.ok);
        assert_eq!(show.effect, hud_show_effect(0x1234, rect));

        let hide = hide_hud(0x1234);
        assert_eq!(hide.mode, HudMode::DryRun);
        assert!(hide.is_dry_run());
        assert_eq!(
            hide.effect,
            SideEffect::new("ShowWindow", "hwnd=0x1234 cmd=SW_HIDE")
        );

        let destroy = destroy_hud(0x1234);
        assert_eq!(destroy.mode, HudMode::DryRun);
        assert!(destroy.is_dry_run());
        assert_eq!(
            destroy.effect,
            SideEffect::new("DestroyWindow", "hwnd=0x1234")
        );

        let entries = crate::log().entries();
        assert_eq!(
            entries.len(),
            3,
            "dry-run records every intent: {entries:?}"
        );
        assert_eq!(entries[0], hud_show_effect(0x1234, rect));
        assert_eq!(entries[1], hud_hide_effect(0x1234));
        assert_eq!(entries[2], hud_destroy_effect(0x1234));
        assert!(
            crate::applied().is_empty(),
            "lab mode must never touch the real HWND"
        );

        crate::log().clear();
        crate::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn null_hwnd_never_reaches_the_os() {
        let _guard = LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let rect = HudRect::new(780, 948, 360, 44);

        // Dry-run with a null handle still records an intent (explicit probe).
        crate::set_lab_mode(true);
        crate::log().clear();
        let probe = show_hud(0, rect);
        assert_eq!(probe.mode, HudMode::DryRun);
        assert!(crate::log()
            .entries()
            .iter()
            .any(|e| e.api == "ShowWindow" && e.detail.contains("hwnd=0x0")));
        crate::log().clear();

        // Outside dry-run the null handle is refused as Unsupported.
        crate::set_lab_mode(false);
        if !prior_env && !prior_lab {
            for refused in [show_hud(0, rect), hide_hud(0), destroy_hud(0)] {
                assert_eq!(refused.mode, HudMode::Unsupported);
                assert!(!refused.ok);
            }
        }
        crate::set_lab_mode(prior_lab && !prior_env);
    }
}
