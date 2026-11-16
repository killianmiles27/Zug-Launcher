//! Windows system commands crate (`zug-sys`), SYS-01..08.
//!
//! Three modules:
//!
//! * [`catalog`]: the 14-entry Verb + Object catalogue ([`SystemCommand`],
//!   [`catalog`], [`search_items`]) with rich SYS keywords and the pure
//!   [`plan_effects`] Win32/WinRT plan per command.
//! * [`confirm`]: the Enter-to-confirm guard ([`ConfirmationState`]) for
//!   the SYS-04 destructive trio (Restart / Shut Down / Log Out).
//! * [`exec`]: the single [`execute`] entry point behind
//!   [`zug_platform::skip_if_dry_run`] + [`zug_platform::applied`], plus
//!   per-SYS wrappers (`lock_screen`, `sleep`, `hibernate`, `restart`, …).
//!
//! Lab and tests only ever record intents: no real lock, sleep, hibernate,
//! shutdown, monitor-off, screensaver, registry write or media-key
//! injection runs while dry-run is on (AGENTS.md §2.4, LAB-09).

pub mod catalog;
pub mod confirm;
pub mod exec;

pub use catalog::{catalog, catalog_len, plan_effects, search_item, search_items, SystemCommand};
pub use confirm::{ConfirmationState, EnterDecision};
pub use exec::{
    execute, hibernate, lock_screen, log_out, next_track, play_or_pause_media, previous_track,
    restart, run_immediate, seek_backward, seek_forward, show_screen_saver, shut_down, sleep,
    sleep_displays, toggle_energy_saver, Outcome,
};

/// Test-only lock serializing the dry-run tests that share the process-wide
/// `ZUG_DRY_RUN` env and `zug_platform` dry-run log (see
/// [`exec::tests`]). Without a shared lock, parallel tests race on the log
/// and flake.
#[cfg(test)]
pub(crate) static DRY_RUN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
