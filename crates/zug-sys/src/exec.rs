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
}
