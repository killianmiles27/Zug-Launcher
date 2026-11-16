//! SYS-18 Brightness up/down/set.
//!
//! External monitors are driven over DDC/CI: `SetVCPFeature(0x10)`
//! (VCP feature 0x10 is the documented luminance feature) on the
//! physical monitor handle from `GetPhysicalMonitorsFromHMONITOR`
//! (dxva2.dll, hand-declared here — the windows crate feature list
//! does not include dxva2 and `Cargo.toml` is outside this task's
//! owned paths). Internal laptop panels instead expose
//! `WmiMonitorBrightnessMethods` over WMI; the WMI COM chain is not
//! available to this crate's feature set, so the native path drives
//! DDC/CI and reports a clear error when no physical monitor answers.
//!
//! The pure helpers ([`BRIGHTNESS_PRESETS`], [`is_brightness_preset`],
//! [`clamp_brightness`], [`step_brightness`]) mirror the SYS-09 volume
//! helpers and are the assertion surface for the catalog preset rows.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever see
//! the recorded [`crate::catalog::plan_effects`] rows.

/// SYS-18 preset levels shown in the catalog: 0/25/50/75/100 %.
pub const BRIGHTNESS_PRESETS: [u8; 5] = [0, 25, 50, 75, 100];

/// Pinned step for Raise/Lower Brightness (±10 percentage points).
pub const BRIGHTNESS_STEP_PERCENT: i32 = 10;

/// VCP feature code for luminance (brightness) under DDC/CI.
pub const VCP_BRIGHTNESS: u8 = 0x10;

/// `true` when `percent` is one of the pinned presets.
pub fn is_brightness_preset(percent: u8) -> bool {
    BRIGHTNESS_PRESETS.contains(&percent)
}

/// Clamps an arbitrary level into `0..=100`.
pub fn clamp_brightness(percent: i32) -> u8 {
    percent.clamp(0, 100) as u8
}

/// Applies a signed percent delta, clamped to `0..=100`.
pub fn step_brightness(current: u8, delta_percent: i32) -> u8 {
    clamp_brightness(i32::from(current) + delta_percent)
}

/// Largest monitor reply value accepted by [`vcp_percent`].
#[cfg(windows)]
const VCP_MAX: u32 = 100;

/// Maps a raw DDC/CI `GetVCPFeatureAndVCPFeatureReply` reply to a
/// percent. The reply is a `current` value over a `maximum` range;
/// monitors report maxima of 100 (already percent) or a larger scale
/// (e.g. 255), so this normalizes when `maximum > 0` and never
/// divides by zero.
#[cfg(windows)]
fn vcp_percent(current: u32, maximum: u32) -> u8 {
    if maximum == 0 {
        return 0;
    }
    if maximum <= VCP_MAX {
        return clamp_brightness(current as i32);
    }
    let percent = (u64::from(current) * 100).div_ceil(u64::from(maximum));
    clamp_brightness(percent as i32)
}

// ---------------------------------------------------------------------------
// Native DDC/CI (Windows, dxva2.dll hand-declared).
// ---------------------------------------------------------------------------

/// `PHYSICAL_MONITOR` (dxva2api.h): `HANDLE` + `WCHAR[128]` description.
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy)]
struct PhysicalMonitor {
    handle: *mut std::ffi::c_void,
    description: [u16; 128],
}

#[cfg(windows)]
impl Default for PhysicalMonitor {
    fn default() -> Self {
        Self {
            handle: std::ptr::null_mut(),
            description: [0; 128],
        }
    }
}

#[cfg(windows)]
const _: () = {
    // Win64/Win32 PHYSICAL_MONITOR = sizeof(HANDLE) + 128 * 2 bytes (264 on x64).
    assert!(
        std::mem::size_of::<PhysicalMonitor>()
            == std::mem::size_of::<*mut std::ffi::c_void>() + 256
    );
};

#[cfg(windows)]
#[link(name = "dxva2")]
unsafe extern "system" {
    fn GetNumberOfPhysicalMonitorsFromHMONITOR(
        hmon: windows::Win32::Graphics::Gdi::HMONITOR,
        number_of_physical_monitors: *mut u32,
    ) -> windows::core::BOOL;
    fn GetPhysicalMonitorsFromHMONITOR(
        hmon: windows::Win32::Graphics::Gdi::HMONITOR,
        physical_monitor_count: u32,
        physical_monitors: *mut PhysicalMonitor,
    ) -> windows::core::BOOL;
    fn SetVCPFeature(
        monitor_handle: *mut std::ffi::c_void,
        vcp_code: u8,
        new_value: u32,
    ) -> windows::core::BOOL;
    fn GetVCPFeatureAndVCPFeatureReply(
        monitor_handle: *mut std::ffi::c_void,
        vcp_code: u8,
        vcp_type: *mut u32,
        current_value: *mut u32,
        maximum_value: *mut u32,
    ) -> windows::core::BOOL;
    fn DestroyPhysicalMonitors(
        physical_monitor_count: u32,
        physical_monitors: *mut PhysicalMonitor,
    ) -> windows::core::BOOL;
}

/// RAII: the caller must destroy every handle it created, exactly once.
#[cfg(windows)]
struct MonitorScope {
    monitors: Vec<PhysicalMonitor>,
}

#[cfg(windows)]
impl MonitorScope {
    fn new(monitors: Vec<PhysicalMonitor>) -> Self {
        Self { monitors }
    }

    fn monitors(&self) -> &[PhysicalMonitor] {
        &self.monitors
    }
}

#[cfg(windows)]
impl Drop for MonitorScope {
    fn drop(&mut self) {
        if !self.monitors.is_empty() {
            // SAFETY: every handle in `monitors` was created by
            // `GetPhysicalMonitorsFromHMONITOR` for this scope and is
            // destroyed exactly once here.
            unsafe {
                let _ =
                    DestroyPhysicalMonitors(self.monitors.len() as u32, self.monitors.as_mut_ptr());
            }
        }
    }
}

/// One physical monitor handle per display monitor.
///
/// `EnumDisplayMonitors` owns the `HMONITOR`s; this function borrows
/// them for the duration of the call only.
#[cfg(windows)]
fn physical_monitors() -> std::io::Result<MonitorScope> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HMONITOR};

    struct Collector {
        hmonitors: Vec<HMONITOR>,
    }
    extern "system" fn collect(
        hmon: HMONITOR,
        _dc: windows::Win32::Graphics::Gdi::HDC,
        _rect: *mut windows::Win32::Foundation::RECT,
        lparam: LPARAM,
    ) -> BOOL {
        // SAFETY: `lparam` carries the `Collector` allocation created by
        // the caller, which outlives the EnumDisplayMonitors call.
        let collector = unsafe { &mut *(lparam.0 as *mut Collector) };
        collector.hmonitors.push(hmon);
        true.into()
    }
    let mut collector = Collector {
        hmonitors: Vec::new(),
    };
    // SAFETY: `collect` is a valid EnumDisplayMonitors callback and
    // `collector` outlives the call (used synchronously below).
    let enumerated = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut collector as *mut Collector as isize),
        )
    };
    let _ = enumerated;
    let mut monitors = Vec::new();
    for hmon in collector.hmonitors {
        let mut count: u32 = 0;
        // SAFETY: `hmon` is valid during enumeration and `count` receives
        // the physical monitor array length before allocation.
        if !unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.as_bool()
            || count == 0
        {
            continue;
        }
        let mut buf = vec![PhysicalMonitor::default(); count as usize];
        // SAFETY: `buf` has exact capacity `count` of full 264-byte `PHYSICAL_MONITOR` structs.
        let ok = unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, count, buf.as_mut_ptr()) };
        if ok.as_bool() {
            for pm in buf {
                if !pm.handle.is_null() {
                    monitors.push(pm);
                }
            }
        }
    }
    if monitors.is_empty() {
        return Err(std::io::Error::other(
            "no DDC/CI physical monitor found (internal laptop panels need WMI WmiMonitorBrightnessMethods)",
        ));
    }
    Ok(MonitorScope::new(monitors))
}

/// Reads the first monitor's current brightness percent.
#[cfg(windows)]
fn current_brightness() -> std::io::Result<u8> {
    let scope = physical_monitors()?;
    let monitor = scope.monitors().first().ok_or_else(|| {
        std::io::Error::other(
            "no DDC/CI physical monitor found (internal laptop panels need WMI WmiMonitorBrightnessMethods)",
        )
    })?;
    let mut vcp_type: u32 = 0;
    let mut current: u32 = 0;
    let mut maximum: u32 = 0;
    // SAFETY: `monitor.handle` is live inside `scope`, and the three output
    // pointers match the 5-arg `GetVCPFeatureAndVCPFeatureReply` ABI.
    let ok = unsafe {
        GetVCPFeatureAndVCPFeatureReply(
            monitor.handle,
            VCP_BRIGHTNESS,
            &mut vcp_type,
            &mut current,
            &mut maximum,
        )
    };
    if !ok.as_bool() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(vcp_percent(current, maximum))
}

/// Sets `percent` on every discovered physical monitor.
#[cfg(windows)]
fn set_brightness_percent_native(percent: u8) -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "SetVCPFeature",
        format!("vcp=0x{VCP_BRIGHTNESS:02X} level_percent={percent}"),
    ) {
        return Ok(());
    }
    let scope = physical_monitors()?;
    let monitors = scope.monitors();
    if monitors.is_empty() {
        return Err(std::io::Error::other(
            "no DDC/CI physical monitor found (internal laptop panels need WMI WmiMonitorBrightnessMethods)",
        ));
    }
    let mut failures = 0;
    for monitor in monitors {
        // SAFETY: `monitor.handle` is a live handle owned by `scope` for the
        // rest of this call; `percent` is a plain 0..=100 level.
        let ok = unsafe { SetVCPFeature(monitor.handle, VCP_BRIGHTNESS, u32::from(percent)) };
        if !ok.as_bool() {
            failures += 1;
        }
    }
    if failures == monitors.len() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Sets brightness from percent (`0..=100`).
#[cfg(windows)]
pub fn set_brightness_native(percent: u8) -> std::io::Result<()> {
    set_brightness_percent_native(clamp_brightness(i32::from(percent)))
}

/// Raises/lowers brightness by a signed percent delta.
#[cfg(windows)]
pub fn adjust_brightness_native(delta_percent: i32) -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "SetVCPFeature",
        format!("vcp=0x{VCP_BRIGHTNESS:02X} delta_percent={delta_percent}"),
    ) {
        return Ok(());
    }
    let current = current_brightness()?;
    set_brightness_percent_native(step_brightness(current, delta_percent))
}

#[cfg(not(windows))]
pub fn set_brightness_native(_percent: u8) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(not(windows))]
pub fn adjust_brightness_native(_delta_percent: i32) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_pinned() {
        assert_eq!(BRIGHTNESS_PRESETS, [0, 25, 50, 75, 100]);
        for preset in BRIGHTNESS_PRESETS {
            assert!(is_brightness_preset(preset), "{preset} must be a preset");
        }
        assert!(!is_brightness_preset(1));
        assert!(!is_brightness_preset(99));
        assert!(!is_brightness_preset(101));
    }

    #[test]
    fn clamp_and_step_edges() {
        assert_eq!(clamp_brightness(-5), 0);
        assert_eq!(clamp_brightness(0), 0);
        assert_eq!(clamp_brightness(42), 42);
        assert_eq!(clamp_brightness(100), 100);
        assert_eq!(clamp_brightness(10_000), 100);
        assert_eq!(step_brightness(0, BRIGHTNESS_STEP_PERCENT), 10);
        assert_eq!(step_brightness(100, BRIGHTNESS_STEP_PERCENT), 100);
        assert_eq!(step_brightness(0, -BRIGHTNESS_STEP_PERCENT), 0);
        assert_eq!(step_brightness(50, BRIGHTNESS_STEP_PERCENT), 60);
        assert_eq!(step_brightness(50, -BRIGHTNESS_STEP_PERCENT), 40);
    }

    #[test]
    fn vcp_code_is_luminance() {
        // DDC/CI VCP 0x10 is the documented brightness feature; the
        // catalog plans pin it (see `brightness_percent_helper_…`).
        assert_eq!(std::hint::black_box(VCP_BRIGHTNESS), 0x10);
    }

    #[cfg(windows)]
    #[test]
    fn vcp_percent_normalizes_monitor_scales() {
        for (current, maximum, want) in [
            (0u32, 100u32, 0u8),
            (50, 100, 50),
            (100, 100, 100),
            (128, 255, 51),
            (255, 255, 100),
            (10, 0, 0), // degenerate maximum never divides by zero
        ] {
            assert_eq!(
                vcp_percent(current, maximum),
                want,
                "current={current} maximum={maximum}"
            );
        }
    }

    #[test]
    fn brightness_percent_helper_matches_catalog_presets() {
        use crate::catalog::*;
        let presets: Vec<SystemCommand> = catalog()
            .into_iter()
            .filter(|c| c.brightness_percent().is_some())
            .collect();
        assert_eq!(presets.len(), 5);
        for command in &presets {
            let percent = command.brightness_percent().expect("preset");
            assert!(is_brightness_preset(percent), "{command:?}");
            assert!(plan_effects(*command)[0]
                .detail
                .contains(&format!("level_percent={percent}")));
            assert!(plan_effects(*command)[0].detail.contains("0x10"));
        }
        assert_eq!(SystemCommand::BrightnessUp.brightness_percent(), None);
        assert_eq!(SystemCommand::ToggleHdr.brightness_percent(), None);
    }
}
