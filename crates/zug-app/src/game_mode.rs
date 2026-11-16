//! Pure foreground game detection policy plus the Win32 adapter.
//!
//! The pure core ([`GameModeStateMachine`]) is what lab scenarios and unit
//! tests reason about: it decides whether the currently foreground app is a
//! game (allowlist / Game Config Store / D3D fullscreen / fullscreen+busy),
//! whether game mode is manually forced on or off, and whether a global
//! hotkey must be paused while a game is active. The Win32 adapter
//! ([`ForegroundGameMonitor`]) supplies that pure core with real inputs —
//! the `EVENT_SYSTEM_FOREGROUND` WinEvent hook, `SHQueryUserNotificationState`,
//! the GameBar / GameConfigStore registry keys and the foreground exe — and
//! every real call sits behind [`zug_platform::skip_if_dry_run`], so lab mode
//! (always dry-run) records the intended calls without installing a hook,
//! reading the registry or touching the foreground window (AGENTS.md §2.2/§2.4).

use std::sync::atomic::{AtomicBool, Ordering};

/// Registry keys consulted for game detection (reads only, never writes).
///
/// `HKCU\Software\Microsoft\GameBar` holds per-game overrides written by
/// Game Bar itself; `System\GameConfigStore\Children` under the current-user
/// hive is the per-game GameConfigStore record. Both are probed with
/// `RegOpenKeyExW(KEY_READ)` and closed again — opening a key that does not
/// exist is the normal "not a game" answer.
pub const GAMEBAR_REGISTRY_KEY: &str = r"Software\Microsoft\GameBar";
/// GameConfigStore per-game records live under the current-user `System`
/// hive; the exe name is appended as a subkey when probing one process.
pub const GAME_CONFIG_STORE_REGISTRY_KEY: &str = r"System\GameConfigStore\Children";

#[derive(Clone, Debug, Default)]
pub struct GameDetectorConfig {
    pub allowlist: Vec<String>,
    pub denylist: Vec<String>,
    pub never_pause_launcher: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ForegroundGame {
    pub executable: String,
    pub fullscreen: bool,
    pub d3d_fullscreen: bool,
    pub busy: bool,
    pub game_config_match: bool,
}

#[derive(Clone, Debug, Default)]
pub struct GameModeStateMachine {
    pub config: GameDetectorConfig,
    /// `None` uses detection; `Some` explicitly forces the mode on or off.
    pub manual_override: Option<bool>,
    detected: bool,
}

impl GameModeStateMachine {
    pub fn foreground_changed(&mut self, foreground: &ForegroundGame) {
        let matches = |names: &[String]| {
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&foreground.executable))
        };
        self.detected = if matches(&self.config.denylist) {
            false
        } else {
            matches(&self.config.allowlist)
                || foreground.game_config_match
                || foreground.d3d_fullscreen
                || (foreground.fullscreen && foreground.busy)
        };
    }

    pub fn active(&self) -> bool {
        self.manual_override.unwrap_or(self.detected)
    }
    pub fn toggle(&mut self) {
        self.manual_override = Some(!self.active());
    }
    pub fn launcher_hotkey_allowed(&self) -> bool {
        !self.active() || self.config.never_pause_launcher
    }

    /// Whether a global hotkey should be ignored while a game is active.
    /// The launcher shortcut can be exempted independently of other shortcuts.
    pub fn hotkey_paused(&self, launcher_hotkey: bool) -> bool {
        self.active() && !(launcher_hotkey && self.config.never_pause_launcher)
    }

    /// Guards one fed hotkey outcome: a hotkey that would have triggered is
    /// paused only when game mode is active and this hotkey is not exempt.
    /// `Triggered` is the only outcome the pause can suppress — repeats,
    /// injected events, AltGr chords and mismatches never reach the guard.
    pub fn guard_hotkey_outcome(
        &self,
        outcome: zug_platform::hotkey::HotkeyOutcome,
        launcher_hotkey: bool,
    ) -> bool {
        outcome == zug_platform::hotkey::HotkeyOutcome::Triggered
            && self.hotkey_paused(launcher_hotkey)
    }
}

/// Whether the launcher hotkey must pause in the current game state.
pub fn should_pause_hotkey(state: &GameModeStateMachine, launcher_hotkey: bool) -> bool {
    state.hotkey_paused(launcher_hotkey)
}

/// Pure mapping of `SHQueryUserNotificationState` to detection inputs.
///
/// `QUNS_RUNNING_D3D_FULL_SCREEN` means a D3D app is exclusive-fullscreen;
/// `QUNS_BUSY` means the system reports the foreground app is busy
/// (fullscreen). Anything else (or a failed query) is not a game signal.
pub fn notification_state_is_game(d3d_fullscreen: bool, busy: bool) -> (bool, bool) {
    (d3d_fullscreen, busy)
}

/// The Win32 user-notification state, reduced to the two game signals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotificationState {
    pub d3d_fullscreen: bool,
    pub busy: bool,
}

/// Reads `SHQueryUserNotificationState` for the two game signals.
///
/// Behind `skip_if_dry_run` (`SHQueryUserNotificationState`): in dry-run the
/// call is recorded and `NotificationState::default()` (no game signal) is
/// returned, so lab never queries the shell. Real path maps
/// `QUNS_RUNNING_D3D_FULL_SCREEN` → `d3d_fullscreen` and `QUNS_BUSY` → `busy`.
pub fn query_notification_state() -> NotificationState {
    if zug_platform::skip_if_dry_run(
        "SHQueryUserNotificationState",
        "pquns=QUERY_USER_NOTIFICATION_STATE",
    ) {
        return NotificationState::default();
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{
            SHQueryUserNotificationState, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN,
        };
        // SAFETY: SHQueryUserNotificationState takes no handle; the output
        // enum is written by shell32 and returned by value.
        let state = unsafe { SHQueryUserNotificationState() }.unwrap_or_default();
        // `QUERY_USER_NOTIFICATION_STATE` has no Default in windows-rs 0.61
        // beyond zero; compare by value instead of relying on a sentinel.
        NotificationState {
            d3d_fullscreen: state == QUNS_RUNNING_D3D_FULL_SCREEN,
            busy: state == QUNS_BUSY,
        }
    }
    #[cfg(not(windows))]
    {
        NotificationState::default()
    }
}

/// Probes the GameBar / GameConfigStore registry for one executable.
///
/// Behind `skip_if_dry_run` (`RegOpenKeyExW` / `RegCloseKey`): in dry-run the
/// intended probes are recorded and `false` is returned, so lab never reads
/// the real registry. The real path opens
/// `HKCU\Software\Microsoft\GameBar\<exe>` and
/// `HKCU\System\GameConfigStore\Children\<exe>` with `KEY_READ`; either
/// opening successfully is a game-config match. Keys are always closed.
pub fn game_config_match(executable: &str) -> bool {
    let gamebar = format!("{GAMEBAR_REGISTRY_KEY}\\{executable}");
    let store = format!("{GAME_CONFIG_STORE_REGISTRY_KEY}\\{executable}");
    // Record the intended probes before the empty-exe short-circuit, so a
    // dry-run poll with no foreground exe still leaves registry evidence.
    if zug_platform::skip_if_dry_run(
        "RegOpenKeyExW",
        format!("hKey=HKEY_CURRENT_USER subKey={gamebar:?} sam=KEY_READ; RegCloseKey"),
    ) {
        return false;
    }
    if zug_platform::skip_if_dry_run(
        "RegOpenKeyExW",
        format!("hKey=HKEY_CURRENT_USER subKey={store:?} sam=KEY_READ; RegCloseKey"),
    ) {
        return false;
    }
    if executable.is_empty() || executable.contains('\0') {
        return false;
    }
    #[cfg(windows)]
    {
        registry_key_exists(&gamebar) || registry_key_exists(&store)
    }
    #[cfg(not(windows))]
    {
        let _ = (gamebar, store);
        false
    }
}

#[cfg(windows)]
fn registry_key_exists(subkey: &str) -> bool {
    use windows::{
        core::PCWSTR,
        Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ},
    };
    let path: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let mut key = HKEY::default();
    // SAFETY: the subkey string is terminated and alive during the call;
    // `key` points at valid output storage and is closed exactly once on
    // success.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if opened.is_err() {
        return false;
    }
    // SAFETY: `key` was returned by RegOpenKeyExW and is closed once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    true
}

/// Returns the foreground window's executable file name, if any.
///
/// Behind `skip_if_dry_run` (`GetForegroundWindow`,
/// `GetWindowThreadProcessId`, `OpenProcess`,
/// `QueryFullProcessImageNameW`, `CloseHandle`): in dry-run the intended
/// calls are recorded and `None` is returned. The real path resolves the
/// foreground `HWND` to a process id, opens that process with
/// `PROCESS_QUERY_LIMITED_INFORMATION` and reads the image path with
/// `QueryFullProcessImageNameW`; only the file name component is returned.
/// The process handle is always closed.
pub fn foreground_executable() -> Option<String> {
    if zug_platform::skip_if_dry_run(
        "GetForegroundWindow",
        "hwnd=HWND; GetWindowThreadProcessId; OpenProcess PROCESS_QUERY_LIMITED_INFORMATION; QueryFullProcessImageNameW; CloseHandle",
    ) {
        return None;
    }
    #[cfg(windows)]
    {
        foreground_executable_win32()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn foreground_executable_win32() -> Option<String> {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    let hwnd: HWND = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32)) };
    if pid == 0 {
        return None;
    }
    // SAFETY: Win32 validates the process id; the returned handle is owned
    // and closed below exactly once.
    let handle: HANDLE =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 512];
    let mut size: u32 = buffer.len() as u32;
    // SAFETY: `handle` is a valid process handle, `buffer` is valid output
    // storage for `size` wide chars, and the flags are the default format.
    let result = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
    };
    // SAFETY: handle was returned by OpenProcess and is closed once.
    unsafe {
        let _ = CloseHandle(handle);
    }
    result.ok()?;
    let path = String::from_utf16_lossy(&buffer[..size as usize]);
    let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned();
    (!name.is_empty()).then_some(name)
}

/// Checks whether the active foreground window covers its monitor bounds.
fn foreground_window_covers_monitor() -> bool {
    if zug_platform::dry_run_enabled() {
        return false;
    }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::RECT,
            Graphics::Gdi::{
                GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
            },
            UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect},
        };
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return false;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return false;
        }
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if monitor.0.is_null() {
            return false;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return false;
        }
        let mon = info.rcMonitor;
        rect.left <= mon.left
            && rect.top <= mon.top
            && rect.right >= mon.right
            && rect.bottom >= mon.bottom
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Snapshot of one foreground observation for the pure state machine.
pub fn poll_foreground() -> ForegroundGame {
    let notification = query_notification_state();
    let executable = foreground_executable().unwrap_or_default();
    let game_config = game_config_match(&executable);
    let (d3d_fullscreen, busy) =
        notification_state_is_game(notification.d3d_fullscreen, notification.busy);
    let fullscreen = d3d_fullscreen || foreground_window_covers_monitor();
    ForegroundGame {
        executable,
        fullscreen,
        d3d_fullscreen,
        busy,
        game_config_match: game_config,
    }
}

/// Set by the WinEvent callback when the foreground window changed.
static FOREGROUND_EVENT_PENDING: AtomicBool = AtomicBool::new(false);

/// WinEvent callback: only latches the pending flag. All Win32 work happens
/// on the polling thread (via [`poll_foreground`]), never inside the hook
/// callback, so the callback stays cheap and re-entrant.
#[cfg(windows)]
unsafe extern "system" fn foreground_event_callback(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    _hwnd: windows::Win32::Foundation::HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    FOREGROUND_EVENT_PENDING.store(true, Ordering::Relaxed);
}

/// Owns the dedicated `EVENT_SYSTEM_FOREGROUND` WinEvent pump thread and the
/// detection state. Installing and unhooking both run on the same dedicated
/// Win32 message-pump thread (safe `Send` without `unsafe impl Send`).
pub struct ForegroundGameMonitor {
    installed: std::sync::Arc<AtomicBool>,
    shutdown: std::sync::Arc<AtomicBool>,
    thread_id: std::sync::Arc<std::sync::atomic::AtomicU32>,
    thread: Option<std::thread::JoinHandle<()>>,
    state: GameModeStateMachine,
}

impl ForegroundGameMonitor {
    pub fn new(state: GameModeStateMachine) -> Self {
        Self {
            installed: std::sync::Arc::new(AtomicBool::new(false)),
            shutdown: std::sync::Arc::new(AtomicBool::new(false)),
            thread_id: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
            thread: None,
            state,
        }
    }

    /// Installs the foreground hook (`SetWinEventHook` with
    /// `EVENT_SYSTEM_FOREGROUND`, `WINEVENT_OUTOFCONTEXT`) on its own message-
    /// pump thread so `UnhookWinEvent` always runs on the installing thread.
    ///
    /// Behind `skip_if_dry_run` (`SetWinEventHook`): lab never installs a hook.
    pub fn install_foreground_hook(&mut self) {
        if self.installed.load(Ordering::Acquire) {
            return;
        }
        if zug_platform::skip_if_dry_run(
            "SetWinEventHook",
            "eventMin=EVENT_SYSTEM_FOREGROUND eventMax=EVENT_SYSTEM_FOREGROUND flags=WINEVENT_OUTOFCONTEXT",
        ) {
            return;
        }
        #[cfg(windows)]
        {
            use windows::Win32::{
                Foundation::HMODULE,
                System::Threading::GetCurrentThreadId,
                UI::{
                    Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
                    WindowsAndMessaging::{
                        DispatchMessageW, PeekMessageW, TranslateMessage, EVENT_SYSTEM_FOREGROUND,
                        MSG, PM_REMOVE, WINEVENT_OUTOFCONTEXT, WM_QUIT,
                    },
                },
            };
            self.shutdown.store(false, Ordering::Release);
            let shutdown = self.shutdown.clone();
            let installed = self.installed.clone();
            let thread_id = self.thread_id.clone();
            let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
            let handle = std::thread::spawn(move || {
                thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
                let hook: HWINEVENTHOOK = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        None::<HMODULE>,
                        Some(foreground_event_callback),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    )
                };
                if hook.0.is_null() {
                    let _ = ready_tx.send(false);
                    return;
                }
                installed.store(true, Ordering::Release);
                FOREGROUND_EVENT_PENDING.store(true, Ordering::Release);
                let _ = ready_tx.send(true);
                while !shutdown.load(Ordering::Acquire) {
                    let mut msg = MSG::default();
                    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                        if msg.message == WM_QUIT {
                            shutdown.store(true, Ordering::Release);
                            break;
                        }
                        unsafe {
                            let _ = TranslateMessage(&msg);
                            let _ = DispatchMessageW(&msg);
                        }
                    }
                    if !shutdown.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                // Always unhook on the exact installing thread even if dry-run
                // changed after installation.
                let unhooked = unsafe { UnhookWinEvent(hook) }.as_bool();
                if !unhooked {
                    eprintln!("zug: UnhookWinEvent failed for {hook:?}");
                }
                installed.store(false, Ordering::Release);
                thread_id.store(0, Ordering::Release);
            });
            let _ = ready_rx.recv();
            self.thread = Some(handle);
        }
    }

    /// Removes the hook (`UnhookWinEvent`) when one is installed.
    pub fn uninstall_foreground_hook(&mut self) {
        if self.thread.is_none() && !self.installed.load(Ordering::Acquire) {
            return;
        }
        let was_installed = self.installed.load(Ordering::Acquire);
        self.shutdown.store(true, Ordering::Release);
        #[cfg(windows)]
        {
            let tid = self.thread_id.load(Ordering::Acquire);
            if tid != 0 {
                use windows::Win32::Foundation::{LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
                let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if was_installed && zug_platform::dry_run_enabled() {
            let _ = zug_platform::skip_if_dry_run("UnhookWinEvent", "game-mode-thread=unhooked");
        }
    }

    /// Whether a foreground hook is currently installed.
    pub fn hook_installed(&self) -> bool {
        self.installed.load(Ordering::Acquire)
    }

    /// How many WinEvent hooks this monitor holds installed (0 or 1).
    pub fn hook_count(&self) -> usize {
        usize::from(self.hook_installed())
    }

    /// Whether a foreground-change event arrived since the last take.
    pub fn take_foreground_event(&self) -> bool {
        FOREGROUND_EVENT_PENDING.swap(false, Ordering::Relaxed)
    }

    /// Polls the foreground window and feeds the observation to the state
    /// machine. Cheap detection runs only here (on foreground change),
    /// never on a polling timer.
    pub fn poll(&mut self) {
        let foreground = poll_foreground();
        self.state.foreground_changed(&foreground);
    }

    pub fn state(&self) -> &GameModeStateMachine {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut GameModeStateMachine {
        &mut self.state
    }

    /// Whether the launcher should pause its hotkey right now.
    pub fn should_pause_hotkey(&self, launcher_hotkey: bool) -> bool {
        should_pause_hotkey(&self.state, launcher_hotkey)
    }
}

impl Drop for ForegroundGameMonitor {
    fn drop(&mut self) {
        self.uninstall_foreground_hook();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zug_platform::hotkey::{HotkeyOutcome, HotkeyStateMachine, KeyEvent};

    #[test]
    fn detection_and_overrides() {
        let mut state = GameModeStateMachine::default();
        let fg = ForegroundGame {
            executable: "game.exe".into(),
            d3d_fullscreen: true,
            ..Default::default()
        };
        state.foreground_changed(&fg);
        assert!(state.active());
        state.toggle();
        assert!(!state.active());
        state.manual_override = None;
        state.config.denylist.push("GAME.EXE".into());
        state.foreground_changed(&fg);
        assert!(!state.active());
        state.config.denylist.clear();
        let fg = ForegroundGame {
            executable: "game.exe".into(),
            game_config_match: true,
            ..Default::default()
        };
        state.foreground_changed(&fg);
        assert!(state.active());
        let fg = ForegroundGame {
            executable: "game.exe".into(),
            ..Default::default()
        };
        state.foreground_changed(&fg);
        assert!(!state.active());
        state.config.allowlist.push("game.exe".into());
        state.foreground_changed(&fg);
        assert!(state.active());
    }

    #[test]
    fn launcher_exemption_does_not_unpause_other_hotkeys() {
        let mut state = GameModeStateMachine::default();
        state.toggle();
        assert!(state.hotkey_paused(true));
        assert!(state.hotkey_paused(false));
        state.config.never_pause_launcher = true;
        assert!(!state.hotkey_paused(true));
        assert!(state.hotkey_paused(false));
        state.toggle();
        assert!(!state.hotkey_paused(false));
    }

    #[test]
    fn monitor_install_uninstall_are_dry_run_gated_and_lab_safe() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = captured.clone();
        zug_platform::register_dry_run_hook(move |entry| {
            if entry.api == "SetWinEventHook"
                || entry.api == "UnhookWinEvent"
                || entry.api == "SHQueryUserNotificationState"
                || entry.api == "RegOpenKeyExW"
                || entry.api == "GetForegroundWindow"
            {
                sink.lock().unwrap().push(entry.clone());
            }
        });
        let mut monitor = ForegroundGameMonitor::new(GameModeStateMachine::default());
        // Lab installs nothing: the dry-run gate records and returns.
        monitor.install_foreground_hook();
        assert_eq!(monitor.hook_count(), 0);
        assert!(!monitor.hook_installed());
        // Double install is still a no-op (no second dry-run entry).
        monitor.install_foreground_hook();
        // Polling in dry-run records the query/probe intents and yields no
        // game signal, so the state machine stays inactive.
        monitor.poll();
        assert!(!monitor.state().active());
        assert!(!monitor.should_pause_hotkey(true));
        // Uninstall with no real handle records nothing.
        monitor.uninstall_foreground_hook();
        let entries = captured.lock().unwrap();
        assert_eq!(
            entries
                .iter()
                .filter(|entry| entry.api == "SetWinEventHook")
                .count(),
            2,
            "both install attempts are recorded: {entries:?}"
        );
        assert!(entries
            .iter()
            .any(|entry| entry.api == "SHQueryUserNotificationState"));
        assert!(entries.iter().any(|entry| entry.api == "RegOpenKeyExW"));
        drop(entries);
        zug_platform::clear_dry_run_hooks();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn notification_state_mapping_covers_d3d_and_busy() {
        assert_eq!(notification_state_is_game(true, false), (true, false));
        assert_eq!(notification_state_is_game(false, true), (false, true));
        assert_eq!(notification_state_is_game(true, true), (true, true));
        assert_eq!(notification_state_is_game(false, false), (false, false));
        // Fullscreen alone is not busy; fullscreen + busy is the game case.
        let mut state = GameModeStateMachine::default();
        state.foreground_changed(&ForegroundGame {
            executable: "game.exe".into(),
            fullscreen: true,
            busy: true,
            ..Default::default()
        });
        assert!(state.active());
        state.foreground_changed(&ForegroundGame {
            executable: "game.exe".into(),
            fullscreen: true,
            busy: false,
            ..Default::default()
        });
        assert!(!state.active());
    }

    #[test]
    fn guard_pauses_only_triggered_hotkeys() {
        // Taps, chords, repeats, injected events and AltGr, fed as synthetic
        // KeyEvents into the shared hotkey state machine and then through
        // the game-mode guard. Space = 0x20, Left Alt = 0xA4, Ctrl = 0x11,
        // Right Alt = 0xA5 (AltGr when extended + Ctrl).
        let mut state = GameModeStateMachine::default();
        state.toggle();
        assert!(state.active());

        // Plain tap: Alt down, Space down → Triggered, paused by game mode.
        let mut machine = HotkeyStateMachine::launcher();
        let _ = machine.feed(KeyEvent::keydown(0xA4));
        let tap = machine.feed(KeyEvent::keydown(0x20));
        assert_eq!(tap, HotkeyOutcome::Triggered);
        assert!(state.guard_hotkey_outcome(tap, true));

        // Repeat: holding Space produces an OS repeat → suppressed before
        // the guard, so the guard sees nothing to pause.
        let repeat = machine.feed(KeyEvent::keydown(0x20));
        assert_eq!(repeat, HotkeyOutcome::RepeatSuppressed);
        assert!(!state.guard_hotkey_outcome(repeat, true));

        // Chord mismatch: Alt+Space with an extra Ctrl is a different
        // chord, never the launcher trigger.
        let mut machine = HotkeyStateMachine::launcher();
        let _ = machine.feed(KeyEvent::keydown(0xA4));
        let _ = machine.feed(KeyEvent::keydown(0x11));
        let chord = machine.feed(KeyEvent::keydown(0x20));
        assert_eq!(chord, HotkeyOutcome::ChordMismatch);
        assert!(!state.guard_hotkey_outcome(chord, true));

        // Injected event: the app's own SendInput can never fire the
        // launcher, game mode or not.
        let mut machine = HotkeyStateMachine::launcher();
        let _ = machine.feed(KeyEvent::keydown(0xA4));
        let injected = machine.feed(KeyEvent::keydown(0x20).injected());
        assert_eq!(injected, HotkeyOutcome::InjectedIgnored);
        assert!(!state.guard_hotkey_outcome(injected, true));

        // AltGr: right Alt (extended) + Ctrl + Space is AltGrSuppressed.
        let mut machine = HotkeyStateMachine::launcher();
        let _ = machine.feed(KeyEvent::keydown_extended(0xA5));
        let _ = machine.feed(KeyEvent::keydown(0x11));
        let alt_gr = machine.feed(KeyEvent::keydown(0x20));
        assert_eq!(alt_gr, HotkeyOutcome::AltGrSuppressed);
        assert!(!state.guard_hotkey_outcome(alt_gr, true));

        // Manual override off: even the launcher trigger flows.
        state.toggle();
        assert!(!state.active());
        assert!(!state.guard_hotkey_outcome(HotkeyOutcome::Triggered, true));
    }
}
