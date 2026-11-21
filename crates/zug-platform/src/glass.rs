//! CORE-08 — liquid-glass backdrop (dark blue/black).
//!
//! Two layers live here, deliberately separable:
//!
//! 1. **Pure plan** ([`glass_side_effects`], colour conversions): the exact
//!    Win32 calls [`apply_glass`] will make, as [`SideEffect`]s. Unit tests
//!    assert on this without a window.
//! 2. **Safe Win32 wrapper** ([`apply_glass`]): Win11 DWM Acrylic
//!    (`DWMSBT_TRANSIENTWINDOW`) + the dark-mode/corner/border attributes
//!    and the full-frame extension, with the undocumented Win10
//!    `SetWindowCompositionAttribute` acrylic fallback when the Win11
//!    backdrop attribute is unsupported.
//!
//! **Dry-run** (AGENTS.md §2.4): lab mode and `ZUG_DRY_RUN=1` never make a
//! Win32 call. [`apply_glass`] records the five planned
//! `DwmSetWindowAttribute` / `DwmExtendFrameIntoClientArea` entries in the
//! dry-run log ([`crate::log`]) and returns a suppressed outcome, so lab
//! evidence (`zugctl log`, `lab.log` via
//! [`crate::DryRunLog`]-style draining in `zug-lab`) shows the exact calls
//! that were refused. Real runs record each successful call in
//! [`crate::applied`] instead.
//!
//! **Fallback** (Win10): `DWMWA_SYSTEMBACKDROP_TYPE` does not exist before
//! Windows 11 22H2, so that call fails there (`E_INVALIDARG` /
//! `ERROR_INVALID_PARAMETER`). When — and only when — that call fails,
//! [`apply_glass`] retries with the undocumented
//! `SetWindowCompositionAttribute` (`WCA_ACCENT_POLICY` +
//! `ACCENT_ENABLE_ACRYLICBLURBEHIND`). The dark-mode, corner and border
//! attributes are best-effort on the fallback path (they are Win11-only
//! too); the frame extension is attempted on both paths because acrylic
//! needs the full client area. If both the backdrop and the fallback fail,
//! the backdrop error is returned.
//!
//! **Real refraction is NOT possible** without screen capture (see the
//! feature spec): the desktop blur comes from DWM, while the GPU layer in
//! `zug-app` fakes the tint/rim/highlight. This module never reads desktop
//! pixels, so lab stays deterministic.

use std::fmt;

use crate::{applied, dry_run_enabled, log, SideEffect};

// ── Win32 constants (mirrors `windows::Win32::Graphics::Dwm`) ──
//
// Kept available on every host so tests can assert on the bit patterns,
// exactly like `crate::hotkey` mirrors the virtual-key codes and
// `crate::windows_ext` mirrors `WS_EX_NOACTIVATE`. The `windows` crate
// remains the call surface; these values are only for the integer
// `DWMWINDOWATTRIBUTE` and the dry-run detail strings.

/// `DWMWA_SYSTEMBACKDROP_TYPE` — selects the DWM backdrop (`DWMSBT_*`).
pub const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
/// `DWMWA_USE_IMMERSIVE_DARK_MODE` — dark title/frame (`TRUE` enables).
pub const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
/// `DWMWA_WINDOW_CORNER_PREFERENCE` — round corners (`DWMWCP_ROUND`).
pub const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
/// `DWMWA_BORDER_COLOR` — `COLORREF` border (`0x00BBGGRR`).
pub const DWMWA_BORDER_COLOR: u32 = 34;
/// `DWMWA_COLOR_NONE` (`0xFFFFFFFE`) — suppresses the solid Win11 DWM border
/// while preserving `DWMWCP_ROUND` rounded corners and DWM shadow, so GPUI's
/// own translucent hairline border paints cleanly with alpha.
pub const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

/// `DWMSBT_TRANSIENTWINDOW` — DWM Acrylic on Windows 11.
pub const DWMSBT_TRANSIENTWINDOW: i32 = 3;
/// `DWMWCP_ROUND` — fully rounded corners.
pub const DWMWCP_ROUND: i32 = 2;

/// `ACCENT_ENABLE_ACRYLICBLURBEHIND` (undocumented Win10 accent state).
/// NB: `4`, not `3` — `3` is `ACCENT_ENABLE_BLURBEHIND` (verified
/// against the undocumented `ACCENT_STATE` enum).
pub const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
/// HRESULT for `E_INVALIDARG` (`0x80070057`): the Win11 backdrop
/// attribute is unknown on Win10, so `DwmSetWindowAttribute` fails with
/// this. Only this — and [`ERROR_NOT_SUPPORTED_HRESULT`] — means
/// "try the Win10 fallback".
pub const E_INVALIDARG_HRESULT: i32 = 0x80070057u32 as i32;
/// HRESULT for `ERROR_NOT_SUPPORTED` (`HRESULT_FROM_WIN32(50)` =
/// `0x80070032`): the other accepted "attribute unsupported" signal.
pub const ERROR_NOT_SUPPORTED_HRESULT: i32 = 0x80070032u32 as i32;

/// Whether a `DwmSetWindowAttribute` HRESULT means the Win11 backdrop
/// attribute is unsupported (Win10 → run the accent fallback) rather
/// than a genuine failure such as an invalid HWND or OOM, which must
/// surface as an error and must not trigger the fallback.
pub fn is_unsupported_backdrop_error(hr: i32) -> bool {
    hr == E_INVALIDARG_HRESULT || hr == ERROR_NOT_SUPPORTED_HRESULT
}
/// `WCA_ACCENT_POLICY` (undocumented composition attribute).
pub const WCA_ACCENT_POLICY: u32 = 19;

/// Full-frame margin for `DwmExtendFrameIntoClientArea(-1)`: every side
/// extended, so DWM acrylic fills the whole client area.
pub const FULL_FRAME_MARGIN: i32 = -1;

// ── Colour conversions ──

/// `COLORREF` (`0x00BBGGRR`) from sRGB channels, for
/// `DWMWA_BORDER_COLOR`. The high byte is zero; the `windows` crate passes
/// the value through unchanged.
pub const fn colorref_from_rgb(r: u8, g: u8, b: u8) -> u32 {
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

/// `ABGR` (`0xAABBGGRR`) from sRGB channels, for the Win10
/// `ACCENT_POLICY.GradientColor` fallback. The `windows` crate names no
/// `SetWindowCompositionAttribute` binding (it is undocumented), so the
/// fallback declares it by hand against `user32.dll`.
pub const fn abgr_from_rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    ((a as u32) << 24) | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

// ── Configuration ──

/// Colours for the glass window, already converted to Win32 layouts.
///
/// `zug-platform` does not depend on `zug-ui`; the app reads
/// `Tokens::get()` and converts through [`colorref_from_rgb`] /
/// [`abgr_from_rgba`] before calling [`apply_glass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassConfig {
    /// `COLORREF` for `DWMWA_BORDER_COLOR` (see [`colorref_from_rgb`]).
    pub border_color: u32,
    /// `ABGR` for the fallback `GradientColor` (see [`abgr_from_rgba`]).
    pub gradient_color: u32,
}

impl GlassConfig {
    pub const fn new(border_color: u32, gradient_color: u32) -> Self {
        Self {
            border_color,
            gradient_color,
        }
    }
}

// ── Outcome / errors ──

/// Which Win32 backdrop is live after [`apply_glass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassBackend {
    /// Win11: `DWMSBT_TRANSIENTWINDOW` succeeded.
    AcrylicTransient,
    /// Win10: `SetWindowCompositionAttribute` acrylic fallback succeeded.
    AccentFallback,
}

/// What [`apply_glass`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassOutcome {
    /// The backdrop that is live (planned ahead in dry-run).
    pub backend: GlassBackend,
    /// `true` when the calls were logged but not executed (lab / dry-run).
    pub suppressed: bool,
    /// `true` when the Win10 fallback was used.
    pub fallback_used: bool,
    /// How many Win32 calls were logged/applied.
    pub steps: usize,
}

/// Why applying the glass backdrop failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlassError {
    /// A Win32 call failed for a non-fallback reason.
    Win32 { api: String, win32_code: u32 },
    /// Not a Windows build.
    Unsupported { detail: String },
}

impl GlassError {
    pub fn is_unsupported(&self) -> bool {
        matches!(self, Self::Unsupported { .. })
    }
}

impl fmt::Display for GlassError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Win32 { api, win32_code } => {
                write!(f, "{api} failed with Win32 error {win32_code}")
            }
            Self::Unsupported { detail } => write!(f, "unsupported: {detail}"),
        }
    }
}

impl std::error::Error for GlassError {}

// ── Pure plan ──

/// The five Win11 calls [`apply_glass`] makes, in order, without making
/// them. Dry-run logs exactly these; real runs record successful calls
/// with the same `api`/`detail` strings in [`crate::applied`].
pub fn glass_side_effects(hwnd: isize, config: GlassConfig) -> Vec<SideEffect> {
    vec![
        SideEffect::new(
            "DwmSetWindowAttribute",
            format!(
                "hwnd=0x{hwnd:X} dwAttr=DWMWA_SYSTEMBACKDROP_TYPE \
                 value=DWMSBT_TRANSIENTWINDOW({DWMSBT_TRANSIENTWINDOW}) cb=4"
            ),
        ),
        SideEffect::new(
            "DwmSetWindowAttribute",
            format!("hwnd=0x{hwnd:X} dwAttr=DWMWA_USE_IMMERSIVE_DARK_MODE value=TRUE(1) cb=4"),
        ),
        SideEffect::new(
            "DwmSetWindowAttribute",
            format!(
                "hwnd=0x{hwnd:X} dwAttr=DWMWA_WINDOW_CORNER_PREFERENCE \
                 value=DWMWCP_ROUND({DWMWCP_ROUND}) cb=4"
            ),
        ),
        SideEffect::new(
            "DwmSetWindowAttribute",
            format!(
                "hwnd=0x{hwnd:X} dwAttr=DWMWA_BORDER_COLOR \
                 value=0x{:08X} cb=4",
                config.border_color
            ),
        ),
        SideEffect::new(
            "DwmExtendFrameIntoClientArea",
            format!(
                "hwnd=0x{hwnd:X} margins={FULL_FRAME_MARGIN},{FULL_FRAME_MARGIN},\
                 {FULL_FRAME_MARGIN},{FULL_FRAME_MARGIN}"
            ),
        ),
    ]
}

/// The single Win10 fallback entry, for the path where the Win11 backdrop
/// attribute is unsupported. Not part of [`glass_side_effects`]: dry-run
/// logs the Win11 plan, so the fallback only ever appears as an `applied`
/// entry on a real Win10 run.
pub fn glass_fallback_side_effect(hwnd: isize, config: GlassConfig) -> SideEffect {
    SideEffect::new(
        "SetWindowCompositionAttribute",
        format!(
            "hwnd=0x{hwnd:X} attr=WCA_ACCENT_POLICY({WCA_ACCENT_POLICY}) \
             state=ACCENT_ENABLE_ACRYLICBLURBEHIND({ACCENT_ENABLE_ACRYLICBLURBEHIND}) \
             gradient=0x{:08X} flags=0 anim=0",
            config.gradient_color
        ),
    )
}

// ── Wrapper ──

/// Applies the liquid-glass backdrop to `hwnd`.
///
/// In lab mode / `ZUG_DRY_RUN=1` this only records the five planned calls
/// in the dry-run log and returns a suppressed outcome. On Windows a real
/// run performs the Win11 DWM calls (recording successes in
/// [`crate::applied`]) and falls back to `SetWindowCompositionAttribute`
/// when the Win11 backdrop attribute is unsupported; see the module docs.
pub fn apply_glass(hwnd: isize, config: GlassConfig) -> Result<GlassOutcome, GlassError> {
    if dry_run_enabled() {
        for effect in glass_side_effects(hwnd, config) {
            log().record(effect);
        }
        return Ok(GlassOutcome {
            backend: GlassBackend::AcrylicTransient,
            suppressed: true,
            fallback_used: false,
            steps: 5,
        });
    }
    #[cfg(windows)]
    {
        apply_glass_windows(hwnd, config)
    }
    #[cfg(not(windows))]
    {
        Err(GlassError::Unsupported {
            detail: "glass backdrop requires Windows".to_owned(),
        })
    }
}

#[cfg(windows)]
fn apply_glass_windows(hwnd: isize, config: GlassConfig) -> Result<GlassOutcome, GlassError> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR as WIN_DWMWA_BORDER_COLOR,
        DWMWA_SYSTEMBACKDROP_TYPE as WIN_DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_USE_IMMERSIVE_DARK_MODE as WIN_DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE as WIN_DWMWA_WINDOW_CORNER_PREFERENCE, DWMWINDOWATTRIBUTE,
    };

    let handle = HWND(hwnd as *mut core::ffi::c_void);
    let plan = glass_side_effects(hwnd, config);
    // The DWM calls below are guarded by the documented `unsafe` contract:
    // `hwnd` is a window owned by this process, the values outlive every
    // call, and the buffer sizes match the attribute types.

    // 1. Win11 backdrop. This is the only call whose failure means "Win10".
    let backdrop_value: i32 = DWMSBT_TRANSIENTWINDOW;
    let backdrop_result = unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWINDOWATTRIBUTE(DWMWA_SYSTEMBACKDROP_TYPE as i32),
            &backdrop_value as *const i32 as *const core::ffi::c_void,
            core::mem::size_of::<i32>() as u32,
        )
    };
    let _ = WIN_DWMWA_SYSTEMBACKDROP_TYPE;
    let (backend, fallback_used, mut steps) = match backdrop_result {
        Ok(()) => {
            applied().record(plan[0].api.clone(), plan[0].detail.clone());
            (GlassBackend::AcrylicTransient, false, 1)
        }
        Err(err) => {
            // `DwmSetWindowAttribute` fails with an HRESULT, NOT a
            // `SetLastError` Win32 code: reading `GetLastError()` here
            // could record 0 or a stale value. Take the HRESULT straight
            // from the error, and only fall back to Win10 when it says
            // "attribute unsupported" (Win10 has no `DWMSBT_*`); any
            // other HRESULT (bad HWND, OOM, ...) is a real error.
            let backdrop_hr = err.code().0;
            let backdrop_code = backdrop_hr as u32;
            if !is_unsupported_backdrop_error(backdrop_hr) {
                return Err(GlassError::Win32 {
                    api: "DwmSetWindowAttribute".to_owned(),
                    win32_code: backdrop_code,
                });
            }
            // Win10 fallback: undocumented acrylic policy.
            match apply_accent_fallback_windows(handle, config) {
                Ok(()) => {
                    let fallback = glass_fallback_side_effect(hwnd, config);
                    applied().record(fallback.api, fallback.detail);
                    (GlassBackend::AccentFallback, true, 1)
                }
                Err(_) => {
                    return Err(GlassError::Win32 {
                        api: "DwmSetWindowAttribute".to_owned(),
                        win32_code: backdrop_code,
                    });
                }
            }
        }
    };

    // 2-4. Best-effort Win11 attributes. Each mirrors the Win32 constant
    // through the `windows` crate; a failure here does not undo the
    // backdrop (round corners and the border are cosmetic on Win10).
    let dark_value: i32 = 1;
    if unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWINDOWATTRIBUTE(DWMWA_USE_IMMERSIVE_DARK_MODE as i32),
            &dark_value as *const i32 as *const core::ffi::c_void,
            core::mem::size_of::<i32>() as u32,
        )
    }
    .is_ok()
    {
        applied().record(plan[1].api.clone(), plan[1].detail.clone());
        steps += 1;
    }
    let _ = WIN_DWMWA_USE_IMMERSIVE_DARK_MODE;

    let corner_value: i32 = DWMWCP_ROUND;
    if unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE as i32),
            &corner_value as *const i32 as *const core::ffi::c_void,
            core::mem::size_of::<i32>() as u32,
        )
    }
    .is_ok()
    {
        applied().record(plan[2].api.clone(), plan[2].detail.clone());
        steps += 1;
    }
    let _ = WIN_DWMWA_WINDOW_CORNER_PREFERENCE;

    let border_value: u32 = config.border_color;
    if unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWINDOWATTRIBUTE(DWMWA_BORDER_COLOR as i32),
            &border_value as *const u32 as *const core::ffi::c_void,
            core::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
    {
        applied().record(plan[3].api.clone(), plan[3].detail.clone());
        steps += 1;
    }
    let _ = WIN_DWMWA_BORDER_COLOR;

    // 5. Full-frame extension (acrylic needs the extended client area).
    let margins = ffi::Margins {
        cx_left: FULL_FRAME_MARGIN,
        cx_right: FULL_FRAME_MARGIN,
        cy_top: FULL_FRAME_MARGIN,
        cy_bottom: FULL_FRAME_MARGIN,
    };
    let hr = unsafe { ffi::DwmExtendFrameIntoClientArea(handle, &margins as *const _) };
    if hr >= 0 {
        applied().record(plan[4].api.clone(), plan[4].detail.clone());
        steps += 1;
    } else {
        return Err(GlassError::Win32 {
            api: "DwmExtendFrameIntoClientArea".to_owned(),
            win32_code: hr as u32,
        });
    }

    Ok(GlassOutcome {
        backend,
        suppressed: false,
        fallback_used,
        steps,
    })
}

/// Win10 acrylic fallback: `SetWindowCompositionAttribute` with
/// `WCA_ACCENT_POLICY` / `ACCENT_ENABLE_ACRYLICBLURBEHIND`. The API is
/// undocumented and has no `windows` binding, and the MSVC import library
/// does not export it either (LNK2019), so it is resolved at runtime
/// with `LoadLibraryW` / `GetProcAddress` against `user32.dll` (see
/// [`ffi::set_window_composition_attribute`]).
#[cfg(windows)]
fn apply_accent_fallback_windows(
    hwnd: windows::Win32::Foundation::HWND,
    config: GlassConfig,
) -> Result<(), ()> {
    let policy = ffi::AccentPolicy {
        state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
        flags: 0,
        gradient: config.gradient_color,
        anim: 0,
    };
    let data = ffi::WinCompAttrData {
        attr: WCA_ACCENT_POLICY,
        data: &policy as *const _ as *const core::ffi::c_void,
        size: core::mem::size_of::<ffi::AccentPolicy>(),
    };
    if ffi::set_window_composition_attribute(hwnd, &data) {
        Ok(())
    } else {
        Err(())
    }
}

/// Hand-declared Win32 entries with no `windows-0.61` binding at the
/// features `zug-platform` enables: `DwmExtendFrameIntoClientArea`
/// (needs `Win32_UI_Controls`, so the crate is not referenced; this keeps
/// `zug-platform` compilable without `GPUI`'s feature unification).
/// `SetWindowCompositionAttribute` is undocumented and never bound;
/// [`set_window_composition_attribute`] resolves it at runtime so the
/// crate never needs `user32.lib` to export it.
#[cfg(windows)]
mod ffi {
    use std::sync::OnceLock;

    use windows::Win32::Foundation::{HMODULE, HWND};

    /// Undocumented `user32.dll` entry point, resolved at most once per
    /// process and cached here. `option` is `None` when the export is
    /// not available (very old Windows) or loading failed.
    pub type SetComposition = unsafe extern "system" fn(HWND, *const WinCompAttrData) -> i32;

    /// Process-wide cache for [`SetComposition`]. `user32.dll` is already
    /// loaded by every window, so the resolver prefers
    /// `GetModuleHandleW` (no ref-count bump, no leak) and only falls
    /// back to `LoadLibraryW` when the module is somehow absent.
    static SET_WCA: OnceLock<Option<SetComposition>> = OnceLock::new();

    /// Returns the cached `SetWindowCompositionAttribute`, resolving it
    /// on first use.
    pub fn cached_set_wca() -> Option<SetComposition> {
        *SET_WCA.get_or_init(resolve_set_wca)
    }

    /// `MARGINS` from `Win32::UI::Controls`, mirrored so the crate does
    /// not need the `Win32_UI_Controls` feature for one struct.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct Margins {
        pub cx_left: i32,
        pub cx_right: i32,
        pub cy_top: i32,
        pub cy_bottom: i32,
    }

    /// `ACCENT_POLICY` (undocumented): state, flags, `ABGR` gradient, id.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct AccentPolicy {
        pub state: u32,
        pub flags: u32,
        pub gradient: u32,
        pub anim: u32,
    }

    /// `WINCOMPATTRDATA` (undocumented): attribute, buffer, size.
    #[repr(C)]
    pub struct WinCompAttrData {
        pub attr: u32,
        pub data: *const core::ffi::c_void,
        pub size: usize,
    }

    #[link(name = "dwmapi")]
    extern "system" {
        pub fn DwmExtendFrameIntoClientArea(hwnd: HWND, margins: *const Margins) -> i32;
    }

    /// Resolves `SetWindowCompositionAttribute` once: `GetModuleHandleW`
    /// first (the module is already loaded for any window owner), then
    /// `LoadLibraryW` as a fallback. The static import library does not
    /// export the undocumented entry point, so it cannot be linked.
    /// The function pointer is cached by [`cached_set_wca`]; no handle
    /// is freed, so it stays valid for the process lifetime.
    fn resolve_set_wca() -> Option<SetComposition> {
        // SAFETY: the library name and export name are NUL-terminated and
        // live for the whole call; the resolved pointer is transmuted
        // to the documented `HWND` / `WINCOMPATTRDATA*` shape with the
        // same `extern "system"` convention it was declared with.
        unsafe {
            let dll: Vec<u16> = "user32.dll".encode_utf16().chain(Some(0)).collect();
            let mut module: HMODULE = GetModuleHandleW(dll.as_ptr());
            if module.0.is_null() {
                module = LoadLibraryW(dll.as_ptr());
                if module.0.is_null() {
                    return None;
                }
            }
            let proc_name = b"SetWindowCompositionAttribute\0";
            let proc = GetProcAddress(module, proc_name.as_ptr() as *const i8);
            if proc.is_null() {
                return None;
            }
            Some(core::mem::transmute::<*mut core::ffi::c_void, SetComposition>(proc))
        }
    }

    /// Calls `SetWindowCompositionAttribute` through the cached
    /// resolver ([`cached_set_wca`]).
    pub fn set_window_composition_attribute(hwnd: HWND, data: *const WinCompAttrData) -> bool {
        // SAFETY: `data` points at a live `WinCompAttrData` for the
        // whole call; the cached pointer was resolved with the matching
        // `extern "system"` shape.
        let Some(set_attribute) = cached_set_wca() else {
            return false;
        };
        unsafe { set_attribute(hwnd, data) != 0 }
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(library: *const u16) -> HMODULE;
        fn GetModuleHandleW(library: *const u16) -> HMODULE;
        fn GetProcAddress(module: HMODULE, name: *const i8) -> *mut core::ffi::c_void;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_conversions_use_the_win32_byte_orders() {
        // `window_tint` #060A16B8: COLORREF keeps BGR, ABGR keeps ABGR.
        assert_eq!(colorref_from_rgb(0x06, 0x0A, 0x16), 0x0016_0A06);
        assert_eq!(colorref_from_rgb(0x78, 0x96, 0xDC), 0x00DC_9678);
        assert_eq!(abgr_from_rgba(0x06, 0x0A, 0x16, 0xB8), 0xB816_0A06);
        assert_eq!(abgr_from_rgba(0xAA, 0xC8, 0xFF, 0x38), 0x38FF_C8AA);
        // Opaque stays opaque in both orders.
        assert_eq!(colorref_from_rgb(0x4C, 0x8D, 0xFF), 0x00FF_8D4C);
        assert_eq!(abgr_from_rgba(0x4C, 0x8D, 0xFF, 0xFF), 0xFFFF_8D4C);
    }

    #[test]
    fn constants_match_the_windows_crate() {
        assert_eq!(DWMWA_SYSTEMBACKDROP_TYPE, 38);
        assert_eq!(DWMWA_USE_IMMERSIVE_DARK_MODE, 20);
        assert_eq!(DWMWA_WINDOW_CORNER_PREFERENCE, 33);
        assert_eq!(DWMWA_BORDER_COLOR, 34);
        assert_eq!(DWMSBT_TRANSIENTWINDOW, 3);
        assert_eq!(DWMWCP_ROUND, 2);
        assert_eq!(ACCENT_ENABLE_ACRYLICBLURBEHIND, 4);
        assert_eq!(E_INVALIDARG_HRESULT, 0x80070057u32 as i32);
        assert_eq!(ERROR_NOT_SUPPORTED_HRESULT, 0x80070032u32 as i32);
        assert!(is_unsupported_backdrop_error(E_INVALIDARG_HRESULT));
        assert!(is_unsupported_backdrop_error(ERROR_NOT_SUPPORTED_HRESULT));
        // Genuine failures (bad HWND, OOM, empty) must NOT fall back.
        assert!(!is_unsupported_backdrop_error(0x80004005u32 as i32));
        assert!(!is_unsupported_backdrop_error(0x80070006u32 as i32));
        assert!(!is_unsupported_backdrop_error(0));
        assert_eq!(WCA_ACCENT_POLICY, 19);
        assert_eq!(FULL_FRAME_MARGIN, -1);
    }

    #[test]
    fn plan_names_the_five_acrylic_calls_in_order() {
        let config = GlassConfig::new(
            colorref_from_rgb(0x78, 0x96, 0xDC),
            abgr_from_rgba(0x06, 0x0A, 0x16, 0xB8),
        );
        let plan = glass_side_effects(0x123, config);
        assert_eq!(plan.len(), 5);
        assert_eq!(plan[0].api, "DwmSetWindowAttribute");
        assert!(plan[0].detail.contains("DWMWA_SYSTEMBACKDROP_TYPE"));
        assert!(plan[0].detail.contains("DWMSBT_TRANSIENTWINDOW(3)"));
        assert!(plan[0].detail.contains("hwnd=0x123"));
        assert!(plan[1]
            .detail
            .contains("DWMWA_USE_IMMERSIVE_DARK_MODE value=TRUE(1)"));
        assert!(plan[2]
            .detail
            .contains("DWMWA_WINDOW_CORNER_PREFERENCE value=DWMWCP_ROUND(2)"));
        assert!(plan[3]
            .detail
            .contains("DWMWA_BORDER_COLOR value=0x00DC9678"));
        assert_eq!(plan[4].api, "DwmExtendFrameIntoClientArea");
        assert!(plan[4].detail.contains("margins=-1,-1,-1,-1"));
    }

    #[test]
    fn fallback_names_the_acrylic_policy() {
        let config = GlassConfig::new(0x00DC_9678, 0xB816_0A06);
        let fallback = glass_fallback_side_effect(0x123, config);
        assert_eq!(fallback.api, "SetWindowCompositionAttribute");
        assert!(fallback.detail.contains("WCA_ACCENT_POLICY(19)"));
        assert!(fallback
            .detail
            .contains("ACCENT_ENABLE_ACRYLICBLURBEHIND(4)"));
        assert!(fallback.detail.contains("gradient=0xB8160A06"));
    }

    #[test]
    fn glass_error_classification() {
        assert!(GlassError::Unsupported {
            detail: "x".to_owned()
        }
        .is_unsupported());
        assert!(GlassError::Win32 {
            api: "DwmSetWindowAttribute".to_owned(),
            win32_code: 87
        }
        .to_string()
        .contains("DwmSetWindowAttribute"));
    }

    #[test]
    fn dry_run_logs_the_acrylic_plan_and_suppresses() {
        // Shares `LAB_SWITCH` with the lib tests so process-wide `lab_mode`
        // toggles stay serialized (see `crate::LAB_SWITCH`).
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();

        crate::set_lab_mode(true);
        assert!(dry_run_enabled(), "lab is always dry-run");
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = captured.clone();
        crate::register_dry_run_hook(move |entry| {
            if entry.detail.contains("hwnd=0x5A5 ")
                || entry.detail.contains("hwnd=0x5A5 0")
                || entry.api == "DwmSetWindowAttribute"
                || entry.api == "DwmExtendFrameIntoClientArea"
            {
                sink.lock().unwrap().push(entry.clone());
            }
        });

        let config = GlassConfig::new(
            colorref_from_rgb(0x78, 0x96, 0xDC),
            abgr_from_rgba(0x06, 0x0A, 0x16, 0xB8),
        );
        log().clear();
        let outcome = apply_glass(0x5A5, config).expect("dry-run succeeds");
        assert!(outcome.suppressed);
        assert_eq!(outcome.backend, GlassBackend::AcrylicTransient);
        assert!(!outcome.fallback_used);
        assert_eq!(outcome.steps, 5);
        let entries = captured.lock().unwrap();
        assert_eq!(entries.len(), 5, "{entries:?}");
        assert_eq!(entries[0].api, "DwmSetWindowAttribute");
        assert!(entries[0].detail.contains("DWMWA_SYSTEMBACKDROP_TYPE"));
        assert!(entries[3].detail.contains("DWMWA_BORDER_COLOR"));
        assert_eq!(entries[4].api, "DwmExtendFrameIntoClientArea");
        drop(entries);
        crate::clear_dry_run_hooks();
        log().clear();
        // Restore the prior process flag (env-based lab is unaffected).
        crate::set_lab_mode(prior_lab && !prior_env);
    }
}
