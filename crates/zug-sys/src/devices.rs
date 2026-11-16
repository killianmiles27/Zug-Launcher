//! SYS-11 sound output/input device switching.
//!
//! [`AudioDevice`] is the pure model: one enumerated endpoint + whether it
//! is the current default. [`next_device`] is the cyclic "switch to the
//! next device" helper the shell uses for quick switching.
//!
//! The native half enumerates endpoints with the documented
//! `IMMDeviceEnumerator::EnumAudioEndpoints` and switches the default with
//! the *undocumented* `IPolicyConfig::SetDefaultEndpoint` (policyconfigclient,
//! reverse-engineered — see the vtable notes on the native switch below).
//! That seam only runs outside dry-run; [`crate::exec`]/[`crate::devices`]
//! callers record the `IPolicyConfig::SetDefaultEndpoint` intent in lab
//! (AGENTS.md §2.4, LAB-09).

/// Which direction an audio device serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioDeviceKind {
    /// Render (speakers / headphones).
    Output,
    /// Capture (microphone).
    Input,
}

impl AudioDeviceKind {
    /// Core Audio flow name used in log details (`eRender`/`eCapture`).
    pub fn flow_name(self) -> &'static str {
        match self {
            Self::Output => "eRender",
            Self::Input => "eCapture",
        }
    }
}

/// One enumerated audio endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    /// Stable endpoint id (`\\?\SWD\MMDEVAPI\{0.0.0.…}.{guid}`).
    pub id: String,
    /// Human-facing name (friendly name when available, else the id tail).
    pub name: String,
    /// Render or capture.
    pub kind: AudioDeviceKind,
    /// Current default for `role = eConsole`.
    pub is_default: bool,
}

impl AudioDevice {
    /// Builds a device, trimming surrounding whitespace from `id`.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        kind: AudioDeviceKind,
        is_default: bool,
    ) -> Self {
        Self {
            id: id.into().trim().to_owned(),
            name: name.into(),
            kind,
            is_default,
        }
    }
}

/// Returns the next device in `devices` after `current_id`, wrapping at
/// the end. `None` when the list is empty or `current_id` is unknown
/// (callers may then pick `devices.first()` explicitly).
pub fn next_device<'a>(devices: &'a [AudioDevice], current_id: &str) -> Option<&'a AudioDevice> {
    if devices.is_empty() {
        return None;
    }
    let index = devices.iter().position(|d| d.id == current_id)?;
    Some(&devices[(index + 1) % devices.len()])
}

/// Validates a switch target: non-empty id, known device, device kind
/// matches the requested flow.
pub fn validate_switch(
    devices: &[AudioDevice],
    device_id: &str,
    want: AudioDeviceKind,
) -> Result<(), String> {
    if device_id.trim().is_empty() {
        return Err("audio device id is empty".to_owned());
    }
    let device = devices
        .iter()
        .find(|d| d.id == device_id)
        .ok_or_else(|| format!("unknown audio device {device_id:?}"))?;
    if device.kind != want {
        return Err(format!(
            "device {} serves {:?}, expected {:?}",
            device.name, device.kind, want
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Native enumeration + switch (Windows; never reached in dry-run).
// ---------------------------------------------------------------------------

#[cfg(windows)]
pub fn enumerate_devices_native(kind: AudioDeviceKind) -> std::io::Result<Vec<AudioDevice>> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = enumerate_devices_inner(kind);
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn enumerate_devices_inner(kind: AudioDeviceKind) -> std::io::Result<Vec<AudioDevice>> {
    enumerate_all(kind)
}

// The real implementation is in `enumerate_devices_native` below (kept
// separate because the enumerator itself — not the default device — is
// the working object here).

#[cfg(windows)]
fn enumerate_all(flow_kind: AudioDeviceKind) -> std::io::Result<Vec<AudioDevice>> {
    use windows::core::IUnknown;
    use windows::Win32::Media::Audio::{
        IMMDevice, IMMDeviceEnumerator, DEVICE_STATE, DEVICE_STATEMASK_ALL,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let flow = match flow_kind {
        AudioDeviceKind::Output => crate::audio::E_RENDER,
        AudioDeviceKind::Input => crate::audio::E_CAPTURE,
    };
    // SAFETY: documented MMDeviceEnumerator CLSID + CLSCTX_ALL; generic
    // creation queries IID_IMMDeviceEnumerator.
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IMMDeviceEnumerator>(
            &crate::audio::CLSID_MMDEVICEENUMERATOR,
            None,
            CLSCTX_ALL,
        )
    }
    .map_err(std::io::Error::other)?;
    // SAFETY: `enumerator` is live; mask = all device-state bits;
    // out-param is caller-owned.
    let collection =
        unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE(DEVICE_STATEMASK_ALL)) }
            .map_err(std::io::Error::other)?;
    // SAFETY: `enumerator` is live; default-device read for `is_default`.
    let default_device: Option<IMMDevice> =
        unsafe { enumerator.GetDefaultAudioEndpoint(flow, crate::audio::E_CONSOLE) }.ok();
    let default_id = default_device.as_ref().and_then(device_id_of);
    // SAFETY: `collection` is live; count is a small u32 read.
    let count = unsafe { collection.GetCount() }.map_err(std::io::Error::other)?;
    let mut devices = Vec::with_capacity(count as usize);
    for index in 0..count {
        // SAFETY: index < count; returns an AddRef'd device.
        let device = unsafe { collection.Item(index) }.map_err(std::io::Error::other)?;
        let id = device_id_of(&device)
            .ok_or_else(|| std::io::Error::other("IMMDevice::GetId returned null"))?;
        let is_default = default_id.as_deref() == Some(id.as_str());
        devices.push(AudioDevice::new(
            id.clone(),
            id_tail(&id),
            flow_kind,
            is_default,
        ));
    }
    Ok(devices)
}

#[cfg(windows)]
fn device_id_of(device: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    // SAFETY: `device` is a live IMMDevice; GetId returns a COM-allocated
    // PWSTR owned by the caller.
    let id = unsafe { device.GetId() }.ok()?;
    if id.is_null() {
        return None;
    }
    // SAFETY: `id` is a NUL-terminated COM string; copied once, then
    // freed with CoTaskMemFree exactly once below.
    let text = unsafe { id.to_string() }.unwrap_or_default();
    // SAFETY: `id` was allocated by COM and is freed exactly once here.
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(id.0 as *const _)) };
    (!text.is_empty()).then_some(text)
}

/// Short display tail of a device id (after the last `'.'`).
pub fn id_tail(id: &str) -> String {
    match id.rfind('.') {
        Some(index) => id[index + 1..].to_owned(),
        None => id.to_owned(),
    }
}

// --- IPolicyConfig (undocumented; reverse-engineered, slot 3 only) ---------
//
// `IPolicyConfig` lives in policyconfigclient.dll and is not in the Windows
// SDK. The layout below follows the long-standing reverse-engineered
// definition used by EndpointSwitcher (C#) and SoundVolumeView:
//
// * `CLSID {870AF99C-171D-4F9E-AF0D-E63DF40C2BC9}` (policyconfigclient)
// * `IID   {F8679F50-9274-4E8A-9CF9-70B7D115395C}` (IPolicyConfig)
// * vtable slot 3 (first method after IUnknown) is
//   `HRESULT SetDefaultEndpoint(LPCWSTR pwstrId, ERole role)`.
//   Only slot 3 is ever bound here, so the offsets of slots 4+ do not
//   matter; the IUnknown triple below is the standard COM prefix.
//
// Both GUIDs above were taken verbatim from the EndpointSwitcher /
// SoundVolumeView sources (which target them as `CoCreateInstance` args);
// `ERole` values are the documented `mmdeviceapi.h` enum (eConsole = 0).

#[cfg(windows)]
pub(crate) const POLICY_CONFIG_CLSID: windows::core::GUID = windows::core::GUID::from_values(
    0x870af99c,
    0x171d,
    0x4f9e,
    [0xaf, 0x0d, 0xe6, 0x3d, 0xf4, 0x0c, 0x2b, 0xc9],
);
#[cfg(windows)]
#[allow(dead_code)] // documented raw-QI contract; native binds slot 3 only
pub(crate) const POLICY_CONFIG_IID: windows::core::GUID =
    // Referenced by documentation: the native switch binds only slot 3
    // via the IUnknown identity pointer — so the IID keyword stays the
    // visible contract for future raw-QI call sites.
    windows::core::GUID::from_values(
        0xf8679f50,
        0x9274,
        0x4e8a,
        [0x9c, 0xf9, 0x70, 0xb7, 0xd1, 0x15, 0x39, 0x5c],
    );

#[cfg(windows)]
#[repr(C)]
struct PolicyConfigVtbl {
    base: windows::core::IUnknown_Vtbl,
    set_default_endpoint: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        windows::core::PCWSTR,
        i32,
    ) -> windows::core::HRESULT,
}

/// Switches the default device via `IPolicyConfig::SetDefaultEndpoint`.
#[cfg(windows)]
pub fn set_default_device_native(device_id: &str, kind: AudioDeviceKind) -> std::io::Result<()> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    if device_id.is_empty() || device_id.contains(0 as char) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "audio device id is empty or contains NUL",
        ));
    }
    let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = set_default_device_inner(windows::core::PCWSTR(wide.as_ptr()), kind);
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn set_default_device_inner(
    id: windows::core::PCWSTR,
    _kind: AudioDeviceKind,
) -> std::io::Result<()> {
    use windows::core::IUnknown;
    use windows::core::Interface;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    // windows-rs 0.61 has no IPolicyConfig wrapper, so `CoCreateInstance`
    // 5-arg (raw IID) doesn't exist; the generic 3-arg form with
    // `IUnknown` creates the object and returns its IUnknown — and the
    // object vtable at that pointer IS the IPolicyConfig vtable (the
    // classic undocumented-policyconfigclient route used by
    // EndpointSwitcher/SoundVolumeView; slot 3 is SetDefaultEndpoint).
    //
    // SAFETY: CLSCTX_INPROC_SERVER matches policyconfigclient's in-proc
    // class registration; the returned IUnknown is an owned AddRef.
    let unknown: IUnknown = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IUnknown>(
            &POLICY_CONFIG_CLSID,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(std::io::Error::other)?;
    let ptr = unknown.as_raw();
    if ptr.is_null() {
        return Err(std::io::Error::other("IPolicyConfig: null interface"));
    }
    // SAFETY: `ptr` points at the object's vtable (IUnknown prefix +
    // slot 3 = SetDefaultEndpoint per the header above). The wide id is
    // NUL-terminated and outlives the call; ERole eConsole = 0.
    let vtbl = unsafe { *(ptr as *const *const PolicyConfigVtbl) };
    // SAFETY: see above; `unknown` keeps the reference alive for the call.
    let call = unsafe { (*vtbl).set_default_endpoint };
    // SAFETY: see above. `unknown` Releases on drop at scope end.
    let status = unsafe { call(ptr, id, 0) };
    if status.is_err() {
        return Err(std::io::Error::other(format!(
            "IPolicyConfig::SetDefaultEndpoint failed: {status:?}"
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn enumerate_devices_native(_kind: AudioDeviceKind) -> std::io::Result<Vec<AudioDevice>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(not(windows))]
pub fn set_default_device_native(_device_id: &str, _kind: AudioDeviceKind) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn devices() -> Vec<AudioDevice> {
        vec![
            AudioDevice::new("id::speakers", "Speakers", AudioDeviceKind::Output, true),
            AudioDevice::new("id::phones", "Headphones", AudioDeviceKind::Output, false),
            AudioDevice::new("id::mic", "Microphone", AudioDeviceKind::Input, true),
        ]
    }

    #[test]
    fn kind_flow_names_are_core_audio_order() {
        // eRender = 0, eCapture = 1 in mmdeviceapi.h.
        assert_eq!(AudioDeviceKind::Output.flow_name(), "eRender");
        assert_eq!(AudioDeviceKind::Input.flow_name(), "eCapture");
    }

    #[test]
    fn next_device_cycles_and_validates() {
        let devices = devices();
        let outputs: Vec<&AudioDevice> = devices
            .iter()
            .filter(|d| d.kind == AudioDeviceKind::Output)
            .collect();
        let flat: Vec<AudioDevice> = outputs.into_iter().cloned().collect();
        assert_eq!(
            next_device(&flat, "id::speakers").map(|d| d.id.as_str()),
            Some("id::phones")
        );
        // Wraps around the end.
        assert_eq!(
            next_device(&flat, "id::phones").map(|d| d.id.as_str()),
            Some("id::speakers")
        );
        assert_eq!(next_device(&flat, "id::unknown"), None);
        assert_eq!(next_device(&[], "id::speakers"), None);
    }

    #[test]
    fn validate_switch_checks_kind_and_existence() {
        let devices = devices();
        assert!(validate_switch(&devices, "id::phones", AudioDeviceKind::Output).is_ok());
        assert!(validate_switch(&devices, "id::mic", AudioDeviceKind::Input).is_ok());
        assert!(validate_switch(&devices, "id::mic", AudioDeviceKind::Output).is_err());
        assert!(validate_switch(&devices, "id::missing", AudioDeviceKind::Output).is_err());
        assert!(validate_switch(&devices, "", AudioDeviceKind::Output).is_err());
        assert!(validate_switch(&devices, "   ", AudioDeviceKind::Output).is_err());
    }

    #[test]
    fn id_tail_and_new_trim() {
        assert_eq!(id_tail("a.b.{guid}"), "{guid}");
        assert_eq!(id_tail("no-dot"), "no-dot");
        let device = AudioDevice::new("  id::x  ", "X", AudioDeviceKind::Output, false);
        assert_eq!(device.id, "id::x");
    }
}
