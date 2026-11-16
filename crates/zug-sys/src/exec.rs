//! Win32/WinRT execution behind the dry-run gate.
//!
//! [`execute`] is the single entry point the shell calls on `Enter`. It
//! consults [`ConfirmationState`] first (SYS-04 arms, everything else runs
//! immediately), then gates the [`plan_effects`] plan through
//! [`zug_platform::skip_if_dry_run`]: in lab (`ZUG_LAB` / `ZUG_DRY_RUN=1`)
//! the plan is recorded to the dry-run log and the OS is never touched —
//! no lock, sleep, hibernate, shutdown, monitor-off, screensaver, registry
//! write or media-key injection. Outside dry-run the native calls run for
//! real and are mirrored to [`zug_platform::applied`] for `zugctl log`
//! evidence.
//!
//! Every `unsafe` block carries an explicit `// SAFETY:` invariant.
//!
//! SYS-04 note: the spec lists `InitiateShutdownW` / `ExitWindowsEx` with
//! `SE_SHUTDOWN_NAME`. This crate enables `SE_SHUTDOWN_NAME` via
//! `OpenProcessToken` + `LookupPrivilegeValueW` +
//! `AdjustTokenPrivileges` and dispatches with `ExitWindowsEx`
//! (`EWX_REBOOT` / `EWX_SHUTDOWN` / `EWX_LOGOFF`). `InitiateShutdownW`
//! (grace-period dialog) was considered and rejected: Zug needs a
//! single-step power action after Enter-to-confirm, not a second dialog.
//!
//! SYS-08 note: SMTC targeting (`RequestAsync` → `GetCurrentSession` →
//! `TryPlayAsync`/`TryPauseAsync`/`TrySkipNextAsync`/`TrySkipPreviousAsync`/
//! `TryChangePlaybackPositionAsync`) is tried first; when there is no
//! current session or the call fails, transport falls back to `SendInput`
//! media keys (`VK_MEDIA_*`) via [`zug_platform::inject_key`]. Seek has no
//! `SendInput` fallback (no seek virtual keys exist) and surfaces the SMTC
//! error instead of silently succeeding.

use crate::catalog::{plan_effects, SystemCommand};
use crate::confirm::{ConfirmationState, EnterDecision};
use zug_platform::{applied, skip_if_dry_run, SideEffect};

/// Result of one [`execute`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The command the shell asked to run.
    pub command: SystemCommand,
    /// `true` when the command dispatched (armed outcomes never dispatch).
    pub executed: bool,
    /// `true` when this Enter only armed the guard (toast shown).
    pub armed: bool,
    /// `true` when the dispatch was recorded by the dry-run log instead of
    /// applied to the OS.
    pub dry_run: bool,
    /// The exact plan that was recorded or applied (empty while armed).
    pub effects: Vec<SideEffect>,
    /// Footer toast for the armed state, `None` otherwise.
    pub toast: Option<String>,
    /// Native error, when the real run failed (`None` in dry-run).
    pub error: Option<String>,
}

impl Outcome {
    fn armed(command: SystemCommand, toast: Option<String>) -> Self {
        Self {
            command,
            executed: false,
            armed: true,
            dry_run: false,
            effects: Vec::new(),
            toast,
            error: None,
        }
    }

    fn executed(
        command: SystemCommand,
        dry_run: bool,
        effects: Vec<SideEffect>,
        error: Option<String>,
    ) -> Self {
        Self {
            command,
            executed: true,
            armed: false,
            dry_run,
            effects,
            toast: None,
            error,
        }
    }
}

/// Runs `command` honouring the Enter-to-confirm guard.
///
/// First `Enter` on Restart / Shut Down / Log Out only arms
/// (`executed = false`, toast set, no Win32 touched); the second `Enter`
/// on the same command dispatches. `Esc` (`state.on_escape`) is the
/// shell's cancel path and is not needed here.
pub fn execute(command: SystemCommand, state: &mut ConfirmationState) -> Outcome {
    match state.on_enter(command) {
        EnterDecision::Arm(armed) => Outcome::armed(armed, state.toast_message()),
        EnterDecision::Execute(to_run) => run(to_run),
    }
}

/// Runs `command` immediately, ignoring the guard (convenience for
/// non-destructive call sites that already passed the guard).
pub fn run_immediate(command: SystemCommand) -> Outcome {
    run(command)
}

fn run(command: SystemCommand) -> Outcome {
    let effects = plan_effects(command);
    if effects.is_empty() {
        return Outcome::executed(command, false, effects, None);
    }
    let first = effects[0].clone();
    if skip_if_dry_run(first.api.clone(), first.detail.clone()) {
        // `skip_if_dry_run` recorded the first intent; record the rest so
        // lab asserts and `zugctl log` see the whole plan.
        for effect in effects.iter().skip(1) {
            zug_platform::log().record_intent(effect.api.clone(), effect.detail.clone());
        }
        return Outcome::executed(command, true, effects, None);
    }
    // Real run: perform the native calls, then mirror to `applied`.
    let error = perform_native(command).err().map(|err| err.to_string());
    for effect in &effects {
        applied().record(effect.api.clone(), effect.detail.clone());
    }
    Outcome::executed(command, false, effects, error)
}

// ---------------------------------------------------------------------------
// Per-SYS wrappers (typed shell entry points; all dry-run gated by `run`).
// ---------------------------------------------------------------------------

/// SYS-01: lock the workstation (`LockWorkStation`).
pub fn lock_screen() -> Outcome {
    run_immediate(SystemCommand::LockScreen)
}

/// SYS-02: suspend to sleep (`SetSuspendState(false, false, false)`).
pub fn sleep() -> Outcome {
    run_immediate(SystemCommand::Sleep)
}

/// SYS-03: hibernate (`SetSuspendState(true, false, false)`).
pub fn hibernate() -> Outcome {
    run_immediate(SystemCommand::Hibernate)
}

/// SYS-04: restart (armed: two Enters via `state`).
pub fn restart(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::Restart, state)
}

/// SYS-04: shut down (armed: two Enters via `state`).
pub fn shut_down(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::ShutDown, state)
}

/// SYS-04: log out (armed: two Enters via `state`).
pub fn log_out(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::LogOut, state)
}

/// SYS-05: sleep displays (`SC_MONITORPOWER = 2` broadcast).
pub fn sleep_displays() -> Outcome {
    run_immediate(SystemCommand::SleepDisplays)
}

/// SYS-06: show the screen saver (`SC_SCREENSAVE` on the desktop window).
pub fn show_screen_saver() -> Outcome {
    run_immediate(SystemCommand::ShowScreenSaver)
}

/// SYS-07: toggle Energy Saver (registry value + toggle).
pub fn toggle_energy_saver() -> Outcome {
    run_immediate(SystemCommand::ToggleEnergySaver)
}

/// SYS-08: play or pause the current media session.
pub fn play_or_pause_media() -> Outcome {
    run_immediate(SystemCommand::PlayOrPauseMedia)
}

/// SYS-08: next track.
pub fn next_track() -> Outcome {
    run_immediate(SystemCommand::NextTrack)
}

/// SYS-08: previous track.
pub fn previous_track() -> Outcome {
    run_immediate(SystemCommand::PreviousTrack)
}

/// SYS-08: seek forward 10 seconds.
pub fn seek_forward() -> Outcome {
    run_immediate(SystemCommand::SeekForward)
}

/// SYS-08: seek backward 10 seconds.
pub fn seek_backward() -> Outcome {
    run_immediate(SystemCommand::SeekBackward)
}

/// SYS-09: raise master volume by 10 %.
pub fn volume_up() -> Outcome {
    run_immediate(SystemCommand::VolumeUp)
}

/// SYS-09: lower master volume by 10 %.
pub fn volume_down() -> Outcome {
    run_immediate(SystemCommand::VolumeDown)
}

/// SYS-09: set master volume to a preset (`0/25/50/75/100`).
pub fn set_volume(percent: u8) -> Outcome {
    use crate::audio::is_volume_preset;
    match SystemCommand::set_volume_for(percent) {
        Some(command) if is_volume_preset(percent) => run_immediate(command),
        _ => Outcome {
            command: SystemCommand::VolumeUp,
            executed: false,
            armed: false,
            dry_run: false,
            effects: Vec::new(),
            toast: None,
            error: Some(format!(
                "volume preset must be 0/25/50/75/100, got {percent}"
            )),
        },
    }
}

/// SYS-09: mute the render endpoint.
pub fn mute_volume() -> Outcome {
    run_immediate(SystemCommand::MuteVolume)
}

/// SYS-09: unmute the render endpoint.
pub fn unmute_volume() -> Outcome {
    run_immediate(SystemCommand::UnmuteVolume)
}

/// SYS-10: open the Volume Mixer UI (`sndvol.exe`).
pub fn open_volume_mixer() -> Outcome {
    run_immediate(SystemCommand::OpenVolumeMixer)
}

/// SYS-11: switch the default render output to `device_id`.
pub fn switch_audio_output(device_id: &str) -> std::io::Result<()> {
    switch_audio_device(device_id, crate::devices::AudioDeviceKind::Output)
}

/// SYS-11: switch the default capture input to `device_id`.
pub fn switch_audio_input(device_id: &str) -> std::io::Result<()> {
    switch_audio_device(device_id, crate::devices::AudioDeviceKind::Input)
}

fn switch_audio_device(
    device_id: &str,
    kind: crate::devices::AudioDeviceKind,
) -> std::io::Result<()> {
    if skip_if_dry_run(
        "IPolicyConfig::SetDefaultEndpoint",
        format!(
            "flow={} role=eConsole device_id={device_id:?}",
            kind.flow_name()
        ),
    ) {
        return Ok(());
    }
    match crate::devices::set_default_device_native(device_id, kind) {
        Ok(()) => {
            applied().record(
                "IPolicyConfig::SetDefaultEndpoint",
                format!(
                    "flow={} role=eConsole device_id={device_id:?}",
                    kind.flow_name()
                ),
            );
            Ok(())
        }
        Err(err) => Err(err),
    }
}

/// SYS-11: enumerate live render/capture devices.
///
/// Dry-run returns `Ok(vec![])` after recording the enumeration intent.
pub fn enumerate_audio_devices(
    kind: crate::devices::AudioDeviceKind,
) -> std::io::Result<Vec<crate::devices::AudioDevice>> {
    if skip_if_dry_run(
        "IMMDeviceEnumerator::EnumAudioEndpoints",
        format!("flow={} state=eActive", kind.flow_name()),
    ) {
        return Ok(Vec::new());
    }
    crate::devices::enumerate_devices_native(kind)
}

/// SYS-10: set one process's mixer volume.
///
/// Dry-run records the `ISimpleAudioVolume::SetMasterVolume` intent.
pub fn set_app_volume(process: &str, percent: u8) -> std::io::Result<()> {
    let clamped = crate::audio::clamp_percent(i32::from(percent));
    if skip_if_dry_run(
        "ISimpleAudioVolume::SetMasterVolume",
        format!("process={process:?} level_percent={clamped}"),
    ) {
        return Ok(());
    }
    let live = crate::mixer::enumerate_sessions_native()?;
    let mut mixer = crate::mixer::VolumeMixer::new(live);
    mixer.set_volume(process, clamped)?;
    let target = mixer
        .sessions()
        .iter()
        .find(|s| s.process_name == process)
        .cloned()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("no mixer session for {process:?}"),
            )
        })?;
    crate::mixer::apply_session_native(&target)?;
    applied().record(
        "ISimpleAudioVolume::SetMasterVolume",
        format!("process={process:?} level_percent={clamped}"),
    );
    Ok(())
}

/// SYS-10: mute/unmute one process's mixer session.
///
/// Dry-run records the `ISimpleAudioVolume::SetMute` intent.
pub fn set_app_muted(process: &str, muted: bool) -> std::io::Result<()> {
    if skip_if_dry_run(
        "ISimpleAudioVolume::SetMute",
        format!("process={process:?} muted={muted}"),
    ) {
        return Ok(());
    }
    let live = crate::mixer::enumerate_sessions_native()?;
    let mut mixer = crate::mixer::VolumeMixer::new(live);
    mixer.set_muted(process, muted)?;
    let target = mixer
        .sessions()
        .iter()
        .find(|s| crate::mixer::process_matches(&s.process_name, process))
        .cloned()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("no mixer session for {process:?}"),
            )
        })?;
    crate::mixer::apply_session_native(&target)?;
    applied().record(
        "ISimpleAudioVolume::SetMute",
        format!("process={process:?} muted={muted}"),
    );
    Ok(())
}

/// SYS-12: toggle microphone mute on the capture endpoint.
pub fn toggle_microphone_mute() -> Outcome {
    run_immediate(SystemCommand::ToggleMicrophoneMute)
}

/// SYS-13: toggle camera mute (HKCU consent store).
pub fn toggle_camera_mute() -> Outcome {
    run_immediate(SystemCommand::ToggleCameraMute)
}

/// SYS-14: show desktop (`IShellDispatch4::ToggleDesktop`).
pub fn show_desktop() -> Outcome {
    run_immediate(SystemCommand::ShowDesktop)
}

/// SYS-15: flip dark/light (apps + system).
pub fn toggle_system_appearance() -> Outcome {
    run_immediate(SystemCommand::ToggleSystemAppearance)
}

/// SYS-15: force dark.
pub fn set_dark_mode() -> Outcome {
    run_immediate(SystemCommand::SetDarkMode)
}

/// SYS-15: force light.
pub fn set_light_mode() -> Outcome {
    run_immediate(SystemCommand::SetLightMode)
}

/// SYS-15: apply dark when the local solar clock says night.
pub fn enable_auto_dark_mode() -> Outcome {
    run_immediate(SystemCommand::EnableAutoDarkMode)
}

/// SYS-16: toggle HDR (advanced color per display target).
pub fn toggle_hdr() -> Outcome {
    run_immediate(SystemCommand::ToggleHdr)
}

/// SYS-16: toggle Auto HDR for games (24H2 `SET_HDR_STATE` packet).
pub fn toggle_auto_hdr() -> Outcome {
    run_immediate(SystemCommand::ToggleAutoHdr)
}

/// SYS-17: toggle Night Light (CloudStore state blob).
pub fn toggle_night_light() -> Outcome {
    run_immediate(SystemCommand::ToggleNightLight)
}

/// SYS-18: raise brightness by 10 %.
pub fn brightness_up() -> Outcome {
    run_immediate(SystemCommand::BrightnessUp)
}

/// SYS-18: lower brightness by 10 %.
pub fn brightness_down() -> Outcome {
    run_immediate(SystemCommand::BrightnessDown)
}

/// SYS-18: set brightness to a preset (`0/25/50/75/100`).
pub fn set_brightness(percent: u8) -> Outcome {
    use crate::brightness::is_brightness_preset;
    match SystemCommand::set_brightness_for(percent) {
        Some(command) if is_brightness_preset(percent) => run_immediate(command),
        _ => Outcome {
            command: SystemCommand::BrightnessUp,
            executed: false,
            armed: false,
            dry_run: false,
            effects: Vec::new(),
            toast: None,
            error: Some(format!(
                "brightness preset must be 0/25/50/75/100, got {percent}"
            )),
        },
    }
}

/// SYS-19: open the Recycle Bin folder.
pub fn open_recycle_bin() -> Outcome {
    run_immediate(SystemCommand::OpenRecycleBin)
}

/// SYS-19: empty the Recycle Bin (armed: two Enters via `state`).
pub fn empty_recycle_bin(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::EmptyRecycleBin, state)
}

/// SYS-20: eject all removable disks.
pub fn eject_all_disks() -> Outcome {
    run_immediate(SystemCommand::EjectAllDisks)
}

/// SYS-21: toggle hidden-file visibility.
pub fn toggle_hidden_files() -> Outcome {
    run_immediate(SystemCommand::ToggleHiddenFiles)
}

/// SYS-21: toggle file-extension visibility.
pub fn toggle_file_extensions() -> Outcome {
    run_immediate(SystemCommand::ToggleFileExtensions)
}

/// SYS-22: hide all apps except the frontmost (minimize).
pub fn hide_all_apps() -> Outcome {
    run_immediate(SystemCommand::HideAllApps)
}

/// SYS-22: quit all apps except the frontmost (armed).
pub fn quit_all_apps(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::QuitAllApps, state)
}

/// SYS-23: toggle the Wi-Fi radio.
pub fn toggle_wifi() -> Outcome {
    run_immediate(SystemCommand::ToggleWifi)
}

/// SYS-23: list available Wi-Fi networks.
pub fn list_wifi_networks() -> Outcome {
    run_immediate(SystemCommand::ListWifiNetworks)
}

/// SYS-23: connect to the strongest profileable Wi-Fi network.
pub fn connect_wifi_network() -> Outcome {
    run_immediate(SystemCommand::ConnectWifiNetwork)
}

/// SYS-23: disconnect from the current Wi-Fi network.
pub fn disconnect_wifi() -> Outcome {
    run_immediate(SystemCommand::DisconnectWifi)
}

/// SYS-24: toggle the Bluetooth radio.
pub fn toggle_bluetooth() -> Outcome {
    run_immediate(SystemCommand::ToggleBluetooth)
}

/// SYS-24: connect a paired Bluetooth device (opens Bluetooth settings).
pub fn connect_bluetooth_device() -> Outcome {
    run_immediate(SystemCommand::ConnectBluetoothDevice)
}

/// SYS-24: pair a new Bluetooth device (opens Bluetooth settings).
pub fn pair_bluetooth_device() -> Outcome {
    run_immediate(SystemCommand::PairBluetoothDevice)
}

/// SYS-25: toggle airplane mode (all radios off/on).
pub fn toggle_airplane_mode() -> Outcome {
    run_immediate(SystemCommand::ToggleAirplaneMode)
}

/// SYS-26: dismiss notifications (opens the notifications surface).
pub fn dismiss_notifications() -> Outcome {
    run_immediate(SystemCommand::DismissNotifications)
}

/// SYS-26: toggle Do Not Disturb (opens the notifications surface).
pub fn toggle_do_not_disturb() -> Outcome {
    run_immediate(SystemCommand::ToggleDoNotDisturb)
}

/// SYS-27: empty the clipboard (armed: two Enters via `state`).
pub fn empty_clipboard(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::EmptyClipboard, state)
}

/// SYS-27: clear `%TEMP%` entries (armed: two Enters via `state`).
pub fn clear_temp_files(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::ClearTempFiles, state)
}

/// SYS-28: open Task Manager.
pub fn open_task_manager() -> Outcome {
    run_immediate(SystemCommand::OpenTaskManager)
}

/// SYS-28: restart the Explorer shell (armed: two Enters via `state`).
pub fn restart_explorer(state: &mut ConfirmationState) -> Outcome {
    execute(SystemCommand::RestartExplorer, state)
}

/// SYS-15 low-level: apply `dark` per the solar clock at (`lat`, `lon`).
///
/// `utc_offset_minutes` is the local offset east of UTC. Returns the
/// applied `dark` flag. Dry-run records the intents, never writes.
///
/// The native clock is read only after the dry-run check: in dry-run
/// the decision uses a fixed midday date so `GetLocalTime` (a native
/// read) never runs when the guard would have recorded-and-returned.
pub fn apply_auto_dark_mode(lat: f64, lon: f64, utc_offset_minutes: i32) -> std::io::Result<bool> {
    let (year, month, day, local_minute) = if zug_platform::dry_run_enabled() {
        (2024, 3, 20, 720.0)
    } else {
        local_date_and_minute()
    };
    let dark = crate::sun::desired_dark_at_local(
        year,
        month,
        day,
        lat,
        lon,
        local_minute,
        utc_offset_minutes,
    );
    if skip_if_dry_run(
        "SunCalendar::desired_dark",
        format!("source=NOAA solar lat={lat:.4} lon={lon:.4} utc_offset_minutes={utc_offset_minutes} dark={dark} date={year:04}-{month:02}-{day:02} local_minute={local_minute:.0}"),
    ) {
        for value in ["AppsUseLightTheme", "SystemUsesLightTheme"] {
            zug_platform::log().record_intent(
                "RegSetValueExW",
                format!(
                    "hKey=HKEY_CURRENT_USER subKey=Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize valueName={value} type=REG_DWORD data={}",
                    if dark { 0 } else { 1 }
                ),
            );
        }
        zug_platform::log().record_intent(
            "SendMessageTimeoutW",
            "hwnd=HWND_BROADCAST msg=WM_SETTINGCHANGE wparam=0 lparam=\"ImmersiveColorSet\" flags=SMTO_ABORTIFHUNG",
        );
        return Ok(dark);
    }
    set_appearance(dark)?;
    Ok(dark)
}

/// Hand-declared SYSTEMTIME + GetLocalTime/GetSystemTime (kernel32).
///
/// The `Win32_System_SystemInformation` feature is not enabled in this
/// crate's windows features (same reason appearance.rs hand-declares
/// SystemParametersInfoW): `GetLocalTime` is in
/// `windows::Win32::System::SystemInformation`, which we cannot enable
/// without editing Cargo.toml. Layout is the documented SYSTEMTIME
/// (8×WORD) shape; flat 8-u16 copy matches the OS struct exactly.
#[cfg(windows)]
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SystemTimeRaw {
    w_year: u16,
    w_month: u16,
    w_day_of_week: u16,
    w_day: u16,
    w_hour: u16,
    w_minute: u16,
    w_second: u16,
    w_milliseconds: u16,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(st: *mut SystemTimeRaw);
    fn GetSystemTime(st: *mut SystemTimeRaw);
}

#[cfg(windows)]
fn local_date_and_minute() -> (u32, u32, u32, f64) {
    let mut local = SystemTimeRaw::default();
    // SAFETY: `local` is valid out-storage for one documented SYSTEMTIME
    // (8×WORD, 16 bytes) and outlives the call.
    unsafe {
        GetLocalTime(&mut local);
    }
    let minute = f64::from(local.w_hour) * 60.0 + f64::from(local.w_minute);
    (
        u32::from(local.w_year),
        u32::from(local.w_month),
        u32::from(local.w_day),
        minute,
    )
}

#[cfg(not(windows))]
fn local_date_and_minute() -> (u32, u32, u32, f64) {
    (2024, 3, 20, 720.0)
}

#[cfg(windows)]
fn local_utc_offset_minutes() -> i32 {
    let mut local = SystemTimeRaw::default();
    let mut utc = SystemTimeRaw::default();
    // SAFETY: both are valid out-storage for one documented SYSTEMTIME
    // each and outlive their calls.
    unsafe {
        GetLocalTime(&mut local);
        GetSystemTime(&mut utc);
    }
    let local_minutes = (f64::from(local.w_month) * 31.0 + f64::from(local.w_day)) * 1440.0
        + f64::from(local.w_hour) * 60.0
        + f64::from(local.w_minute);
    let utc_minutes = (f64::from(utc.w_month) * 31.0 + f64::from(utc.w_day)) * 1440.0
        + f64::from(utc.w_hour) * 60.0
        + f64::from(utc.w_minute);
    let mut delta = (local_minutes - utc_minutes).round() as i32;
    delta = delta.rem_euclid(1440);
    if delta > 720 {
        delta -= 1440;
    }
    delta
}

#[cfg(not(windows))]
fn local_utc_offset_minutes() -> i32 {
    0
}

/// Location for the catalog `EnableAutoDarkMode` command: explicit
/// `ZUG_LAT`/`ZUG_LON` env, else Seattle (documented default).
fn auto_dark_location() -> (f64, f64) {
    let parse = |name: &str, default: f64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .unwrap_or(default)
    };
    (parse("ZUG_LAT", 47.6062), parse("ZUG_LON", -122.3321))
}

/// Native SYS-15 write (shared by toggle/set/auto). Caller gates dry-run.
#[cfg(windows)]
fn set_appearance(dark: bool) -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_DWORD,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };
    const SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let data = if dark { 0u32 } else { 1u32 };
    let subkey: Vec<u16> = SUBKEY.encode_utf16().chain(std::iter::once(0)).collect();
    let mut key = HKEY::default();
    // SAFETY: `subkey` is a NUL-terminated string that stays alive for the
    // call; `key` is valid out-storage for the opened key.
    unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), &mut key) }
        .ok()
        .map_err(std::io::Error::other)?;
    for name in ["AppsUseLightTheme", "SystemUsesLightTheme"] {
        let name_wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = data.to_le_bytes();
        // SAFETY: `key` is open, `name_wide` is NUL-terminated and alive
        // for the call, and `bytes` is exactly 4 bytes for REG_DWORD.
        let result = unsafe {
            RegSetValueExW(
                key,
                PCWSTR(name_wide.as_ptr()),
                None,
                REG_DWORD,
                Some(&bytes),
            )
        };
        if result.is_err() {
            // SAFETY: `key` was returned by RegCreateKeyW and is closed
            // exactly once here (even when a set failed).
            unsafe {
                let _ = RegCloseKey(key);
            }
            return Err(std::io::Error::other("RegSetValueExW failed"));
        }
    }
    // SAFETY: `key` was returned by RegCreateKeyW and is closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    let setting: Vec<u16> = "ImmersiveColorSet"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: HWND_BROADCAST is the documented broadcast handle,
    // WM_SETTINGCHANGE is well-formed, and the setting string is
    // NUL-terminated and alive for the call. SMTO_ABORTIFHUNG bounds the
    // wait. WPARAM/LPARAM carry the broadcast payload: wParam=0 and the
    // setting-name pointer (documented WM_SETTINGCHANGE lParam shape).
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        // SAFETY: same invariants as above.
        unsafe {
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(PCWSTR(setting.as_ptr()).0 as isize),
                SMTO_ABORTIFHUNG,
                5000,
                None,
            );
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn set_appearance(_dark: bool) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

// ---------------------------------------------------------------------------
// Native dispatch (dry-run already handled by `run`).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
fn perform_native(_command: SystemCommand) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(windows)]
fn perform_native(command: SystemCommand) -> std::io::Result<()> {
    match command {
        SystemCommand::LockScreen => lock_workstation_native(),
        SystemCommand::Sleep => suspend_native(false),
        SystemCommand::Hibernate => suspend_native(true),
        SystemCommand::Restart => {
            enable_shutdown_privilege()?;
            exit_windows_native(EXIT_REBOOT)
        }
        SystemCommand::ShutDown => {
            enable_shutdown_privilege()?;
            exit_windows_native(EXIT_SHUTDOWN)
        }
        SystemCommand::LogOut => {
            enable_shutdown_privilege()?;
            exit_windows_native(EXIT_LOGOFF)
        }
        SystemCommand::SleepDisplays => sleep_displays_native(),
        SystemCommand::ShowScreenSaver => show_screen_saver_native(),
        SystemCommand::ToggleEnergySaver => toggle_energy_saver_native(),
        SystemCommand::PlayOrPauseMedia => smtc_transport_native(SmtcAction::TogglePlayPause),
        SystemCommand::NextTrack => smtc_transport_native(SmtcAction::SkipNext),
        SystemCommand::PreviousTrack => smtc_transport_native(SmtcAction::SkipPrevious),
        SystemCommand::SeekForward => smtc_transport_native(SmtcAction::Seek(10000)),
        SystemCommand::SeekBackward => smtc_transport_native(SmtcAction::Seek(-10000)),
        SystemCommand::VolumeUp => {
            crate::audio::adjust_render_volume(crate::audio::VOLUME_STEP_PERCENT)
        }
        SystemCommand::VolumeDown => {
            crate::audio::adjust_render_volume(-crate::audio::VOLUME_STEP_PERCENT)
        }
        SystemCommand::SetVolume0
        | SystemCommand::SetVolume25
        | SystemCommand::SetVolume50
        | SystemCommand::SetVolume75
        | SystemCommand::SetVolume100 => {
            let percent = command.volume_percent().expect("preset arm");
            crate::audio::set_render_volume_percent(percent)
        }
        SystemCommand::MuteVolume => crate::audio::set_render_muted(true),
        SystemCommand::UnmuteVolume => crate::audio::set_render_muted(false),
        SystemCommand::OpenVolumeMixer => mixer_ui_native(),
        SystemCommand::SwitchAudioOutput | SystemCommand::SwitchAudioInput => {
            switch_device_native(command)
        }
        SystemCommand::ToggleMicrophoneMute => crate::audio::toggle_capture_muted().map(|_| ()),
        SystemCommand::ToggleCameraMute => toggle_camera_mute_native(),
        SystemCommand::ShowDesktop => show_desktop_native(),
        SystemCommand::ToggleSystemAppearance => toggle_appearance_native(),
        SystemCommand::SetDarkMode => set_appearance(true),
        SystemCommand::SetLightMode => set_appearance(false),
        SystemCommand::EnableAutoDarkMode => {
            let (lat, lon) = auto_dark_location();
            let dark = crate::sun::desired_dark_at_local(
                local_date_and_minute().0,
                local_date_and_minute().1,
                local_date_and_minute().2,
                lat,
                lon,
                local_date_and_minute().3,
                local_utc_offset_minutes(),
            );
            set_appearance(dark)
        }
        SystemCommand::ToggleHdr => crate::display::toggle_hdr_native().map(|_| ()),
        SystemCommand::ToggleAutoHdr => crate::display::toggle_auto_hdr_native().map(|_| ()),
        SystemCommand::ToggleNightLight => {
            crate::nightlight::toggle_night_light_native().map(|_| ())
        }
        SystemCommand::BrightnessUp => {
            crate::brightness::adjust_brightness_native(crate::brightness::BRIGHTNESS_STEP_PERCENT)
        }
        SystemCommand::BrightnessDown => {
            crate::brightness::adjust_brightness_native(-crate::brightness::BRIGHTNESS_STEP_PERCENT)
        }
        SystemCommand::SetBrightness0
        | SystemCommand::SetBrightness25
        | SystemCommand::SetBrightness50
        | SystemCommand::SetBrightness75
        | SystemCommand::SetBrightness100 => {
            let percent = command.brightness_percent().expect("preset arm");
            crate::brightness::set_brightness_native(percent)
        }
        SystemCommand::OpenRecycleBin => crate::storage::open_recycle_bin_native(),
        SystemCommand::EmptyRecycleBin => crate::storage::empty_recycle_bin_native(),
        SystemCommand::EjectAllDisks => crate::storage::eject_all_disks_native().map(|_| ()),
        SystemCommand::ToggleHiddenFiles => {
            crate::explorer::toggle_hidden_files_native().map(|_| ())
        }
        SystemCommand::ToggleFileExtensions => {
            crate::explorer::toggle_file_extensions_native().map(|_| ())
        }
        SystemCommand::HideAllApps => crate::windowmgmt::hide_all_apps_native().map(|_| ()),
        SystemCommand::QuitAllApps => crate::windowmgmt::quit_all_apps_native().map(|_| ()),
        SystemCommand::ToggleWifi => crate::wifi::toggle_wifi_native().map(|_| ()),
        SystemCommand::ListWifiNetworks => crate::wifi::list_wifi_networks_native().map(|_| ()),
        SystemCommand::ConnectWifiNetwork => crate::wifi::connect_wifi_network_native().map(|_| ()),
        SystemCommand::DisconnectWifi => crate::wifi::disconnect_wifi_native(),
        SystemCommand::ToggleBluetooth => crate::bluetooth::toggle_bluetooth_native().map(|_| ()),
        SystemCommand::ConnectBluetoothDevice => {
            crate::bluetooth::connect_bluetooth_device_native()
        }
        SystemCommand::PairBluetoothDevice => crate::bluetooth::pair_bluetooth_device_native(),
        SystemCommand::ToggleAirplaneMode => {
            crate::airplane::toggle_airplane_mode_native().map(|_| ())
        }
        SystemCommand::DismissNotifications => crate::notifications::dismiss_notifications_native(),
        SystemCommand::ToggleDoNotDisturb => crate::notifications::toggle_do_not_disturb_native(),
        SystemCommand::EmptyClipboard => crate::maintenance::empty_clipboard_native(),
        SystemCommand::ClearTempFiles => crate::maintenance::clear_temp_files_native().map(|_| ()),
        SystemCommand::OpenTaskManager => crate::sysmgr::open_task_manager_native(),
        SystemCommand::RestartExplorer => crate::sysmgr::restart_explorer_native().map(|_| ()),
    }
}

#[cfg(windows)]
const EXIT_REBOOT: u32 = 0;
#[cfg(windows)]
const EXIT_SHUTDOWN: u32 = 1;
#[cfg(windows)]
const EXIT_LOGOFF: u32 = 2;

/// Exit flags mirrored here so the plan/native pair stays in sync without
/// naming the `EXIT_WINDOWS_FLAGS` constants at the call site.
#[cfg(windows)]
fn exit_windows_native(which: u32) -> std::io::Result<()> {
    use windows::Win32::System::Shutdown::{
        ExitWindowsEx, EWX_LOGOFF, EWX_REBOOT, EWX_SHUTDOWN, SHTDN_REASON_FLAG_PLANNED,
        SHTDN_REASON_MAJOR_OTHER,
    };
    let flags = match which {
        EXIT_REBOOT => EWX_REBOOT,
        EXIT_SHUTDOWN => EWX_SHUTDOWN,
        EXIT_LOGOFF => EWX_LOGOFF,
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unknown exit flag",
            ))
        }
    };
    let reason = SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
    // SAFETY: `flags`/`reason` are well-formed; `ExitWindowsEx` with
    // `SE_SHUTDOWN_NAME` enabled either initiates the exit or fails with a
    // Win32 error checked by the caller. The process does not wait for it.
    unsafe { ExitWindowsEx(flags, reason) }.map_err(std::io::Error::other)
}

#[cfg(windows)]
fn lock_workstation_native() -> std::io::Result<()> {
    use windows::Win32::System::Shutdown::LockWorkStation;
    // SAFETY: `LockWorkStation` takes no arguments and cannot fail by
    // contract misuse; failure is surfaced as `Err`.
    unsafe { LockWorkStation() }.map_err(std::io::Error::other)
}

#[cfg(windows)]
fn suspend_native(hibernate: bool) -> std::io::Result<()> {
    use windows::Win32::System::Power::SetSuspendState;
    // SAFETY: all three flags are explicit (`Hibernate` varies between
    // Sleep/Hibernate, the other two are always false), so the call can
    // only suspend the machine or report failure via the bool return.
    let ok = unsafe { SetSuspendState(hibernate, false, false) };
    if ok {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn sleep_displays_native() -> std::io::Result<()> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        SendMessageW, HWND_BROADCAST, SC_MONITORPOWER, WM_SYSCOMMAND,
    };
    // SAFETY: `HWND_BROADCAST` is the documented broadcast handle,
    // `WM_SYSCOMMAND`/`SC_MONITORPOWER` are well-formed, and `lparam = 2`
    // is the "power off" payload. The return value is not meaningful.
    unsafe {
        let _ = SendMessageW(
            HWND_BROADCAST,
            WM_SYSCOMMAND,
            Some(WPARAM(SC_MONITORPOWER as usize)),
            Some(LPARAM(2)),
        );
    }
    Ok(())
}

#[cfg(windows)]
fn show_screen_saver_native() -> std::io::Result<()> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{GetDesktopWindow, SendMessageW, WM_SYSCOMMAND};
    // `SC_SCREENSAVE` (0xF140) is not exported by windows 0.61; the value
    // matches WinUser.h.
    const SC_SCREENSAVE: u32 = 0xF140;
    // SAFETY: `GetDesktopWindow` returns a valid desktop handle, the
    // message constants are well-formed, and `lparam = 0` is the
    // documented screensaver payload.
    unsafe {
        let hwnd = GetDesktopWindow();
        let _ = SendMessageW(
            hwnd,
            WM_SYSCOMMAND,
            Some(WPARAM(SC_SCREENSAVE as usize)),
            Some(LPARAM(0)),
        );
    }
    Ok(())
}

/// Enables `SE_SHUTDOWN_NAME` on the current process token (SYS-04).
///
/// `OpenProcessToken(TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY)` →
/// `LookupPrivilegeValueW(SE_SHUTDOWN_NAME)` →
/// `AdjustTokenPrivileges(SE_PRIVILEGE_ENABLED)` → `CloseHandle`.
#[cfg(windows)]
fn enable_shutdown_privilege() -> std::io::Result<()> {
    use windows::core::w;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
        TOKEN_ACCESS_MASK, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that must not be
    // closed; it stays valid for the process lifetime and outlives this call.
    let process = unsafe { GetCurrentProcess() };
    let mut token = windows::Win32::Foundation::HANDLE::default();
    // SAFETY: `process` is a valid pseudo-handle, `token` is valid
    // out-storage, and the access mask only requests adjust/query.
    unsafe {
        OpenProcessToken(
            process,
            TOKEN_ACCESS_MASK(TOKEN_ADJUST_PRIVILEGES.0 | TOKEN_QUERY.0),
            &mut token,
        )
    }
    .map_err(std::io::Error::other)?;
    struct TokenClose(windows::Win32::Foundation::HANDLE);
    impl Drop for TokenClose {
        fn drop(&mut self) {
            // SAFETY: `self.0` was opened by `OpenProcessToken` above and is
            // closed exactly once here. A null handle is never stored.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let _close = TokenClose(token);
    let mut luid = windows::Win32::Foundation::LUID::default();
    // SAFETY: the privilege name is a valid static wide string and `luid`
    // is valid out-storage for one LUID.
    unsafe { LookupPrivilegeValueW(None, w!("SeShutdownPrivilege"), &mut luid as *mut _) }
        .map_err(std::io::Error::other)?;
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `token` is open, `privileges` points to one well-formed
    // `TOKEN_PRIVILEGES`, and no previous-state buffer is requested.
    unsafe {
        AdjustTokenPrivileges(
            token,
            false,
            Some(&privileges as *const TOKEN_PRIVILEGES),
            0,
            None,
            None,
        )
    }
    .map_err(std::io::Error::other)
}

// ---------------------------------------------------------------------------
// SYS-07 Energy Saver (registry toggle seam; see module docs).
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn toggle_energy_saver_native() -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_DWORD,
    };
    const SUBKEY: &str = r"Software\Microsoft\EnergySaver";
    let subkey: Vec<u16> = SUBKEY.encode_utf16().chain(std::iter::once(0)).collect();
    let mut key = HKEY::default();
    // SAFETY: `subkey` is a NUL-terminated string that stays alive for the
    // call; `key` is valid out-storage for the opened key.
    unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), &mut key) }
        .ok()
        .map_err(std::io::Error::other)?;
    let enabled = read_energy_saver_enabled(key)?;
    let next: u32 = if enabled { 0 } else { 1 };
    let name: Vec<u16> = "EnergySaverEnabled"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let data = next.to_le_bytes();
    // SAFETY: `key` was opened by `RegCreateKeyW` above, `name` is
    // NUL-terminated and alive for the call, and `data` is exactly 4 bytes
    // for `REG_DWORD`.
    let result =
        unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_DWORD, Some(&data)) };
    // SAFETY: `key` was returned by `RegCreateKeyW` and is closed exactly
    // once here (even when the set failed).
    unsafe {
        let _ = RegCloseKey(key);
    }
    result.ok().map_err(std::io::Error::other)
}

#[cfg(windows)]
fn read_energy_saver_enabled(key: windows::Win32::System::Registry::HKEY) -> std::io::Result<bool> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegQueryValueExW, REG_DWORD, REG_VALUE_TYPE};
    let name: Vec<u16> = "EnergySaverEnabled"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut value_type = REG_VALUE_TYPE(0);
    let mut buffer = [0u8; 4];
    let mut len = buffer.len() as u32;
    // SAFETY: `key` is open, `name` is NUL-terminated and alive, and the
    // out-pointers (`value_type`, `len`) plus `buffer` are valid storage
    // for one `REG_DWORD` value. A missing value means "off" to the caller.
    let result = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type as *mut REG_VALUE_TYPE),
            Some(buffer.as_mut_ptr()),
            Some(&mut len as *mut u32),
        )
    };
    match result.ok() {
        Ok(()) => {
            if value_type == REG_DWORD && len == 4 {
                Ok(u32::from_le_bytes(buffer) != 0)
            } else {
                Ok(false)
            }
        }
        Err(_) => Ok(false),
    }
}

// ---------------------------------------------------------------------------
// SYS-08 SMTC transport + SendInput fallback.
// ---------------------------------------------------------------------------

#[cfg(windows)]
enum SmtcAction {
    TogglePlayPause,
    SkipNext,
    SkipPrevious,
    Seek(i64),
}

/// Tries SMTC first; falls back to `SendInput` media keys for transport.
///
/// `i64` seek deltas are in 100 ns units (10 s = 100_000_000). Seek has no
/// `SendInput` fallback and returns the SMTC error when there is no session.
#[cfg(windows)]
fn smtc_transport_native(action: SmtcAction) -> std::io::Result<()> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    // SAFETY: COM init is thread-local, balanced by `CoUninitialize` below,
    // and runs before any WinRT call on this thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = smtc_transport_inner(&action);
    // SAFETY: balanced with the `CoInitializeEx` above; runs on the same
    // thread that initialized COM.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn smtc_transport_inner(action: &SmtcAction) -> std::io::Result<()> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };

    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .map_err(std::io::Error::other)?
        .get()
        .map_err(std::io::Error::other)?;
    let session = manager.GetCurrentSession().map_err(std::io::Error::other)?;
    let ok = match action {
        SmtcAction::TogglePlayPause => {
            let playing = session
                .GetPlaybackInfo()
                .and_then(|info| info.PlaybackStatus())
                .map(|status| {
                    status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing
                })
                .unwrap_or(false);
            if playing {
                session.TryPauseAsync()
            } else {
                session.TryPlayAsync()
            }
        }
        SmtcAction::SkipNext => session.TrySkipNextAsync(),
        SmtcAction::SkipPrevious => session.TrySkipPreviousAsync(),
        SmtcAction::Seek(delta_ms) => {
            let delta_100ns = *delta_ms * 10_000;
            let current = session
                .GetTimelineProperties()
                .and_then(|timeline| timeline.Position())
                .map(|pos| pos.Duration)
                .unwrap_or(0);
            let target = (current + delta_100ns).max(0);
            session.TryChangePlaybackPositionAsync(target)
        }
    };
    match ok.map_err(std::io::Error::other)?.get() {
        Ok(true) => Ok(()),
        Ok(false) => Err(std::io::Error::other("SMTC transport refused")),
        Err(_) => send_input_fallback(action),
    }
}

#[cfg(windows)]
fn send_input_fallback(action: &SmtcAction) -> std::io::Result<()> {
    // Gated by the same dry-run protocol: `skip_if_dry_run` already ran in
    // `run`, so this injects for real (and `applied` mirrors the plan).
    let virtual_key: u16 = match action {
        SmtcAction::TogglePlayPause => 0xB3, // VK_MEDIA_PLAY_PAUSE
        SmtcAction::SkipNext => 0xB0,        // VK_MEDIA_NEXT_TRACK
        SmtcAction::SkipPrevious => 0xB1,    // VK_MEDIA_PREV_TRACK
        SmtcAction::Seek(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "seek has no SendInput fallback; SMTC required",
            ))
        }
    };
    zug_platform::inject_key(virtual_key, false)?;
    zug_platform::inject_key(virtual_key, true)
}

// ---------------------------------------------------------------------------
// SYS-10/11/13/14 native seams (catalog commands whose `run` path calls
// these only outside dry-run).
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn mixer_ui_native() -> std::io::Result<()> {
    zug_platform::run_system_command("sndvol.exe", "")
}

#[cfg(not(windows))]
fn mixer_ui_native() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(windows)]
fn switch_device_native(command: SystemCommand) -> std::io::Result<()> {
    use crate::devices::{enumerate_devices_native, set_default_device_native, AudioDeviceKind};
    let kind = match command {
        SystemCommand::SwitchAudioOutput => AudioDeviceKind::Output,
        SystemCommand::SwitchAudioInput => AudioDeviceKind::Input,
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a device switch",
            ))
        }
    };
    let devices = enumerate_devices_native(kind)?;
    let default = devices.iter().find(|d| d.is_default);
    let target = default
        .and_then(|current| crate::devices::next_device(&devices, &current.id))
        .or_else(|| devices.first())
        .ok_or_else(|| std::io::Error::other("no audio devices enumerated"))?;
    set_default_device_native(&target.id, kind)
}

#[cfg(not(windows))]
fn switch_device_native(_command: SystemCommand) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// SYS-13 camera privacy: HKCU `ConsentStore\webcam\Value`
/// (`Allow`/`Deny`) toggle — the same consent-store value Windows
/// Settings > Privacy > Camera flips (per-user, reversible, no admin).
/// A full SetupAPI device disable was considered and rejected: it is
/// admin-gated, device-wide and harsher than the Settings toggle.
#[cfg(windows)]
fn toggle_camera_mute_native() -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_SZ,
    };
    const SUBKEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam";
    let subkey: Vec<u16> = SUBKEY.encode_utf16().chain(std::iter::once(0)).collect();
    let mut key = HKEY::default();
    // SAFETY: `subkey` is a NUL-terminated string that stays alive for the
    // call; `key` is valid out-storage for the opened key.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    let currently_allowed = if opened.0 != 0 {
        // Missing key/value: Windows defaults to Allow.
        true
    } else {
        let name: Vec<u16> = "Value".encode_utf16().chain(std::iter::once(0)).collect();
        let mut buffer = [0u16; 32];
        let mut len = (buffer.len() * 2) as u32;
        let mut value_type = windows::Win32::System::Registry::REG_VALUE_TYPE(0);
        // SAFETY: `key` is open, `name` is NUL-terminated and alive,
        // `buffer`/`len`/`value_type` are valid out-storage for one
        // REG_SZ value.
        let queried = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut value_type as *mut _),
                Some(buffer.as_mut_ptr() as *mut u8),
                Some(&mut len as *mut u32),
            )
        };
        // SAFETY: `key` was returned by RegOpenKeyExW and is closed
        // exactly once here.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if queried.0 != 0 || value_type != REG_SZ {
            true
        } else {
            let chars = len as usize / 2;
            String::from_utf16_lossy(&buffer[..chars.min(buffer.len())]) != "Deny"
        }
    };
    let next = if currently_allowed { "Deny" } else { "Allow" };
    let mut key = HKEY::default();
    // SAFETY: `subkey` is a NUL-terminated string that stays alive for the
    // call; `key` is valid out-storage for the created key.
    unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), &mut key) }
        .ok()
        .map_err(std::io::Error::other)?;
    let name: Vec<u16> = "Value".encode_utf16().chain(std::iter::once(0)).collect();
    let value: Vec<u16> = next.encode_utf16().chain(std::iter::once(0)).collect();
    // REG_SZ byte payload: UTF-16LE including the NUL terminator.
    let bytes: Vec<u8> = value.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    // SAFETY: `key` is open, `name` is NUL-terminated and alive for the
    // call, and `bytes` is the exact REG_SZ payload for `next`.
    let result = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)) };
    // SAFETY: `key` was returned by RegCreateKeyW and is closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result.ok().map_err(std::io::Error::other)
}

#[cfg(not(windows))]
fn toggle_camera_mute_native() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// SYS-14 show desktop: `IShellDispatch4::ToggleDesktop` on
/// `Shell.Application` (per spec). Falls back to minimizing all windows
/// when the COM activation fails (older shells without IShellDispatch4).
#[cfg(windows)]
fn show_desktop_native() -> std::io::Result<()> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = show_desktop_inner();
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result.or_else(|_| minimize_all_native())
}

#[cfg(windows)]
fn show_desktop_inner() -> std::io::Result<()> {
    use windows::core::IUnknown;
    use windows::Win32::System::Com::{CLSIDFromProgID, CoCreateInstance, CLSCTX_LOCAL_SERVER};
    use windows::Win32::UI::Shell::IShellDispatch4;
    let prog_id: Vec<u16> = "Shell.Application"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `prog_id` is NUL-terminated and alive for the call.
    let clsid = unsafe { CLSIDFromProgID(windows::core::PCWSTR(prog_id.as_ptr())) }
        .map_err(std::io::Error::other)?;
    // SAFETY: `clsid` was resolved above; CoCreateInstance returns an
    // AddRef'd IShellDispatch4 (Shell.Application serves it in-proc with
    // a local-server fallback).
    let shell: IShellDispatch4 = unsafe {
        CoCreateInstance::<Option<&IUnknown>, IShellDispatch4>(&clsid, None, CLSCTX_LOCAL_SERVER)
    }
    .map_err(std::io::Error::other)?;
    // SAFETY: `shell` is a live IShellDispatch4; ToggleDesktop takes no
    // arguments and either toggles or reports failure via HRESULT.
    unsafe { shell.ToggleDesktop() }.map_err(std::io::Error::other)
}

#[cfg(windows)]
fn minimize_all_native() -> std::io::Result<()> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, IsWindowVisible, ShowWindow, SW_MINIMIZE,
    };
    extern "system" fn minimize(hwnd: HWND, _lparam: LPARAM) -> BOOL {
        // SAFETY: HWND comes from EnumWindows (valid for the call).
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        true.into()
    }
    // SAFETY: `minimize` is a valid EnumWindows callback; no lParam data.
    unsafe {
        let _ = EnumWindows(Some(minimize), LPARAM(0));
    }
    Ok(())
}

#[cfg(not(windows))]
fn show_desktop_native() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// SYS-15 toggle: reads `AppsUseLightTheme` and writes the opposite.
#[cfg(windows)]
fn toggle_appearance_native() -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    };
    const SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let subkey: Vec<u16> = SUBKEY.encode_utf16().chain(std::iter::once(0)).collect();
    let mut key = HKEY::default();
    // SAFETY: `subkey` is a NUL-terminated string that stays alive for the
    // call; `key` is valid out-storage for the opened key.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    let currently_light = if opened.0 != 0 {
        false
    } else {
        let name: Vec<u16> = "AppsUseLightTheme"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut data: u32 = 0;
        let mut len = std::mem::size_of::<u32>() as u32;
        let mut value_type = windows::Win32::System::Registry::REG_VALUE_TYPE(0);
        // SAFETY: `key` is open, `name` is NUL-terminated and alive, and
        // `data`/`len`/`value_type` are valid out-storage for one DWORD.
        let queried = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut value_type as *mut _),
                Some(&mut data as *mut u32 as *mut u8),
                Some(&mut len as *mut u32),
            )
        };
        // SAFETY: `key` was returned by RegOpenKeyExW and is closed exactly
        // once here.
        unsafe {
            let _ = RegCloseKey(key);
        }
        queried.0 == 0 && data == 1
    };
    // Light -> dark, dark -> light.
    set_appearance(currently_light)
}

#[cfg(not(windows))]
fn toggle_appearance_native() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confirm::ConfirmationState;

    fn set_dry_run(on: bool) {
        // SAFETY: `ZUG_DRY_RUN` only affects `zug_platform::dry_run_enabled`;
        // the caller holds `crate::DRY_RUN_TEST_LOCK` for the whole block.
        unsafe {
            match on {
                true => std::env::set_var("ZUG_DRY_RUN", "1"),
                false => std::env::remove_var("ZUG_DRY_RUN"),
            }
        }
    }

    fn restore_env(prior: Option<std::ffi::OsString>) {
        // SAFETY: see `set_dry_run`; restores the pre-test environment.
        unsafe {
            match prior {
                Some(v) => std::env::set_var("ZUG_DRY_RUN", v),
                None => std::env::remove_var("ZUG_DRY_RUN"),
            }
        }
    }

    /// One armed-then-confirmed dry-run dispatch: asserts the guard, the
    /// outcome shape and that the dry-run log equals `plan_effects`.
    fn assert_dry_run_dispatch(command: SystemCommand) {
        let prior = std::env::var_os("ZUG_DRY_RUN");
        set_dry_run(true);
        zug_platform::log().clear();
        let applied_before = zug_platform::applied().entries().len();
        let mut state = ConfirmationState::new();
        let first = execute(command, &mut state);
        let expected = plan_effects(command);
        if command.is_destructive() {
            // Arming records nothing: the log only grows on the confirming Enter.
            let log_after_arm = zug_platform::log().entries().len();
            let second = execute(command, &mut state);
            assert!(!first.executed, "{command:?} first Enter must only arm");
            assert!(first.armed, "{command:?} must report armed");
            assert!(
                first.toast.is_some(),
                "{command:?} armed outcome needs a toast"
            );
            assert!(first.effects.is_empty(), "arming must not plan effects");
            assert_eq!(log_after_arm, 0, "arming must not record intents");
            assert!(second.executed, "{command:?} second Enter must execute");
            assert!(second.dry_run, "{command:?} lab dispatch is dry-run");
            assert_eq!(second.effects, expected, "{command:?} outcome effects");
            assert_eq!(second.error, None, "{command:?} dry-run has no error");
            assert_eq!(
                zug_platform::log().entries(),
                expected,
                "{command:?} dry-run log must equal the plan"
            );
            assert_eq!(
                zug_platform::applied().entries().len(),
                applied_before,
                "{command:?} dry-run must never write the applied log"
            );
        } else {
            assert!(first.executed, "{command:?} immediate must execute");
            assert!(first.dry_run, "{command:?} lab dispatch is dry-run");
            assert_eq!(first.effects, expected, "{command:?} outcome effects");
            assert_eq!(first.error, None, "{command:?} dry-run has no error");
            assert_eq!(
                zug_platform::log().entries(),
                expected,
                "{command:?} dry-run log must equal the plan"
            );
            assert_eq!(
                zug_platform::applied().entries().len(),
                applied_before,
                "{command:?} dry-run must never write the applied log"
            );
            // Second Enter re-executes immediately (no arm to consume).
            zug_platform::log().clear();
            let again = execute(command, &mut state);
            assert!(
                again.executed && !again.armed,
                "{command:?} stays immediate"
            );
            assert_eq!(
                zug_platform::log().entries(),
                expected,
                "{command:?} second immediate dispatch must log the plan again"
            );
        }
        restore_env(prior);
        zug_platform::log().clear();
    }

    #[test]
    fn dry_run_dispatch_covers_every_sys_command() {
        let _guard = crate::DRY_RUN_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for command in crate::catalog::catalog() {
            assert_dry_run_dispatch(command);
        }
    }

    #[test]
    fn dry_run_wrappers_hit_the_same_plans() {
        let _guard = crate::DRY_RUN_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let prior = std::env::var_os("ZUG_DRY_RUN");
        set_dry_run(true);
        let check = |outcome: Outcome, command: SystemCommand| {
            assert!(outcome.executed, "{command:?}");
            assert!(outcome.dry_run, "{command:?}");
            assert_eq!(outcome.effects, plan_effects(command), "{command:?}");
            assert_eq!(outcome.error, None, "{command:?}");
        };
        check(lock_screen(), SystemCommand::LockScreen);
        check(sleep(), SystemCommand::Sleep);
        check(hibernate(), SystemCommand::Hibernate);
        check(sleep_displays(), SystemCommand::SleepDisplays);
        check(show_screen_saver(), SystemCommand::ShowScreenSaver);
        check(toggle_energy_saver(), SystemCommand::ToggleEnergySaver);
        check(play_or_pause_media(), SystemCommand::PlayOrPauseMedia);
        check(next_track(), SystemCommand::NextTrack);
        check(previous_track(), SystemCommand::PreviousTrack);
        check(seek_forward(), SystemCommand::SeekForward);
        check(seek_backward(), SystemCommand::SeekBackward);
        check(volume_up(), SystemCommand::VolumeUp);
        check(volume_down(), SystemCommand::VolumeDown);
        check(set_volume(0), SystemCommand::SetVolume0);
        check(set_volume(25), SystemCommand::SetVolume25);
        check(set_volume(50), SystemCommand::SetVolume50);
        check(set_volume(75), SystemCommand::SetVolume75);
        check(set_volume(100), SystemCommand::SetVolume100);
        check(mute_volume(), SystemCommand::MuteVolume);
        check(unmute_volume(), SystemCommand::UnmuteVolume);
        check(open_volume_mixer(), SystemCommand::OpenVolumeMixer);
        check(
            toggle_microphone_mute(),
            SystemCommand::ToggleMicrophoneMute,
        );
        check(toggle_camera_mute(), SystemCommand::ToggleCameraMute);
        check(show_desktop(), SystemCommand::ShowDesktop);
        check(
            toggle_system_appearance(),
            SystemCommand::ToggleSystemAppearance,
        );
        check(set_dark_mode(), SystemCommand::SetDarkMode);
        check(set_light_mode(), SystemCommand::SetLightMode);
        check(enable_auto_dark_mode(), SystemCommand::EnableAutoDarkMode);
        check(toggle_hdr(), SystemCommand::ToggleHdr);
        check(toggle_auto_hdr(), SystemCommand::ToggleAutoHdr);
        check(toggle_night_light(), SystemCommand::ToggleNightLight);
        check(brightness_up(), SystemCommand::BrightnessUp);
        check(brightness_down(), SystemCommand::BrightnessDown);
        check(set_brightness(0), SystemCommand::SetBrightness0);
        check(set_brightness(25), SystemCommand::SetBrightness25);
        check(set_brightness(50), SystemCommand::SetBrightness50);
        check(set_brightness(75), SystemCommand::SetBrightness75);
        check(set_brightness(100), SystemCommand::SetBrightness100);
        // Non-preset brightness: failed outcome, no dispatch.
        let bad_brightness = set_brightness(30);
        assert!(!bad_brightness.executed, "non-preset must not execute");
        assert!(bad_brightness.error.is_some(), "non-preset must explain");
        check(open_recycle_bin(), SystemCommand::OpenRecycleBin);
        check(eject_all_disks(), SystemCommand::EjectAllDisks);
        check(toggle_hidden_files(), SystemCommand::ToggleHiddenFiles);
        check(
            toggle_file_extensions(),
            SystemCommand::ToggleFileExtensions,
        );
        check(hide_all_apps(), SystemCommand::HideAllApps);
        check(toggle_wifi(), SystemCommand::ToggleWifi);
        check(list_wifi_networks(), SystemCommand::ListWifiNetworks);
        check(connect_wifi_network(), SystemCommand::ConnectWifiNetwork);
        check(disconnect_wifi(), SystemCommand::DisconnectWifi);
        check(toggle_bluetooth(), SystemCommand::ToggleBluetooth);
        check(
            connect_bluetooth_device(),
            SystemCommand::ConnectBluetoothDevice,
        );
        check(pair_bluetooth_device(), SystemCommand::PairBluetoothDevice);
        check(toggle_airplane_mode(), SystemCommand::ToggleAirplaneMode);
        check(dismiss_notifications(), SystemCommand::DismissNotifications);
        check(toggle_do_not_disturb(), SystemCommand::ToggleDoNotDisturb);
        check(open_task_manager(), SystemCommand::OpenTaskManager);
        // Non-preset volume: failed outcome, no dispatch.
        let bad = set_volume(30);
        assert!(!bad.executed, "non-preset must not execute");
        assert!(bad.error.is_some(), "non-preset must explain itself");
        // Destructive wrappers: first Enter arms, second confirms.
        zug_platform::log().clear();
        let mut state = ConfirmationState::new();
        let first = restart(&mut state);
        assert!(
            !first.executed && first.armed,
            "restart first Enter must arm"
        );
        assert!(
            zug_platform::log().is_empty(),
            "arming must not touch the dry-run log"
        );
        let second = restart(&mut state);
        check(second, SystemCommand::Restart);
        let mut state = ConfirmationState::new();
        assert!(!shut_down(&mut state).executed);
        zug_platform::log().clear();
        check(shut_down(&mut state), SystemCommand::ShutDown);
        let mut state = ConfirmationState::new();
        assert!(!log_out(&mut state).executed);
        zug_platform::log().clear();
        check(log_out(&mut state), SystemCommand::LogOut);
        // New destructive wrappers: first Enter arms, second confirms.
        let mut state = ConfirmationState::new();
        assert!(!empty_recycle_bin(&mut state).executed);
        zug_platform::log().clear();
        check(
            empty_recycle_bin(&mut state),
            SystemCommand::EmptyRecycleBin,
        );
        let mut state = ConfirmationState::new();
        assert!(!quit_all_apps(&mut state).executed);
        zug_platform::log().clear();
        check(quit_all_apps(&mut state), SystemCommand::QuitAllApps);
        let mut state = ConfirmationState::new();
        assert!(!empty_clipboard(&mut state).executed);
        zug_platform::log().clear();
        check(empty_clipboard(&mut state), SystemCommand::EmptyClipboard);
        let mut state = ConfirmationState::new();
        assert!(!clear_temp_files(&mut state).executed);
        zug_platform::log().clear();
        check(clear_temp_files(&mut state), SystemCommand::ClearTempFiles);
        let mut state = ConfirmationState::new();
        assert!(!restart_explorer(&mut state).executed);
        zug_platform::log().clear();
        check(restart_explorer(&mut state), SystemCommand::RestartExplorer);
        restore_env(prior);
        zug_platform::log().clear();
    }

    #[test]
    fn arming_records_no_win32_effects() {
        let _guard = crate::DRY_RUN_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let prior = std::env::var_os("ZUG_DRY_RUN");
        set_dry_run(true);
        zug_platform::log().clear();
        let mut state = ConfirmationState::new();
        let armed = execute(SystemCommand::ShutDown, &mut state);
        assert!(!armed.executed);
        assert!(armed.armed);
        assert_eq!(
            armed.toast.as_deref(),
            Some("Press Enter again to Shut Down · Esc to cancel")
        );
        assert!(
            zug_platform::log().is_empty(),
            "arming must not touch the dry-run log"
        );
        // Esc cancels: the next Enter on the same command arms again.
        assert!(state.on_escape());
        let rearmed = execute(SystemCommand::ShutDown, &mut state);
        assert!(!rearmed.executed && rearmed.armed);
        assert!(zug_platform::log().is_empty());
        restore_env(prior);
        zug_platform::log().clear();
    }

    #[test]
    fn dry_run_mixer_device_and_solar_wrappers_record_intents_only() {
        let _guard = crate::DRY_RUN_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let prior = std::env::var_os("ZUG_DRY_RUN");
        set_dry_run(true);
        zug_platform::log().clear();
        let applied_before = zug_platform::applied().entries().len();

        // SYS-10 per-app: intents only.
        set_app_volume("Arc.exe", 50).unwrap();
        assert_eq!(
            zug_platform::log().entries(),
            vec![SideEffect::new(
                "ISimpleAudioVolume::SetMasterVolume",
                "process=\"Arc.exe\" level_percent=50"
            )]
        );
        zug_platform::log().clear();
        set_app_muted("Arc.exe", true).unwrap();
        assert_eq!(
            zug_platform::log().entries(),
            vec![SideEffect::new(
                "ISimpleAudioVolume::SetMute",
                "process=\"Arc.exe\" muted=true"
            )]
        );

        // SYS-11 device switch + enumeration: intents only.
        zug_platform::log().clear();
        switch_audio_output("id::speakers").unwrap();
        switch_audio_input("id::mic").unwrap();
        let devices = enumerate_audio_devices(crate::devices::AudioDeviceKind::Input).unwrap();
        assert!(devices.is_empty(), "dry-run has no OS device list");
        assert_eq!(
            zug_platform::log().entries(),
            vec![
                SideEffect::new(
                    "IPolicyConfig::SetDefaultEndpoint",
                    "flow=eRender role=eConsole device_id=\"id::speakers\""
                ),
                SideEffect::new(
                    "IPolicyConfig::SetDefaultEndpoint",
                    "flow=eCapture role=eConsole device_id=\"id::mic\""
                ),
                SideEffect::new(
                    "IMMDeviceEnumerator::EnumAudioEndpoints",
                    "flow=eCapture state=eActive"
                ),
            ]
        );

        // SYS-15 Auto Dark Mode: solar decision + registry intents only.
        zug_platform::log().clear();
        // The verdict depends on the machine's local time; assert only
        // that it is a well-formed solar decision and that the registry
        // data matches the verdict (clock-independent).
        let dark = apply_auto_dark_mode(0.0, 0.0, 0).unwrap();
        let entries = zug_platform::log().entries();
        assert_eq!(
            entries.len(),
            4,
            "solar + 2 registry + broadcast: {entries:?}"
        );
        assert_eq!(entries[0].api, "SunCalendar::desired_dark");
        assert!(
            entries[0].detail.contains(&format!("dark={dark}")),
            "{}",
            entries[0].detail
        );
        assert_eq!(entries[1].api, "RegSetValueExW");
        let want_data = if dark { "data=0" } else { "data=1" };
        assert!(
            entries[1].detail.contains(want_data),
            "{}",
            entries[1].detail
        );
        assert_eq!(entries[3].api, "SendMessageTimeoutW");

        assert_eq!(
            zug_platform::applied().entries().len(),
            applied_before,
            "dry-run must never write the applied log"
        );
        restore_env(prior);
        zug_platform::log().clear();
    }
}
