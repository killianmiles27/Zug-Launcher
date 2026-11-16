//! SYS-25 Toggle Airplane Mode.
//!
//! Airplane mode is a collective radio state: when any radio is on,
//! toggling turns every radio off (airplane on); when every radio is
//! already off, toggling turns every radio back on (airplane off).
//! The primitive is `Radio::GetRadiosAsync` + `SetStateAsync` on
//! each radio.
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever
//! see the recorded [`crate::catalog::plan_effects`] rows; the
//! native gates again so a direct call from a future shell path
//! cannot touch radios in dry-run (AGENTS.md §2.4, LAB-09).

/// Pure rule: with `any_radio_on`, the next collective state is
/// "all off" (airplane on). Returns `true` when airplane should be on.
pub fn airplane_on_after(any_radio_on: bool) -> bool {
    any_radio_on
}

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

/// Toggles airplane mode (all radios off/on).
///
/// Returns `true` when airplane mode is on after the call.
/// Gated by the caller in `exec`; gates again here.
#[cfg(windows)]
pub fn toggle_airplane_mode_native() -> std::io::Result<bool> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    if zug_platform::skip_if_dry_run(
        "Radio::SetStateAsync",
        "kind=allRadios action=toggle_airplane airplaneMode=toggle(all radios Off/On)",
    ) {
        return Ok(true);
    }
    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = toggle_airplane_mode_inner();
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn toggle_airplane_mode_inner() -> std::io::Result<bool> {
    use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioState};
    let access = Radio::RequestAccessAsync()
        .map_err(std::io::Error::other)?
        .get()
        .map_err(std::io::Error::other)?;
    if access != RadioAccessStatus::Allowed {
        return Err(std::io::Error::other("radio access denied"));
    }
    let radios = Radio::GetRadiosAsync()
        .map_err(std::io::Error::other)?
        .get()
        .map_err(std::io::Error::other)?;
    let count = radios.Size().map_err(std::io::Error::other)?;
    if count == 0 {
        return Err(std::io::Error::other("no radios found"));
    }
    let mut any_on = false;
    for index in 0..count {
        let radio = radios.GetAt(index).map_err(std::io::Error::other)?;
        if radio.State().map_err(std::io::Error::other)? == RadioState::On {
            any_on = true;
            break;
        }
    }
    let airplane_on = airplane_on_after(any_on);
    let target = if airplane_on {
        RadioState::Off
    } else {
        RadioState::On
    };
    for index in 0..count {
        let radio = radios.GetAt(index).map_err(std::io::Error::other)?;
        let status = radio
            .SetStateAsync(target)
            .map_err(std::io::Error::other)?
            .get()
            .map_err(std::io::Error::other)?;
        if status != RadioAccessStatus::Allowed {
            return Err(std::io::Error::other("radio state change denied"));
        }
    }
    Ok(airplane_on)
}

#[cfg(not(windows))]
pub fn toggle_airplane_mode_native() -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airplane_inverts_radio_state() {
        assert!(airplane_on_after(true));
        assert!(!airplane_on_after(false));
    }
}
