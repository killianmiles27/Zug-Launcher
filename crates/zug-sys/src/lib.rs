//! Windows system commands crate (`zug-sys`), SYS-01..15.
//!
//! Modules:
//!
//! * [`catalog`]: the 33-entry Verb + Object catalogue ([`SystemCommand`],
//!   [`catalog`], [`search_items`]) with rich SYS keywords and the pure
//!   [`plan_effects`] Win32/WinRT plan per command.
//! * [`audio`]: SYS-09/SYS-12 endpoint-volume helpers (presets, step,
//!   scalar conversion) + the native `IAudioEndpointVolume` half.
//! * [`mixer`]: SYS-10 `VolumeMixer` model + live `IAudioSessionManager2`
//!   → `ISimpleAudioVolume` enumeration.
//! * [`devices`]: SYS-11 [`devices::AudioDevice`] model + live
//!   `IMMDeviceEnumerator` enumeration + `IPolicyConfig` switch.
//! * [`sun`]: SYS-15 NOAA solar clock for Auto Dark Mode.
//! * [`confirm`]: the Enter-to-confirm guard ([`ConfirmationState`]) for
//!   the SYS-04 destructive trio (Restart / Shut Down / Log Out).
//! * [`exec`]: the single [`execute`] entry point behind
//!   [`zug_platform::skip_if_dry_run`] + [`zug_platform::applied`], plus
//!   per-SYS wrappers (`lock_screen`, `volume_up`, `toggle_microphone_mute`,
//!   `show_desktop`, …).
//!
//! Lab and tests only ever record intents: no real lock, sleep, hibernate,
//! shutdown, monitor-off, screensaver, registry write, media-key
//! injection, volume change, device switch or theme write runs while
//! dry-run is on (AGENTS.md §2.4, LAB-09).

pub mod audio;
pub mod catalog;
pub mod confirm;
pub mod devices;
pub mod exec;
pub mod mixer;
pub mod sun;

pub use audio::{
    clamp_percent, is_volume_preset, percent_to_scalar, scalar_to_percent, step_percent,
    VOLUME_PRESETS, VOLUME_STEP_PERCENT,
};
pub use catalog::{catalog, catalog_len, plan_effects, search_item, search_items, SystemCommand};
pub use confirm::{ConfirmationState, EnterDecision};
pub use devices::{next_device, validate_switch, AudioDevice, AudioDeviceKind};
pub use exec::{
    execute, hibernate, lock_screen, log_out, next_track, play_or_pause_media, previous_track,
    restart, run_immediate, seek_backward, seek_forward, show_screen_saver, shut_down, sleep,
    sleep_displays, toggle_energy_saver, Outcome,
};
pub use mixer::{MixerSession, VolumeMixer};
pub use sun::{
    day_of_year, desired_dark_at_local, desired_dark_at_utc, is_leap_year, is_night_utc,
    solar_times, to_local_minutes, SolarTimes,
};

/// Test-only lock serializing the dry-run tests that share the process-wide
/// `ZUG_DRY_RUN` env and `zug_platform` dry-run log (see
/// [`exec::tests`]). Without a shared lock, parallel tests race on the log
/// and flake.
#[cfg(test)]
pub(crate) static DRY_RUN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
