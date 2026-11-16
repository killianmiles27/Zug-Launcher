//! SYS-09 + SYS-12 endpoint volume on the default render/capture endpoint.
//!
//! The pure helpers ([`clamp_percent`], [`percent_to_scalar`],
//! [`step_percent`], [`is_volume_preset`], [`VOLUME_PRESETS`]) are the
//! assertion surface: catalog preset rows (0/25/50/75/100) and the ±10
//! Raise/Lower step are proven here without touching Win32.
//!
//! The native half resolves the default `IMMDevice`
//! (`eRender`/`eCapture` + `eConsole`) through `IMMDeviceEnumerator`,
//! activates `IAudioEndpointVolume` (`IMMDevice::Activate`), and calls
//! `Get/SetMasterVolumeLevelScalar` / `Get/SetMute`.
//!
//! **Dry-run**: these functions only run outside dry-run —
//! [`crate::exec`] gates every catalog dispatch through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever see the
//! recorded [`catalog::plan_effects`] rows (AGENTS.md §2.4, LAB-09).

/// SYS-09 preset levels shown in the catalog: 0/25/50/75/100 %.
pub const VOLUME_PRESETS: [u8; 5] = [0, 25, 50, 75, 100];

/// Pinned step for Raise/Lower Volume (±10 percentage points).
pub const VOLUME_STEP_PERCENT: i32 = 10;

/// `true` when `percent` is one of the pinned presets.
pub fn is_volume_preset(percent: u8) -> bool {
    VOLUME_PRESETS.contains(&percent)
}

/// Clamps an arbitrary level into `0..=100`.
pub fn clamp_percent(percent: i32) -> u8 {
    percent.clamp(0, 100) as u8
}

/// Converts a `0..=100` percent level to the `0.0..=1.0` scalar
/// `IAudioEndpointVolume` expects.
pub fn percent_to_scalar(percent: u8) -> f32 {
    f32::from(percent.clamp(0, 100)) / 100.0
}

/// Converts a `0.0..=1.0` scalar back to a `0..=100` percent level
/// (saturating, rounded).
pub fn scalar_to_percent(scalar: f32) -> u8 {
    if !scalar.is_finite() {
        return 0;
    }
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Applies a signed percent delta, clamped to `0..=100`.
pub fn step_percent(current: u8, delta_percent: i32) -> u8 {
    clamp_percent(i32::from(current) + delta_percent)
}

// ---------------------------------------------------------------------------
// Native endpoint volume (Windows, COM balanced per call).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

// windows-rs 0.61: `EDataFlow`/`ERole` are repr(transparent) newtypes
// with NO associated constants (only `EDataFlow_enum_count` etc.). The
// documented values from mmdeviceapi.h are eRender=0, eCapture=1,
// eConsole=0, eMultimedia=1, eCommunications=2.
#[cfg(windows)]
pub(crate) const E_RENDER: windows::Win32::Media::Audio::EDataFlow =
    windows::Win32::Media::Audio::EDataFlow(0);
#[cfg(windows)]
pub(crate) const E_CAPTURE: windows::Win32::Media::Audio::EDataFlow =
    windows::Win32::Media::Audio::EDataFlow(1);
#[cfg(windows)]
pub(crate) const E_CONSOLE: windows::Win32::Media::Audio::ERole =
    windows::Win32::Media::Audio::ERole(0);

/// `CLSID_MMDeviceEnumerator` (`{BCDE0395-84E9-4F2D-BEB6-FFDB47D8F66E}`),
/// the documented coclass for `IMMDeviceEnumerator`.
#[cfg(windows)]
pub(crate) const CLSID_MMDEVICEENUMERATOR: windows::core::GUID =
    windows::core::GUID::from_u128(0xbcde0395_84e9_4f2d_beb6_ffdb47d8f66e);

/// Creates the `IMMDeviceEnumerator` (no `new()` in windows-rs 0.61).
#[cfg(windows)]
pub(crate) fn device_enumerator(
) -> std::io::Result<windows::Win32::Media::Audio::IMMDeviceEnumerator> {
    use windows::core::IUnknown;
    use windows::Win32::Media::Audio::IMMDeviceEnumerator;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    // SAFETY: CLSCTX_ALL (in-proc + local server) and the documented
    // MMDeviceEnumerator CLSID; the generic form queries for
    // IID_IMMDeviceEnumerator. A null punkouter is required here.
    unsafe {
        CoCreateInstance::<Option<&IUnknown>, IMMDeviceEnumerator>(
            &CLSID_MMDEVICEENUMERATOR,
            None,
            CLSCTX_ALL,
        )
    }
    .map_err(std::io::Error::other)
}

/// Default `IMMDevice` for one flow + role (see `device_enumerator`).
#[cfg(windows)]
pub(crate) fn device_enumerator_for(
    flow: windows::Win32::Media::Audio::EDataFlow,
    role: windows::Win32::Media::Audio::ERole,
) -> std::io::Result<windows::Win32::Media::Audio::IMMDevice> {
    let enumerator = device_enumerator()?;
    // SAFETY: `enumerator` is a live IMMDeviceEnumerator; the call reads
    // the current default device for the flow/role.
    unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }.map_err(std::io::Error::other)
}

/// Resolves the default endpoint volume for one flow.
#[cfg(windows)]
pub(crate) fn default_endpoint_volume(
    render: bool,
) -> std::io::Result<windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = default_endpoint_volume_inner(render);
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn default_endpoint_volume_inner(
    render: bool,
) -> std::io::Result<windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;

    let enumerator = device_enumerator()?;
    let flow = if render { E_RENDER } else { E_CAPTURE };
    // SAFETY: `enumerator` is a live IMMDeviceEnumerator; the call just
    // reads the current default device for the flow + console role.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(flow, E_CONSOLE) }
        .map_err(std::io::Error::other)?;
    // `Activate` (gated behind StructuredStorage/Variant features we do
    // not enable) is `QueryInterface(IID_IAudioEndpointVolume)` on the
    // device; `Interface::cast` is that same QI. SAFETY: `device` is a
    // live IMMDevice; cast returns an owned AddRef'd interface.
    device
        .cast::<IAudioEndpointVolume>()
        .map_err(std::io::Error::other)
}

/// Current render-endpoint master volume as percent.
#[cfg(windows)]
pub fn render_volume_percent() -> std::io::Result<u8> {
    let volume = default_endpoint_volume(true)?;
    // SAFETY: `volume` is a live IAudioEndpointVolume; the scalar read only
    // inspects endpoint state.
    let scalar = unsafe { volume.GetMasterVolumeLevelScalar() }.map_err(std::io::Error::other)?;
    Ok(scalar_to_percent(scalar))
}

/// Current capture-endpoint mute state.
#[cfg(windows)]
pub fn capture_muted() -> std::io::Result<bool> {
    let volume = default_endpoint_volume(false)?;
    // SAFETY: `volume` is a live IAudioEndpointVolume on the capture side.
    let muted = unsafe { volume.GetMute() }.map_err(std::io::Error::other)?;
    Ok(muted.as_bool())
}

/// Sets render volume from percent (`0..=100`).
#[cfg(windows)]
pub fn set_render_volume_percent(percent: u8) -> std::io::Result<()> {
    let volume = default_endpoint_volume(true)?;
    let scalar = percent_to_scalar(percent);
    // SAFETY: `volume` is live; scalar is a finite `0.0..=1.0` level and a
    // null event context means no callback tag.
    unsafe { volume.SetMasterVolumeLevelScalar(scalar, std::ptr::null()) }
        .map_err(std::io::Error::other)
}

/// Raises/lowers render volume by a signed percent delta.
#[cfg(windows)]
pub fn adjust_render_volume(delta_percent: i32) -> std::io::Result<()> {
    let current = render_volume_percent()?;
    set_render_volume_percent(step_percent(current, delta_percent))
}

/// Sets render-endpoint mute.
#[cfg(windows)]
pub fn set_render_muted(muted: bool) -> std::io::Result<()> {
    let volume = default_endpoint_volume(true)?;
    // SAFETY: `volume` is live; the bool maps to the documented mute flag.
    unsafe { volume.SetMute(muted, std::ptr::null()) }.map_err(std::io::Error::other)
}

/// Toggles capture-endpoint mute, returning the *new* state.
#[cfg(windows)]
pub fn toggle_capture_muted() -> std::io::Result<bool> {
    let next = !capture_muted()?;
    let volume = default_endpoint_volume(false)?;
    // SAFETY: `volume` is live; `next` is the exact flag to apply.
    unsafe { volume.SetMute(next, std::ptr::null()) }.map_err(std::io::Error::other)?;
    Ok(next)
}

// Non-Windows stubs — lab/tests never reach them (dry-run gate in exec).

#[cfg(not(windows))]
pub fn render_volume_percent() -> std::io::Result<u8> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn capture_muted() -> std::io::Result<bool> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn set_render_volume_percent(_percent: u8) -> std::io::Result<()> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn adjust_render_volume(_delta_percent: i32) -> std::io::Result<()> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn set_render_muted(_muted: bool) -> std::io::Result<()> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn toggle_capture_muted() -> std::io::Result<bool> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_pinned() {
        assert_eq!(VOLUME_PRESETS, [0, 25, 50, 75, 100]);
        for preset in VOLUME_PRESETS {
            assert!(is_volume_preset(preset), "{preset} must be a preset");
        }
        assert!(!is_volume_preset(1));
        assert!(!is_volume_preset(99));
        assert!(!is_volume_preset(101));
    }

    #[test]
    fn clamp_and_step_edges() {
        assert_eq!(clamp_percent(-5), 0);
        assert_eq!(clamp_percent(0), 0);
        assert_eq!(clamp_percent(42), 42);
        assert_eq!(clamp_percent(100), 100);
        assert_eq!(clamp_percent(10_000), 100);
        assert_eq!(step_percent(0, VOLUME_STEP_PERCENT), 10);
        assert_eq!(step_percent(100, VOLUME_STEP_PERCENT), 100);
        assert_eq!(step_percent(0, -VOLUME_STEP_PERCENT), 0);
        assert_eq!(step_percent(50, VOLUME_STEP_PERCENT), 60);
        assert_eq!(step_percent(50, -VOLUME_STEP_PERCENT), 40);
        assert_eq!(step_percent(95, 25), 100);
        assert_eq!(step_percent(5, -25), 0);
    }

    #[test]
    fn scalar_round_trips() {
        for percent in [0u8, 10, 25, 50, 75, 90, 100] {
            assert_eq!(scalar_to_percent(percent_to_scalar(percent)), percent);
        }
        assert_eq!(percent_to_scalar(0), 0.0);
        assert_eq!(percent_to_scalar(50), 0.5);
        assert_eq!(percent_to_scalar(100), 1.0);
        assert_eq!(scalar_to_percent(0.0), 0);
        assert_eq!(scalar_to_percent(1.0), 100);
        assert_eq!(scalar_to_percent(-1.0), 0);
        assert_eq!(scalar_to_percent(2.0), 100);
        assert_eq!(scalar_to_percent(f32::NAN), 0);
        assert_eq!(scalar_to_percent(f32::INFINITY), 0);
    }

    #[test]
    fn volume_percent_helper_matches_catalog_presets() {
        use crate::catalog::*;
        let presets: Vec<SystemCommand> = catalog()
            .into_iter()
            .filter(|c| c.volume_percent().is_some())
            .collect();
        assert_eq!(presets.len(), 5);
        for command in &presets {
            let percent = command.volume_percent().expect("preset");
            assert!(is_volume_preset(percent), "{command:?}");
            assert_eq!(percent_to_scalar(percent), f32::from(percent) / 100.0);
            // The plan detail must name the same level.
            assert!(plan_effects(*command)[0]
                .detail
                .contains(&format!("level_percent={percent}")));
        }
        assert_eq!(SystemCommand::VolumeUp.volume_percent(), None);
        assert_eq!(SystemCommand::MuteVolume.volume_percent(), None);
    }
}
