//! Windows system commands crate (`zug-sys`), SYS-01..28.
//!
//! Modules:
//!
//! * [`catalog`]: the 64-entry Verb + Object catalogue ([`SystemCommand`],
//!   [`catalog`], [`search_items`]) with rich SYS keywords and the pure
//!   [`plan_effects`] Win32/WinRT plan per command.
//! * [`audio`]: SYS-09/SYS-12 endpoint-volume helpers (presets, step,
//!   scalar conversion) + the native `IAudioEndpointVolume` half.
//! * [`mixer`]: SYS-10 `VolumeMixer` model + live `IAudioSessionManager2`
//!   → `ISimpleAudioVolume` enumeration.
//! * [`devices`]: SYS-11 [`devices::AudioDevice`] model + live
//!   `IMMDeviceEnumerator` enumeration + `IPolicyConfig` switch.
//! * [`sun`]: SYS-15 NOAA solar clock for Auto Dark Mode.
//! * [`display`]: SYS-16 HDR / Auto HDR (DisplayConfig advanced color).
//! * [`nightlight`]: SYS-17 CloudStore `BlueLightReductionState` blob
//!   parser + toggle writer.
//! * [`brightness`]: SYS-18 brightness presets/step + DDC/CI (`0x10`) native.
//! * [`storage`]: SYS-19 Recycle Bin + SYS-20 eject (`CM_Request_Device_EjectW`).
//! * [`explorer`]: SYS-21 `Explorer\Advanced` Hidden/HideFileExt toggles.
//! * [`windowmgmt`]: SYS-22 hide/quit all apps except the frontmost.
//! * [`wifi`]: SYS-23 Wi-Fi list/connect/disconnect/toggle.
//! * [`bluetooth`]: SYS-24 Bluetooth toggle/connect/pair.
//! * [`airplane`]: SYS-25 airplane mode (all radios).
//! * [`notifications`]: SYS-26 dismiss/do-not-disturb.
//! * [`maintenance`]: SYS-27 empty clipboard + clear temp.
//! * [`sysmgr`]: SYS-28 task manager + Explorer restart.
//! * [`com`]: COM apartment RAII guard (`CoInitializeEx`/`CoUninitialize`)
//!   shared by the Radio natives.
//! * [`confirm`]: the Enter-to-confirm guard ([`ConfirmationState`]) for
//!   the destructive commands (SYS-04 trio, Empty Recycle Bin, Quit All Apps,
//!   Empty Clipboard, Clear Temp Files, Restart Explorer).
//! * [`exec`]: the single [`execute`] entry point behind
//!   [`zug_platform::skip_if_dry_run`] + [`zug_platform::applied`], plus
//!   per-SYS wrappers (`lock_screen`, `volume_up`, `toggle_microphone_mute`,
//!   `show_desktop`, `toggle_hdr`, `quit_all_apps`, …).
//!
//! Lab and tests only ever record intents: no real lock, sleep, hibernate,
//! shutdown, monitor-off, screensaver, registry write, media-key
//! injection, volume change, device switch, theme write, HDR/brightness
//! change, Night Light write, bin empty, eject, Explorer toggle, window
//! hide/quit, radio, WLAN, clipboard, temp, process or shell change runs
//! while dry-run is on (AGENTS.md §2.4, LAB-09).

pub mod airplane;
pub mod audio;
pub mod bluetooth;
pub mod brightness;
pub mod catalog;
pub mod com;
pub mod confirm;
pub mod devices;
pub mod display;
pub mod exec;
pub mod explorer;
pub mod maintenance;
pub mod mixer;
pub mod nightlight;
pub mod notifications;
pub mod storage;
pub mod sun;
pub mod sysmgr;
pub mod wifi;
pub mod windowmgmt;

pub use audio::{
    clamp_percent, is_volume_preset, percent_to_scalar, scalar_to_percent, step_percent,
    VOLUME_PRESETS, VOLUME_STEP_PERCENT,
};
pub use brightness::{
    clamp_brightness, is_brightness_preset, step_brightness, BRIGHTNESS_PRESETS,
    BRIGHTNESS_STEP_PERCENT, VCP_BRIGHTNESS,
};
pub use catalog::{catalog, catalog_len, plan_effects, search_item, search_items, SystemCommand};
pub use confirm::{ConfirmationState, EnterDecision};
pub use devices::{next_device, validate_switch, AudioDevice, AudioDeviceKind};
pub use display::AUTO_HDR_SUPPORTED;
pub use exec::{
    brightness_down, brightness_up, eject_all_disks, empty_recycle_bin, execute, hibernate,
    hide_all_apps, lock_screen, log_out, next_track, open_recycle_bin, play_or_pause_media,
    previous_track, quit_all_apps, restart, run_immediate, seek_backward, seek_forward,
    set_brightness, show_screen_saver, shut_down, sleep, sleep_displays, toggle_auto_hdr,
    toggle_energy_saver, toggle_file_extensions, toggle_hdr, toggle_hidden_files,
    toggle_night_light, Outcome,
};
pub use exec::{
    clear_temp_files, connect_bluetooth_device, connect_wifi_network, disconnect_wifi,
    dismiss_notifications, empty_clipboard, list_wifi_networks, open_task_manager,
    pair_bluetooth_device, restart_explorer, toggle_airplane_mode, toggle_bluetooth,
    toggle_do_not_disturb, toggle_wifi,
};
pub use mixer::{MixerSession, VolumeMixer};
pub use nightlight::{
    filetime_to_unix, is_on, parse_blob, synthesize_blob, toggle_state_blob, unix_to_filetime,
    NightLightError, NightLightState, ParsedBlob,
};
pub use storage::{drive_root, drives_from_mask, is_removable_drive};
pub use sun::{
    day_of_year, desired_dark_at_local, desired_dark_at_utc, is_leap_year, is_night_utc,
    solar_times, to_local_minutes, SolarTimes,
};
pub use windowmgmt::{is_app_window, is_excluded_class, target_count, targets, WindowSnapshot};

/// Test-only lock serializing the dry-run tests that share the process-wide
/// `ZUG_DRY_RUN` env and `zug_platform` dry-run log (see
/// [`exec::tests`]). Without a shared lock, parallel tests race on the log
/// and flake.
#[cfg(test)]
pub(crate) static DRY_RUN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
