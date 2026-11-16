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
    let _com = crate::audio::ComGuard::init()?;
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

// --- IPolicyConfig (undocumented COM interface in policyconfigclient) ---
//
// `IPolicyConfig` lives in AudioSes.dll / policyconfigclient and is not in
// the Windows SDK. Standard COM vtable layout (zero-based indices):
// * 0..2: `IUnknown` (`QueryInterface`, `AddRef`, `Release`)
// * 3..12: `GetMixFormat`, `GetDeviceFormat`, `ResetDeviceFormat`,
//   `SetDeviceFormat`, `GetProcessingPeriod`, `SetProcessingPeriod`,
//   `GetShareMode`, `SetShareMode`, `GetPropertyValue`, `SetPropertyValue`
// * 13: `HRESULT SetDefaultEndpoint(LPCWSTR wszDeviceId, ERole role)`
//
// * `CLSID_PolicyConfigClient` `{870AF99C-171D-4F9E-AF0D-E63DF40C2BC9}`
// * `IID_IPolicyConfig`        `{F8679F50-850A-41CF-9C72-430F290290C8}`

#[cfg(windows)]
pub(crate) const POLICY_CONFIG_CLSID: windows::core::GUID = windows::core::GUID::from_values(
    0x870af99c,
    0x171d,
    0x4f9e,
    [0xaf, 0x0d, 0xe6, 0x3d, 0xf4, 0x0c, 0x2b, 0xc9],
);
#[cfg(windows)]
pub(crate) const POLICY_CONFIG_IID: windows::core::GUID = windows::core::GUID::from_values(
    0xf8679f50,
    0x850a,
    0x41cf,
    [0x9c, 0x72, 0x43, 0x0f, 0x29, 0x02, 0x90, 0xc8],
);

#[cfg(windows)]
#[repr(C)]
struct PolicyConfigVtbl {
    base: windows::core::IUnknown_Vtbl,
    // Slots 3..=12 (`GetMixFormat` .. `SetPropertyValue`) before slot 13.
    _prior_methods: [usize; 10],
    set_default_endpoint: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        windows::core::PCWSTR,
        i32,
    ) -> windows::core::HRESULT,
}

#[cfg(windows)]
const _: () = {
    assert!(
        std::mem::offset_of!(PolicyConfigVtbl, set_default_endpoint)
            == 13 * std::mem::size_of::<usize>()
    );
};

/// Switches the default device via `IPolicyConfig::SetDefaultEndpoint`.
#[cfg(windows)]
pub fn set_default_device_native(device_id: &str, kind: AudioDeviceKind) -> std::io::Result<()> {
    if device_id.is_empty() || device_id.contains(0 as char) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "audio device id is empty or contains NUL",
        ));
    }
    let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
    let _com = crate::audio::ComGuard::init()?;
    set_default_device_inner(windows::core::PCWSTR(wide.as_ptr()), kind)
}

#[cfg(windows)]
fn set_default_device_inner(
    id: windows::core::PCWSTR,
    _kind: AudioDeviceKind,
) -> std::io::Result<()> {
    use windows::core::{IUnknown, Interface};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

    // SAFETY: CLSCTX_INPROC_SERVER matches policyconfigclient's in-proc
    // registration; `unknown` owns the returned reference.
    let unknown: IUnknown = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IUnknown>(
            &POLICY_CONFIG_CLSID,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(std::io::Error::other)?;

    let mut raw_iface: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `unknown` is live and `raw_iface` receives the AddRef'd
    // `IPolicyConfig` interface pointer via `QueryInterface`.
    let qi_hr = unsafe { unknown.query(&POLICY_CONFIG_IID, &mut raw_iface) };
    if qi_hr.is_err() || raw_iface.is_null() {
        return Err(std::io::Error::other(format!(
            "QueryInterface(IPolicyConfig) failed: {qi_hr:?}"
        )));
    }
    // SAFETY: `qi_hr.is_ok()` and `raw_iface` is non-null; `from_raw` takes
    // ownership of the AddRef from `query` and calls `Release` on drop.
    let policy = unsafe { IUnknown::from_raw(raw_iface) };
    let ptr = policy.as_raw();
    // SAFETY: `ptr` points at the queried `IPolicyConfig` vtable whose
    // slot 13 is `SetDefaultEndpoint(PCWSTR, ERole)`. `id` is NUL-terminated
    // and outlives all three calls.
    let vtbl = unsafe { *(ptr as *const *const PolicyConfigVtbl) };
    let call = unsafe { (*vtbl).set_default_endpoint };
    // Switch all three documented ERole values: eConsole (0),
    // eMultimedia (1), eCommunications (2).
    for role in [0i32, 1i32, 2i32] {
        // SAFETY: `policy` stays alive across the call; `ptr` is valid.
        let status = unsafe { call(ptr, id, role) };
        if status.is_err() {
            return Err(std::io::Error::other(format!(
                "IPolicyConfig::SetDefaultEndpoint(role={role}) failed: {status:?}"
            )));
        }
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
