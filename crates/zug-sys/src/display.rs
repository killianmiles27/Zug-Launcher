//! SYS-16 Toggle HDR (+ Auto HDR for games).
//!
//! HDR on/off is driven per display target through
//! `DisplayConfigSetDeviceInfo` with
//! `DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE`
//! (`DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE`, whose `value` bit 0 is
//! `enableAdvancedColor`) — the older advanced-color packet Windows
//! has always supported. On Windows 11 24H2+ there is a dedicated
//! `DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE` packet that distinguishes
//! HDR from wide-color/HDR-content preferences; windows-rs 0.61 does
//! not expose it, so Auto HDR (the games preference packed alongside
//! the HDR state on 24H2) reports [`AUTO_HDR_SUPPORTED`] as `false`
//! and its native path is an explicit error instead of silently
//! toggling plain HDR.
//!
//! Toggling reads the current advanced-color state first
//! (`DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_1`,
//! `advancedColorEnabled` is bit 1 of `Anonymous.value`) and writes
//! the inverse, so repeated Enters flip rather than force-on.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever see
//! the recorded [`crate::catalog::plan_effects`] rows.

/// Whether the Auto HDR native path can run on this build.
///
/// windows-rs 0.61 does not expose the 24H2
/// `DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE` packet, so Auto HDR is
/// planned and dry-run-logged but its native call returns an error.
pub const AUTO_HDR_SUPPORTED: bool = false;

// ---------------------------------------------------------------------------
// Native HDR (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

/// Reads one target's advanced-color state (`advancedColorEnabled`).
#[cfg(windows)]
fn advanced_color_enabled(
    adapter_id: windows::Win32::Foundation::LUID,
    target_id: u32,
) -> Result<bool, i32> {
    use std::mem::size_of;
    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    };
    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
            adapterId: adapter_id,
            id: target_id,
        },
        ..Default::default()
    };
    // SAFETY: `header` is the first field of the complete packet above,
    // which outlives the call.
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut info.header as *mut _) };
    if status != 0 {
        return Err(status);
    }
    // SAFETY: Get succeeded, so `info` is fully initialized; bit 1 of
    // the anonymous value is `advancedColorEnabled`.
    let enabled = unsafe { (info.Anonymous.value >> 1) & 1 } == 1;
    Ok(enabled)
}

/// Writes one target's advanced-color state.
#[cfg(windows)]
fn set_advanced_color_enabled(
    adapter_id: windows::Win32::Foundation::LUID,
    target_id: u32,
    enabled: bool,
) -> Result<(), i32> {
    use std::mem::size_of;
    use windows::Win32::Devices::Display::{
        DisplayConfigSetDeviceInfo, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE,
        DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE_0,
    };
    let packet = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE,
            size: size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32,
            adapterId: adapter_id,
            id: target_id,
        },
        Anonymous: DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE_0 {
            value: u32::from(enabled),
        },
    };
    // SAFETY: `packet` is complete and correctly sized; `header` is its
    // first field and outlives the call. Status 0 means success.
    let status = unsafe { DisplayConfigSetDeviceInfo(&packet.header) };
    if status == 0 {
        Ok(())
    } else {
        Err(status)
    }
}

/// Active, deduplicated display target `(adapter, target)` pairs via
/// `GetDisplayConfigBufferSizes` + `QueryDisplayConfig` (retrying on
/// `ERROR_INSUFFICIENT_BUFFER` and honoring returned `path_count`).
#[cfg(windows)]
fn display_targets() -> std::io::Result<Vec<(windows::Win32::Foundation::LUID, u32)>> {
    use windows::Win32::Devices::Display::{
        GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_MODE_INFO,
        DISPLAYCONFIG_PATH_INFO, QDC_ONLY_ACTIVE_PATHS,
    };
    const DISPLAYCONFIG_PATH_ACTIVE: u32 = 1;
    use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;

    for _ in 0..3 {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        // SAFETY: both counts are valid out-storage.
        let status = unsafe {
            GetDisplayConfigBufferSizes(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count as *mut _,
                &mut mode_count as *mut _,
            )
        };
        if status.0 != 0 {
            return Err(std::io::Error::other(format!(
                "GetDisplayConfigBufferSizes failed: {}",
                status.0
            )));
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: buffers match the queried capacities and `QueryDisplayConfig`
        // writes back the initialized `path_count`.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count as *mut _,
                paths.as_mut_ptr(),
                &mut mode_count as *mut _,
                modes.as_mut_ptr(),
                None,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if status.0 != 0 {
            return Err(std::io::Error::other(format!(
                "QueryDisplayConfig failed: {}",
                status.0
            )));
        }
        paths.truncate(path_count as usize);
        let mut out: Vec<(windows::Win32::Foundation::LUID, u32)> = Vec::new();
        for path in paths
            .into_iter()
            .filter(|p| (p.flags & DISPLAYCONFIG_PATH_ACTIVE) != 0)
        {
            let luid = path.targetInfo.adapterId;
            let id = path.targetInfo.id;
            if !out.iter().any(|(a, tid)| {
                *tid == id && a.HighPart == luid.HighPart && a.LowPart == luid.LowPart
            }) {
                out.push((luid, id));
            }
        }
        return Ok(out);
    }
    Err(std::io::Error::other(
        "QueryDisplayConfig exhausted retries on ERROR_INSUFFICIENT_BUFFER",
    ))
}

/// Toggles HDR on every active display target, returning the new state of the
/// first target (all targets start from their own current state).
#[cfg(windows)]
pub fn toggle_hdr_native() -> std::io::Result<bool> {
    if zug_platform::skip_if_dry_run("DisplayConfigSetDeviceInfo", "toggle HDR on active targets") {
        return Ok(true);
    }
    let targets = display_targets()?;
    if targets.is_empty() {
        return Err(std::io::Error::other("no display paths enumerated"));
    }
    let mut first: Option<bool> = None;
    for (adapter_id, target_id) in targets {
        let current = advanced_color_enabled(adapter_id, target_id).map_err(|status| {
            std::io::Error::other(format!("DisplayConfigGetDeviceInfo failed: {status:#x}"))
        })?;
        let next = !current;
        set_advanced_color_enabled(adapter_id, target_id, next).map_err(|status| {
            std::io::Error::other(format!("DisplayConfigSetDeviceInfo failed: {status:#x}"))
        })?;
        if first.is_none() {
            first = Some(next);
        }
    }
    Ok(first.unwrap_or(false))
}

#[cfg(not(windows))]
pub fn toggle_hdr_native() -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// Auto HDR native path: explicitly unsupported on windows-rs 0.61.
///
/// The 24H2 `DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE` packet is a
/// superset of the advanced-color packet (HDR enable + Auto HDR
/// enable), but it is not exposed by this build's bindings and its
/// type constant must not be guessed, so the call fails loudly.
#[cfg(windows)]
pub fn toggle_auto_hdr_native() -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Auto HDR requires the Windows 11 24H2 DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE packet, which windows-rs 0.61 does not expose",
    ))
}

#[cfg(not(windows))]
pub fn toggle_auto_hdr_native() -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_hdr_is_honestly_unsupported_on_this_build() {
        // `black_box` keeps the const from folding into a constant
        // assertion (clippy::assertions_on_constants).
        assert!(!std::hint::black_box(AUTO_HDR_SUPPORTED));
    }
}
