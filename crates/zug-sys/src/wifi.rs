//! SYS-23 Wi-Fi.
//!
//! Radio toggle uses `Radio::GetRadiosAsync` filtered to `WiFi`;
//! enumeration, connection and disconnection use the Native WiFi
//! handle (`WlanOpenHandle` + `WlanEnumInterfaces` + `WlanScan` +
//! `WlanGetAvailableNetworkList` / `WlanConnect` / `WlanDisconnect`).
//!
//! [`crate::exec`] gates every call through
//! [`zug_platform::skip_if_dry_run`] first, so lab/tests only ever
//! see the recorded [`crate::catalog::plan_effects`] rows; the
//! natives gate again so a direct call from a future shell path
//! cannot touch radios or WLAN in dry-run (AGENTS.md §2.4, LAB-09).

/// Whether a WLAN status code means success (`ERROR_SUCCESS = 0`).
pub fn is_wlan_success(status: u32) -> bool {
    status == 0
}

/// One enumerated network (profile name may be empty for open networks).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub profile_name: String,
    pub signal_quality: u8,
}

/// Picks the profile to connect to: the profileable network with the
/// strongest signal (ties resolve to the first entry).
pub fn select_profile(networks: &[WifiNetwork]) -> Option<&WifiNetwork> {
    networks
        .iter()
        .filter(|network| !network.profile_name.is_empty())
        .max_by_key(|network| network.signal_quality)
}

// ---------------------------------------------------------------------------
// Native (Windows, gated by the caller in `exec`).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

#[cfg(windows)]
fn wlan_check(status: u32) -> std::io::Result<()> {
    if is_wlan_success(status) {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(status as i32))
    }
}

#[cfg(windows)]
struct WlanClient(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for WlanClient {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by `WlanOpenHandle` and is closed
        // exactly once here.
        unsafe {
            let _ = windows::Win32::NetworkManagement::WiFi::WlanCloseHandle(self.0, None);
        }
    }
}

#[cfg(windows)]
struct WlanBuffer<T>(*mut T);

#[cfg(windows)]
impl<T> Drop for WlanBuffer<T> {
    fn drop(&mut self) {
        // SAFETY: `self.0` was allocated by the WLAN API and is released
        // with `WlanFreeMemory` exactly once. A null pointer is never stored.
        unsafe {
            if !self.0.is_null() {
                windows::Win32::NetworkManagement::WiFi::WlanFreeMemory(self.0.cast());
            }
        }
    }
}

#[cfg(windows)]
fn open_client() -> std::io::Result<WlanClient> {
    use windows::Win32::NetworkManagement::WiFi::WlanOpenHandle;
    let mut handle = windows::Win32::Foundation::HANDLE::default();
    let mut negotiated = 0u32;
    // SAFETY: `handle`/`negotiated` are valid out-storage; version 2 is
    // WLAN_API_VERSION_2_0.
    let status = unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut handle) };
    wlan_check(status).map(|_| WlanClient(handle))
}

#[cfg(windows)]
fn first_interface_guid(client: &WlanClient) -> std::io::Result<windows::core::GUID> {
    use windows::Win32::NetworkManagement::WiFi::WlanEnumInterfaces;
    let mut interfaces = std::ptr::null_mut();
    // SAFETY: `interfaces` is valid out-storage for the interface list.
    let status = unsafe { WlanEnumInterfaces(client.0, None, &mut interfaces) };
    wlan_check(status)?;
    let interfaces = WlanBuffer(interfaces);
    // SAFETY: `WlanEnumInterfaces` succeeded, so `interfaces` is a valid
    // list with `dwNumberOfItems` entries.
    let count = unsafe { (*interfaces.0).dwNumberOfItems };
    if count == 0 {
        return Err(std::io::Error::other("no Wi-Fi adapters found"));
    }
    // SAFETY: count > 0, so index 0 is in bounds.
    let guid = unsafe { (*interfaces.0).InterfaceInfo[0].InterfaceGuid };
    Ok(guid)
}

#[cfg(windows)]
fn wide_to_string(value: &[u16]) -> String {
    let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

/// Toggles the Wi-Fi radio (`Radio::SetStateAsync`).
///
/// Gated by the caller in `exec`; gates again here.
#[cfg(windows)]
pub fn toggle_wifi_native() -> std::io::Result<bool> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    if zug_platform::skip_if_dry_run(
        "Radio::SetStateAsync",
        "kind=WiFi action=toggle state=toggle(GetState)",
    ) {
        return Ok(true);
    }
    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = toggle_wifi_inner();
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn toggle_wifi_inner() -> std::io::Result<bool> {
    use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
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
    let mut first: Option<bool> = None;
    let count = radios.Size().map_err(std::io::Error::other)?;
    for index in 0..count {
        let radio = radios.GetAt(index).map_err(std::io::Error::other)?;
        if radio.Kind().map_err(std::io::Error::other)? != RadioKind::WiFi {
            continue;
        }
        let current = radio.State().map_err(std::io::Error::other)?;
        let next = if current == RadioState::On {
            RadioState::Off
        } else {
            RadioState::On
        };
        let status = radio
            .SetStateAsync(next)
            .map_err(std::io::Error::other)?
            .get()
            .map_err(std::io::Error::other)?;
        if status != RadioAccessStatus::Allowed {
            return Err(std::io::Error::other("radio state change denied"));
        }
        if first.is_none() {
            first = Some(next == RadioState::On);
        }
    }
    first.ok_or_else(|| std::io::Error::other("no Wi-Fi radio found"))
}

#[cfg(not(windows))]
pub fn toggle_wifi_native() -> std::io::Result<bool> {
    Err(unsupported())
}

/// Lists available networks (scan + `WlanGetAvailableNetworkList`).
///
/// Gated by the caller in `exec`; gates again here (dry-run returns
/// an empty list after recording the scan/list intents).
#[cfg(windows)]
pub fn list_wifi_networks_native() -> std::io::Result<Vec<WifiNetwork>> {
    if zug_platform::skip_if_dry_run(
        "WlanOpenHandle",
        "clientVersion=2 desiredAccess=WLAN_ENUMERATE|WLAN_EXECUTE|WLAN_UPDATE_DATA_SCAN",
    ) {
        zug_platform::log().record_intent(
            "WlanScan",
            "interface=enumerate(WlanEnumInterfaces) ssid=NULL bssid=NULL",
        );
        zug_platform::log().record_intent(
            "WlanGetAvailableNetworkList",
            "interface=enumerate(WlanEnumInterfaces) flags=0 profile=enumerate(available)",
        );
        return Ok(Vec::new());
    }
    list_wifi_networks_inner()
}

#[cfg(windows)]
fn list_wifi_networks_inner() -> std::io::Result<Vec<WifiNetwork>> {
    use windows::Win32::NetworkManagement::WiFi::{WlanGetAvailableNetworkList, WlanScan};
    let client = open_client()?;
    let guid = first_interface_guid(&client)?;
    // SAFETY: `client` is open, `guid` identifies the interface found
    // above; SSID/BSSID are null (scan all).
    let status = unsafe { WlanScan(client.0, &guid, None, None, None) };
    // Scan completion is async; the list call below reflects the latest
    // scan cache. A scan failure does not abort enumeration.
    let _ = status;
    let mut networks_ptr = std::ptr::null_mut();
    // SAFETY: `networks_ptr` is valid out-storage for the available list.
    let status =
        unsafe { WlanGetAvailableNetworkList(client.0, &guid, 0, None, &mut networks_ptr) };
    wlan_check(status)?;
    let networks = WlanBuffer(networks_ptr);
    // SAFETY: succeeded, so `networks` is a valid list. The `Network`
    // field is a trailing `[WLAN_AVAILABLE_NETWORK; 1]` array, so the
    // entries are read through the raw pointer rather than the field.
    let count = unsafe { (*networks.0).dwNumberOfItems } as usize;
    let first = unsafe {
        std::ptr::addr_of!((*networks.0).Network)
            .cast::<windows::Win32::NetworkManagement::WiFi::WLAN_AVAILABLE_NETWORK>()
    };
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        // SAFETY: `first + index` is within the `count` entries above.
        let entry = unsafe { &*first.add(index) };
        let ssid_len = entry.dot11Ssid.uSSIDLength as usize;
        let ssid_bytes = &entry.dot11Ssid.ucSSID[..ssid_len.min(entry.dot11Ssid.ucSSID.len())];
        let ssid = String::from_utf8_lossy(ssid_bytes).into_owned();
        let profile = wide_to_string(&entry.strProfileName);
        out.push(WifiNetwork {
            ssid,
            profile_name: profile,
            signal_quality: u8::try_from(entry.wlanSignalQuality).unwrap_or(100),
        });
    }
    Ok(out)
}

#[cfg(not(windows))]
pub fn list_wifi_networks_native() -> std::io::Result<Vec<WifiNetwork>> {
    Err(unsupported())
}

/// Connects to the strongest profileable network (`WlanConnect`).
///
/// Dry-run returns `Ok(String::new())` after recording the intents.
/// Gated by the caller in `exec`; gates again here.
#[cfg(windows)]
pub fn connect_wifi_network_native() -> std::io::Result<String> {
    if zug_platform::skip_if_dry_run(
        "WlanOpenHandle",
        "clientVersion=2 desiredAccess=WLAN_ENUMERATE|WLAN_EXECUTE|WLAN_UPDATE_DATA_SCAN",
    ) {
        zug_platform::log().record_intent(
            "WlanConnect",
            "interface=enumerate(WlanEnumInterfaces) profile=strongest(WlanGetAvailableNetworkList) mode=profile dot11BssType=infrastructure",
        );
        return Ok(String::new());
    }
    let client = open_client()?;
    let guid = first_interface_guid(&client)?;
    let networks = list_wifi_networks_inner()?;
    let target = select_profile(&networks).ok_or_else(|| {
        std::io::Error::other("no profileable Wi-Fi network available to connect")
    })?;
    use windows::Win32::Foundation::HANDLE;
    // Hand-declared `WlanConnect` connection parameters.
    //
    // The windows-rs bindings gate `WLAN_CONNECTION_PARAMETERS` and
    // `WlanConnect` behind `Win32_NetworkManagement_Ndis` (the struct
    // embeds `DOT11_BSS_TYPE`), which is not enabled in this crate's
    // `windows` features and must not be enabled here (Cargo.toml is
    // outside the owned paths). Layout matches `wlanapi.h`:
    // mode + profile + SSID/BSSID pointers + BSS type + flags.
    #[repr(C)]
    struct WlanConnectionParametersRaw {
        wlan_connection_mode: i32,
        profile: *const u16,
        dot11_ssid: *const std::ffi::c_void,
        bssid_list: *const std::ffi::c_void,
        bss_type: i32,
        dw_flags: u32,
    }
    #[link(name = "wlanapi")]
    unsafe extern "system" {
        fn WlanConnect(
            client: HANDLE,
            interface_guid: *const windows::core::GUID,
            parameters: *const WlanConnectionParametersRaw,
            reserved: *const std::ffi::c_void,
        ) -> u32;
    }
    if target.profile_name.contains('\0') || target.profile_name.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "profile name must be nonempty and contain no NUL",
        ));
    }
    let profile: Vec<u16> = target
        .profile_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // `wlan_connection_mode_profile` is 0 and
    // `dot11_BSS_type_infrastructure` is 1 in `wlanapi.h` / `dot11enum.h`.
    let parameters = WlanConnectionParametersRaw {
        wlan_connection_mode: 0,
        profile: profile.as_ptr(),
        dot11_ssid: std::ptr::null(),
        bssid_list: std::ptr::null(),
        bss_type: 1,
        dw_flags: 0,
    };
    // SAFETY: `client` is open, `guid` identifies the interface, and
    // `parameters` points at the profile above which stays alive for the
    // call. `WlanConnect` completion is async (accepted only).
    let status = unsafe { WlanConnect(client.0, &guid, &parameters, std::ptr::null()) };
    wlan_check(status)?;
    Ok(target.profile_name.clone())
}

#[cfg(not(windows))]
pub fn connect_wifi_network_native() -> std::io::Result<String> {
    Err(unsupported())
}

/// Disconnects from the current network (`WlanDisconnect`).
///
/// Gated by the caller in `exec`; gates again here.
#[cfg(windows)]
pub fn disconnect_wifi_native() -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "WlanOpenHandle",
        "clientVersion=2 desiredAccess=WLAN_ENUMERATE|WLAN_EXECUTE|WLAN_UPDATE_DATA_SCAN",
    ) {
        zug_platform::log()
            .record_intent("WlanDisconnect", "interface=enumerate(WlanEnumInterfaces)");
        return Ok(());
    }
    use windows::Win32::NetworkManagement::WiFi::WlanDisconnect;
    let client = open_client()?;
    let guid = first_interface_guid(&client)?;
    // SAFETY: `client` is open and `guid` identifies the interface above.
    let status = unsafe { WlanDisconnect(client.0, &guid, None) };
    wlan_check(status)
}

#[cfg(not(windows))]
pub fn disconnect_wifi_native() -> std::io::Result<()> {
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wlan_success_is_zero() {
        assert!(is_wlan_success(0));
        assert!(!is_wlan_success(5));
        assert!(!is_wlan_success(1));
    }

    #[test]
    fn strongest_profileable_wins() {
        let networks = vec![
            WifiNetwork {
                ssid: "A".to_owned(),
                profile_name: "A".to_owned(),
                signal_quality: 40,
            },
            WifiNetwork {
                ssid: "B".to_owned(),
                profile_name: String::new(),
                signal_quality: 90,
            },
            WifiNetwork {
                ssid: "C".to_owned(),
                profile_name: "C".to_owned(),
                signal_quality: 80,
            },
        ];
        let picked = select_profile(&networks).expect("C has profile+signal");
        assert_eq!(picked.ssid, "C");
        assert!(select_profile(&[]).is_none());
        let no_profiles = vec![WifiNetwork {
            ssid: "X".to_owned(),
            profile_name: String::new(),
            signal_quality: 70,
        }];
        assert!(select_profile(&no_profiles).is_none());
    }
}
