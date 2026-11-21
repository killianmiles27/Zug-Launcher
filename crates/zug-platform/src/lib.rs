//! `zug-platform` — thin safe wrappers over Win32 (hooks, clipboard, input, DWM).
//!
//! Two contracts live here today:
//!
//! 1. **Dry-run** (AGENTS.md §2.4 / LAB-09): every side effect added by later
//!    features asks [`skip_if_dry_run`] first and records its intent through
//!    [`DryRunLog`]. Lab mode (`ZUG_LAB` / `--lab`, LAB-01) is always dry-run.
//! 2. **Lab window safety** (LAB-01): lab windows are created with
//!    `WS_EX_NOACTIVATE`, shown without activation, and never registered as a
//!    hotkey owner or keyboard-hook owner. Those calls are *not* suppressed —
//!    they are the safety guarantee itself — so they are recorded through
//!    [`applied`] instead of the dry-run log.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

pub mod appearance;
pub mod autostart;
pub mod focus;
pub mod glass;
pub mod hotkey;
pub mod hud;
pub mod ime;
pub mod instance_lock;
pub mod monitor;
pub mod restore_focus;
pub mod tray;
pub mod watchdog;
pub mod window_lifecycle;

/// Test-only lock serializing updates of process-wide lab mode.
///
/// `lab_mode()` is process-wide, so tests that toggle it must take this
/// lock (see `hotkey::tests` and `tests` below).
#[cfg(test)]
pub(crate) static LAB_SWITCH: Mutex<()> = Mutex::new(());

/// Environment variable that forces dry-run mode (`ZUG_DRY_RUN=1`).
pub const DRY_RUN_ENV: &str = "ZUG_DRY_RUN";
/// Environment variable that starts a lab instance; lab is always dry-run.
pub const LAB_ENV: &str = "ZUG_LAB";

/// One intended side effect, recorded verbatim so lab scenarios can assert on
/// the exact Win32 call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideEffect {
    /// API or command, e.g. `SetWindowPos` or `taskkill`.
    pub api: String,
    /// Exact arguments/intent, in the shape the real call would use.
    pub detail: String,
}

impl SideEffect {
    pub fn new(api: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            api: api.into(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for SideEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.api, self.detail)
    }
}

/// Process-wide lab-mode switch.
///
/// `ZUG_LAB` in the environment is the documented trigger (AGENTS.md §4), but
/// `zug.exe --lab <name>` also has to turn lab mode on before the environment
/// is consulted by early platform code. The binary calls [`set_lab_mode`] as
/// soon as it has parsed `--lab`.
static LAB_MODE: AtomicBool = AtomicBool::new(false);

/// Marks this process as a lab instance (idempotent).
pub fn set_lab_mode(enabled: bool) {
    LAB_MODE.store(enabled, Ordering::Relaxed);
}

/// Whether this process is a lab instance (flag set, or `ZUG_LAB` present).
pub fn lab_mode() -> bool {
    LAB_MODE.load(Ordering::Relaxed)
        || std::env::var_os(LAB_ENV).is_some_and(|value| !value.is_empty())
}

/// Whether side effects must be logged instead of executed.
///
/// `ZUG_DRY_RUN=1` always wins, and lab mode is always dry-run.
pub fn dry_run_enabled() -> bool {
    let dry_run = std::env::var(DRY_RUN_ENV).ok();
    dry_run_from_env(dry_run.as_deref(), lab_mode())
}

/// Pure form of [`dry_run_enabled`], so the rule can be unit-tested without
/// mutating process-wide environment variables.
pub fn dry_run_from_env(dry_run: Option<&str>, lab: bool) -> bool {
    lab || dry_run.is_some_and(|value| {
        value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("yes")
    })
}

/// Thread-safe in-memory log of side effects that were suppressed.
///
/// In a real lab run this is the buffer `zugctl log --since` reads; in tests it
/// is the assertion surface for dry-run behaviour.
#[derive(Debug, Default)]
pub struct DryRunLog {
    entries: Mutex<Vec<SideEffect>>,
}

impl DryRunLog {
    pub const fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }

    /// Appends one suppressed side effect and notifies dry-run subscribers.
    pub fn record(&self, effect: SideEffect) {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .push(effect.clone());
        notify_dry_run_hooks(&effect);
    }

    /// Convenience form of [`DryRunLog::record`].
    pub fn record_intent(&self, api: impl Into<String>, detail: impl Into<String>) {
        self.record(SideEffect::new(api, detail));
    }

    /// Snapshot of everything recorded so far, in order.
    pub fn entries(&self) -> Vec<SideEffect> {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .clone()
    }

    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .is_empty()
    }

    /// Removes and returns all entries (used at the start of a lab step).
    pub fn take(&self) -> Vec<SideEffect> {
        std::mem::take(&mut *self.entries.lock().expect("dry-run log mutex poisoned"))
    }

    pub fn clear(&self) {
        self.entries
            .lock()
            .expect("dry-run log mutex poisoned")
            .clear();
    }
}

/// The process-wide dry-run log.
pub fn log() -> &'static DryRunLog {
    static LOG: OnceLock<DryRunLog> = OnceLock::new();
    LOG.get_or_init(DryRunLog::new)
}

/// Records `api`/`detail` when dry-running and tells the caller to skip the
/// real call. When not dry-running it returns `false` and records nothing.
pub fn skip_if_dry_run(api: impl Into<String>, detail: impl Into<String>) -> bool {
    if dry_run_enabled() {
        log().record_intent(api, detail);
        true
    } else {
        false
    }
}

/// A dry-run subscriber: invoked once per entry recorded through [`log`].
///
/// `zug-lab` registers one so `lab.log` receives dry-run lines as they happen
/// (the file remains the assertion surface; [`LabLog::drain_platform_logs`]
/// in `zug-lab` also drains the buffer). Hooks run synchronously on the
/// recording thread after the entry is stored. A hook may read a snapshot via
/// [`DryRunLog::entries`]; it must not call wrappers or mutate the log.
pub type DryRunHook = std::sync::Arc<dyn Fn(&SideEffect) + Send + Sync>;

static DRY_RUN_HOOKS: Mutex<Vec<DryRunHook>> = Mutex::new(Vec::new());

/// Registers a dry-run subscriber; returns how many hooks are now registered.
pub fn register_dry_run_hook<I>(hook: I) -> usize
where
    I: Fn(&SideEffect) + Send + Sync + 'static,
{
    let mut hooks = DRY_RUN_HOOKS.lock().expect("dry-run hooks mutex poisoned");
    hooks.push(std::sync::Arc::new(hook));
    hooks.len()
}

/// Removes every registered dry-run subscriber (test hygiene).
pub fn clear_dry_run_hooks() {
    DRY_RUN_HOOKS
        .lock()
        .expect("dry-run hooks mutex poisoned")
        .clear();
}

/// How many dry-run subscribers are registered.
pub fn dry_run_hook_count() -> usize {
    DRY_RUN_HOOKS
        .lock()
        .expect("dry-run hooks mutex poisoned")
        .len()
}

fn notify_dry_run_hooks(effect: &SideEffect) {
    let hooks: Vec<DryRunHook> = DRY_RUN_HOOKS
        .lock()
        .expect("dry-run hooks mutex poisoned")
        .clone();
    for hook in &hooks {
        hook(effect);
    }
}

/// Launches an executable or document through ShellExecuteW.
pub fn run_system_command(file: &str, parameters: &str) -> std::io::Result<()> {
    if file.contains('\0') || parameters.contains('\0') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "NUL in command",
        ));
    }
    if skip_if_dry_run("ShellExecuteW", format!("hwnd=NULL operation=open file={file:?} parameters={parameters:?} directory=NULL show=SW_SHOWNORMAL")) { return Ok(()); }
    #[cfg(windows)]
    {
        use windows::{
            core::{w, PCWSTR},
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        };
        let file: Vec<u16> = file.encode_utf16().chain(Some(0)).collect();
        let params: Vec<u16> = parameters.encode_utf16().chain(Some(0)).collect();
        // SAFETY: both strings are terminated and remain alive during the call.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(file.as_ptr()),
                PCWSTR(params.as_ptr()),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (result.0 as isize) <= 32 {
            return Err(std::io::Error::other(format!(
                "ShellExecuteW failed: {}",
                result.0 as isize
            )));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(unsupported())
    }
}

/// Moves and resizes a window, without changing its z-order or activation.
pub fn move_window(hwnd: isize, x: i32, y: i32, width: i32, height: i32) -> std::io::Result<()> {
    if skip_if_dry_run("SetWindowPos", format!("hwnd=0x{hwnd:X} insert_after=NULL x={x} y={y} cx={width} cy={height} flags=SWP_NOZORDER|SWP_NOACTIVATE")) { return Ok(()); }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER},
        };
        // SAFETY: Win32 validates the supplied window handle.
        unsafe {
            SetWindowPos(
                HWND(hwnd as *mut _),
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(std::io::Error::other)
    }
    #[cfg(not(windows))]
    {
        Err(unsupported())
    }
}

/// One virtual-key input event for SendInput.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyInput {
    pub virtual_key: u16,
    pub key_up: bool,
}

/// Injects keyboard events in order, or records every event in dry-run mode.
pub fn inject_input(inputs: &[KeyInput]) -> std::io::Result<()> {
    let detail = format!(
        "inputs={inputs:?} count={} cbSize={}",
        inputs.len(),
        input_size()
    );
    if skip_if_dry_run("SendInput", detail) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
            KEYEVENTF_KEYUP, VIRTUAL_KEY,
        };
        let native: Vec<INPUT> = inputs
            .iter()
            .map(|key| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(key.virtual_key),
                        dwFlags: if key.key_up {
                            KEYEVENTF_KEYUP
                        } else {
                            KEYBD_EVENT_FLAGS(0)
                        },
                        ..Default::default()
                    },
                },
            })
            .collect();
        if native.is_empty() {
            return Ok(());
        }
        // SAFETY: native contains initialized INPUT records and the size matches their type.
        let sent = unsafe { SendInput(&native, input_size() as i32) };
        if sent as usize != native.len() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(unsupported())
    }
}

#[cfg(windows)]
fn input_size() -> usize {
    std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::INPUT>()
}
#[cfg(not(windows))]
fn input_size() -> usize {
    0
}

/// Injects one virtual-key press or release.
pub fn inject_key(virtual_key: u16, key_up: bool) -> std::io::Result<()> {
    inject_input(&[KeyInput {
        virtual_key,
        key_up,
    }])
}

/// Writes raw registry bytes under HKCU\Software\ZugLab only.
pub fn write_registry_hkcu(
    subkey: &str,
    value_name: &str,
    value_type: u32,
    data: &[u8],
) -> std::io::Result<()> {
    let mut parts = subkey.split('\\');
    let valid = parts
        .next()
        .is_some_and(|p| p.eq_ignore_ascii_case("Software"))
        && parts
            .next()
            .is_some_and(|p| p.eq_ignore_ascii_case("ZugLab"))
        && parts.all(|p| !p.is_empty() && p != "." && p != "..");
    if !valid || subkey.contains('\0') || value_name.contains('\0') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "registry path must be under HKCU\\Software\\ZugLab",
        ));
    }
    if skip_if_dry_run("RegCreateKeyW", format!("hKey=HKEY_CURRENT_USER subKey={subkey:?}; RegSetValueExW valueName={value_name:?} type={value_type} data={data:?}")) { return Ok(()); }
    #[cfg(windows)]
    {
        use windows::{
            core::PCWSTR,
            Win32::System::Registry::{
                RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_VALUE_TYPE,
            },
        };
        let path: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
        let name: Vec<u16> = value_name.encode_utf16().chain(Some(0)).collect();
        let mut key = HKEY::default();
        // SAFETY: the strings are terminated and key points to valid output storage.
        unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), &mut key) }
            .ok()
            .map_err(std::io::Error::other)?;
        // SAFETY: key is open, name is terminated, and data is valid for the call.
        let result = unsafe {
            RegSetValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                REG_VALUE_TYPE(value_type),
                Some(data),
            )
        };
        // SAFETY: key was returned by RegCreateKeyW and is closed exactly once.
        unsafe {
            let _ = RegCloseKey(key);
        }
        result.ok().map_err(std::io::Error::other)
    }
    #[cfg(not(windows))]
    {
        Err(unsupported())
    }
}

/// Terminates a process using the minimum access right.
pub fn kill_process(pid: u32, exit_code: u32) -> std::io::Result<()> {
    if skip_if_dry_run("OpenProcess", format!("access=PROCESS_TERMINATE inherit=false pid={pid}; TerminateProcess exitCode={exit_code}; CloseHandle")) { return Ok(()); }
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE},
        };
        // SAFETY: Win32 validates the process ID and returns an owned handle.
        let handle =
            unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }.map_err(std::io::Error::other)?;
        // SAFETY: handle is a valid process handle until closed below.
        let result = unsafe { TerminateProcess(handle, exit_code) };
        // SAFETY: handle was returned by OpenProcess and is closed once.
        unsafe {
            let _ = CloseHandle(handle);
        }
        result.map_err(std::io::Error::other)
    }
    #[cfg(not(windows))]
    {
        Err(unsupported())
    }
}

#[cfg(not(windows))]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows only")
}

/// Side effects that are *executed* (never suppressed) but still recorded, so
/// lab evidence can prove what actually happened to the window.
#[derive(Debug, Default)]
pub struct AppliedLog {
    entries: Mutex<Vec<SideEffect>>,
}

impl AppliedLog {
    pub const fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }

    pub fn record(&self, api: impl Into<String>, detail: impl Into<String>) {
        self.entries
            .lock()
            .expect("applied log mutex poisoned")
            .push(SideEffect::new(api, detail));
    }

    pub fn entries(&self) -> Vec<SideEffect> {
        self.entries
            .lock()
            .expect("applied log mutex poisoned")
            .clone()
    }

    pub fn take(&self) -> Vec<SideEffect> {
        std::mem::take(&mut *self.entries.lock().expect("applied log mutex poisoned"))
    }

    pub fn is_empty(&self) -> bool {
        self.entries
            .lock()
            .expect("applied log mutex poisoned")
            .is_empty()
    }
}

/// The process-wide log of executed (non-dry-run) platform actions.
pub fn applied() -> &'static AppliedLog {
    static LOG: OnceLock<AppliedLog> = OnceLock::new();
    LOG.get_or_init(AppliedLog::new)
}

/// Lab instances never own a global hotkey (AGENTS.md §2.2).
pub fn hotkeys_allowed() -> bool {
    !lab_mode()
}

/// Lab instances never install a keyboard hook (AGENTS.md §2.2).
pub fn keyboard_hooks_allowed() -> bool {
    !lab_mode()
}

/// What a lab window asked for, and what it got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoActivateOutcome {
    /// Window handle (as `HWND as isize`, so it is `Send`/`Debug` everywhere).
    pub hwnd: isize,
    /// Extended style before the change.
    pub previous_ex_style: i64,
    /// Extended style after the change.
    pub ex_style: i64,
}

impl NoActivateOutcome {
    /// Whether `WS_EX_NOACTIVATE` is set on the window afterwards.
    pub fn is_no_activate(&self) -> bool {
        self.ex_style & windows_ext::WS_EX_NOACTIVATE == windows_ext::WS_EX_NOACTIVATE
    }
}

/// The Win32 part of the crate. Split into a module so the non-Windows build of
/// the workspace (docs tooling, `cargo check --target` experiments) still links.
#[cfg(windows)]
pub use win::{
    apply_no_activate, client_rect, foreground_window, frame_delta, is_screenshot_overlay_window,
    is_visible, place_no_activate, process_windows, restore_foreground, show_no_activate,
    window_ex_style, window_rect, window_title, WindowRect,
};

/// Constants mirrored from `windows::Win32::UI::WindowsAndMessaging`, kept
/// available on every host so tests can assert on the bit patterns.
pub mod windows_ext {
    /// `WS_EX_NOACTIVATE`: the window never becomes the foreground window.
    pub const WS_EX_NOACTIVATE: i64 = 0x0800_0000;
}

#[cfg(windows)]
mod win {
    use super::{applied, windows_ext::WS_EX_NOACTIVATE, NoActivateOutcome};
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
        GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
    };

    /// Desktop rectangle of a window, in physical pixels.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct WindowRect {
        pub left: i32,
        pub top: i32,
        pub width: i32,
        pub height: i32,
    }

    fn hwnd_of(raw: isize) -> HWND {
        HWND(raw as *mut core::ffi::c_void)
    }

    fn as_isize(raw: HWND) -> isize {
        raw.0 as isize
    }

    /// Collector handed to `EnumWindows` through `lParam`.
    struct Collect {
        pid: u32,
        windows: Vec<isize>,
    }

    /// `EnumWindows` callback: keeps every top-level window owned by `pid`.
    extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        // SAFETY: `lparam` points at the `Collect` owned by `process_windows`
        // for the duration of the `EnumWindows` call.
        let collector = unsafe { &mut *(lparam.0 as *mut Collect) };
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner as *mut u32)) };
        if owner == collector.pid {
            collector.windows.push(as_isize(hwnd));
        }
        true.into()
    }

    /// Every top-level window owned by `pid`, in z-order.
    pub fn process_windows(pid: u32) -> Vec<isize> {
        let mut collector = Collect {
            pid,
            windows: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(collect_window),
                LPARAM(&mut collector as *mut Collect as isize),
            );
        }
        collector.windows
    }

    /// The current foreground window, or `None` when nothing has focus.
    pub fn foreground_window() -> Option<isize> {
        let hwnd = unsafe { GetForegroundWindow() };
        (hwnd.0 as isize != 0).then(|| as_isize(hwnd))
    }

    /// Returns `true` when `hwnd` belongs to Windows Snipping Tool / Screen
    /// Clipping overlay (`Win+Shift+S`) so the launcher stays visible while
    /// the user takes a screenshot of it.
    pub fn is_screenshot_overlay_window(hwnd: isize) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowTextW};
        let handle = hwnd_of(hwnd);
        let mut class_buf = [0u16; 128];
        let class_len = unsafe { GetClassNameW(handle, &mut class_buf) };
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };
        let mut title_buf = [0u16; 128];
        let title_len = unsafe { GetWindowTextW(handle, &mut title_buf) };
        let title = if title_len > 0 {
            String::from_utf16_lossy(&title_buf[..title_len as usize])
        } else {
            String::new()
        };
        let title_lc = title.to_ascii_lowercase();
        title_lc.contains("snipping tool")
            || title_lc.contains("screen snipping")
            || title_lc.contains("screen sketch")
            || (class_name == "Windows.UI.Core.CoreWindow"
                && (title_lc.is_empty()
                    || title_lc.contains("snip")
                    || title_lc.contains("screen")))
    }

    /// Restores `hwnd` as the foreground window (used after a lab window opened).
    pub fn restore_foreground(hwnd: isize) -> bool {
        unsafe { SetForegroundWindow(hwnd_of(hwnd)).as_bool() }
    }

    /// Reads `GWL_EXSTYLE`.
    pub fn window_ex_style(hwnd: isize) -> i64 {
        unsafe { GetWindowLongPtrW(hwnd_of(hwnd), GWL_EXSTYLE) as i64 }
    }

    /// Whether the window is currently visible.
    pub fn is_visible(hwnd: isize) -> bool {
        unsafe { IsWindowVisible(hwnd_of(hwnd)).as_bool() }
    }

    /// Desktop bounds in physical pixels, or `None` if the handle is stale.
    pub fn window_rect(hwnd: isize) -> Option<WindowRect> {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd_of(hwnd), &mut rect) }.ok()?;
        Some(WindowRect {
            left: rect.left,
            top: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
    }

    /// How much bigger the window is than its client area, in physical pixels
    /// `(width, height)`. GPUI lays out and renders the client area, so lab mode
    /// sizes the frame out of the token geometry before placing the window.
    pub fn frame_delta(hwnd: isize) -> Option<(i32, i32)> {
        let outer = window_rect(hwnd)?;
        let (client_width, client_height) = client_rect(hwnd)?;
        Some((outer.width - client_width, outer.height - client_height))
    }

    /// Client area size in physical pixels (excludes any native frame).
    pub fn client_rect(hwnd: isize) -> Option<(i32, i32)> {
        let mut rect = RECT::default();
        unsafe { GetClientRect(hwnd_of(hwnd), &mut rect) }.ok()?;
        Some((rect.right - rect.left, rect.bottom - rect.top))
    }

    /// Adds `WS_EX_NOACTIVATE` to the window and records the exact call.
    ///
    /// Executed for real even in dry-run: this is the lab guarantee that the
    /// window never takes focus, not an automation side effect.
    pub fn apply_no_activate(hwnd: isize) -> NoActivateOutcome {
        let previous = window_ex_style(hwnd);
        let wanted = previous | WS_EX_NOACTIVATE;
        let mut actual = previous;
        if wanted != previous {
            unsafe { SetWindowLongPtrW(hwnd_of(hwnd), GWL_EXSTYLE, wanted as isize) };
            actual = window_ex_style(hwnd);
        }
        applied().record(
            "SetWindowLongPtrW",
            format!(
                "hwnd=0x{hwnd:X} index=GWL_EXSTYLE value=0x{actual:X} \
                 (WS_EX_NOACTIVATE, was 0x{previous:X})"
            ),
        );
        NoActivateOutcome {
            hwnd,
            previous_ex_style: previous,
            ex_style: actual,
        }
    }

    /// Shows an existing (still hidden) window without activating it and without
    /// moving or resizing it. Used by lab mode, where `show: false` keeps GPUI
    /// from activating the window during creation.
    pub fn show_no_activate(hwnd: isize) {
        let _ = unsafe { ShowWindow(hwnd_of(hwnd), SW_SHOWNOACTIVATE) };
        unsafe {
            let _ = SetWindowPos(
                hwnd_of(hwnd),
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        applied().record(
            "ShowWindow",
            format!(
                "hwnd=0x{hwnd:X} cmd=SW_SHOWNOACTIVATE; SetWindowPos SWP_SHOWWINDOW|SWP_NOACTIVATE"
            ),
        );
    }

    /// Moves, sizes and shows a hidden window without activating it.
    ///
    /// Lab mode creates the window with `show: false` (so GPUI never activates
    /// it), which also skips GPUI's own placement call. This applies the
    /// requested token geometry exactly, in physical pixels, with
    /// `SWP_NOACTIVATE`.
    pub fn place_no_activate(hwnd: isize, x: i32, y: i32, width: i32, height: i32) {
        unsafe {
            let _ = SetWindowPos(
                hwnd_of(hwnd),
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        applied().record(
            "SetWindowPos",
            format!(
                "hwnd=0x{hwnd:X} x={x} y={y} cx={width} cy={height} \
                 flags=SWP_NOZORDER|SWP_NOACTIVATE|SWP_SHOWWINDOW"
            ),
        );
    }

    /// Window text (`GetWindowTextW`), or `None` when the window has no title.
    pub fn window_title(hwnd: isize) -> Option<String> {
        let mut buffer = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd_of(hwnd), &mut buffer) };
        if len <= 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_env_rules() {
        assert!(!dry_run_from_env(None, false));
        assert!(!dry_run_from_env(Some("0"), false));
        assert!(!dry_run_from_env(Some("no"), false));
        assert!(dry_run_from_env(Some("1"), false));
        assert!(dry_run_from_env(Some("true"), false));
        assert!(dry_run_from_env(Some("YES"), false));
        assert!(dry_run_from_env(None, true), "lab is always dry-run");
        assert!(
            dry_run_from_env(Some("0"), true),
            "lab overrides ZUG_DRY_RUN"
        );
    }

    #[test]
    fn log_records_in_order_and_can_be_taken() {
        let log = DryRunLog::new();
        assert!(log.is_empty());
        log.record_intent("SetWindowPos", "hwnd=0x1 x=10 y=20");
        log.record(SideEffect::new("SendInput", "VK_HDR down"));
        assert_eq!(log.len(), 2);
        assert_eq!(
            log.entries(),
            vec![
                SideEffect::new("SetWindowPos", "hwnd=0x1 x=10 y=20"),
                SideEffect::new("SendInput", "VK_HDR down"),
            ]
        );

        let taken = log.take();
        assert_eq!(taken.len(), 2);
        assert!(log.is_empty(), "take drains the log");

        log.record_intent("taskkill", "/IM notepad.exe");
        log.clear();
        assert!(log.is_empty(), "clear drains the log");
    }

    #[test]
    fn side_effect_display_is_the_assertion_line() {
        let effect = SideEffect::new("SetWindowPos", "hwnd=0x1 show=1");
        assert_eq!(effect.to_string(), "SetWindowPos hwnd=0x1 show=1");
    }

    #[test]
    fn process_log_is_shared() {
        let _guard = LAB_SWITCH.lock().expect("lab switch mutex");
        log().clear();
        log().record_intent("MoveWindow", "hwnd=0x2 x=0 y=0");
        assert_eq!(log().len(), 1);
        log().clear();
        assert!(log().is_empty());
    }

    #[test]
    fn applied_log_is_separate_from_the_dry_run_log() {
        let _guard = LAB_SWITCH.lock().expect("lab switch mutex");
        applied().take();
        log().clear();
        applied().record("SetWindowLongPtrW", "hwnd=0x1 value=0x08000000");
        assert!(!applied().is_empty());
        assert!(log().is_empty(), "executed actions are not dry-run entries");
        assert_eq!(applied().take().len(), 1);
    }

    // `lab_mode()` is process-wide, so the tests that toggle it run one at a
    // time instead of racing each other (see `crate::LAB_SWITCH`).

    #[test]
    fn lab_mode_is_dry_run_and_refuses_hotkeys_and_hooks() {
        let _guard = LAB_SWITCH.lock().expect("lab switch mutex");

        // Not a lab instance in this test binary.
        set_lab_mode(false);
        if std::env::var_os(LAB_ENV).is_none() {
            assert!(hotkeys_allowed());
            assert!(keyboard_hooks_allowed());
            assert!(!lab_mode());
        }

        set_lab_mode(true);
        assert!(lab_mode());
        assert!(!hotkeys_allowed(), "lab never owns a global hotkey");
        assert!(!keyboard_hooks_allowed(), "lab never owns a keyboard hook");
        assert!(dry_run_enabled(), "lab is always dry-run");

        // ...which is exactly the condition `skip_if_dry_run` reacts to.
        log().clear();
        assert!(skip_if_dry_run("RegisterHotKey", "id=1 VK_SPACE"));
        assert_eq!(log().len(), 1);
        log().clear();

        set_lab_mode(false);
    }

    #[test]
    fn wrappers_log_exact_calls_and_reject_outside_registry_paths() {
        let _guard = LAB_SWITCH.lock().expect("lab switch mutex");
        set_lab_mode(true);
        let captured = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = captured.clone();
        register_dry_run_hook(move |entry| {
            if entry.detail.contains("lab-test.exe")
                || entry.detail.contains("hwnd=0x123 ")
                || entry.detail.contains("virtual_key: 65")
                || entry.detail.contains("virtual_key: 66")
                || entry.detail.contains("ZugLab\\\\Tests")
                || entry.detail.contains("pid=12345;")
            {
                sink.lock().unwrap().push(entry.clone());
            }
        });
        run_system_command("lab-test.exe", "--example 2").unwrap();
        move_window(0x123, -10, 20, 300, 400).unwrap();
        inject_input(&[
            KeyInput {
                virtual_key: 65,
                key_up: false,
            },
            KeyInput {
                virtual_key: 65,
                key_up: true,
            },
        ])
        .unwrap();
        inject_key(66, true).unwrap();
        write_registry_hkcu(r"Software\ZugLab\Tests", "Example", 4, &[1, 0, 0, 0]).unwrap();
        kill_process(12345, 7).unwrap();
        for path in [
            r"Software\ZugLabEvil",
            r"Software\Other",
            r"Software\ZugLab\..\Other",
            r"HKCU\Software\ZugLab",
            r"Software\ZugLab\\Other",
            "Software\\ZugLab\0bad",
        ] {
            assert_eq!(
                write_registry_hkcu(path, "x", 1, &[]).unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput,
                "{path:?}"
            );
        }
        assert!(run_system_command("bad\0file", "").is_err());
        assert!(write_registry_hkcu(r"Software\ZugLab", "bad\0name", 1, &[]).is_err());
        let entries = captured.lock().unwrap();
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[0], SideEffect::new("ShellExecuteW", "hwnd=NULL operation=open file=\"lab-test.exe\" parameters=\"--example 2\" directory=NULL show=SW_SHOWNORMAL"));
        assert_eq!(entries[1], SideEffect::new("SetWindowPos", "hwnd=0x123 insert_after=NULL x=-10 y=20 cx=300 cy=400 flags=SWP_NOZORDER|SWP_NOACTIVATE"));
        assert_eq!(entries[2], SideEffect::new("SendInput", format!("inputs=[KeyInput {{ virtual_key: 65, key_up: false }}, KeyInput {{ virtual_key: 65, key_up: true }}] count=2 cbSize={}", input_size())));
        assert_eq!(
            entries[3],
            SideEffect::new(
                "SendInput",
                format!(
                    "inputs=[KeyInput {{ virtual_key: 66, key_up: true }}] count=1 cbSize={}",
                    input_size()
                )
            )
        );
        assert_eq!(entries[4], SideEffect::new("RegCreateKeyW", "hKey=HKEY_CURRENT_USER subKey=\"Software\\\\ZugLab\\\\Tests\"; RegSetValueExW valueName=\"Example\" type=4 data=[1, 0, 0, 0]"));
        assert_eq!(entries[5], SideEffect::new("OpenProcess", "access=PROCESS_TERMINATE inherit=false pid=12345; TerminateProcess exitCode=7; CloseHandle"));
        drop(entries);
        clear_dry_run_hooks();
        set_lab_mode(false);
    }

    #[test]
    fn no_activate_outcome_reports_the_extended_style() {
        let plain = NoActivateOutcome {
            hwnd: 0x1,
            previous_ex_style: 0x0000_0100,
            ex_style: 0x0000_0100,
        };
        assert!(!plain.is_no_activate());

        let applied = NoActivateOutcome {
            hwnd: 0x1,
            previous_ex_style: 0x0000_0100,
            ex_style: 0x0000_0100 | windows_ext::WS_EX_NOACTIVATE,
        };
        assert!(applied.is_no_activate());
        assert_eq!(windows_ext::WS_EX_NOACTIVATE, 0x0800_0000);
    }
}
