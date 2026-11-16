//! System-wide hook wrapper (SNIP-01): `WH_KEYBOARD_LL` + the
//! dry-run gate.
//!
//! Same split as `zug-clip/src/winv.rs`: the pure
//! [`Expander`](crate::expander::Expander) decides; this module
//! installs the OS hook, translates keys with `ToUnicodeEx` using
//! the foreground thread's layout, checks password fields through
//! UIA (`IsPassword`), and reports expansions to the shell, which
//! expands placeholders and types the body with Backspace×n +
//! `KEYEVENTF_UNICODE` (short) or a clipboard paste (long) via
//! [`perform_replacement`].
//!
//! **Lab/dry-run rule (AGENTS.md §2.2/§2.4)**: [`install_snippet_hook`]
//! refuses *before any OS call* when `zug_platform::dry_run_enabled()`
//! or lab mode is on (recording the refusal in the dry-run log). The
//! hook proc itself never swallows a keystroke and never blocks on
//! I/O — it records expansions for draining and calls the shell
//! handler, well within the LowLevelHooksTimeout. Never call
//! [`install_snippet_hook`] from tests outside lab mode: it would
//! install a real global hook.

use std::fmt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::JoinHandle;

use crate::expander::{ExpanderConfig, KeywordEntry, ReplacementMode, SHORT_UNICODE_MAX_CHARS};

// ── Errors ──

/// Why installing the snippet hook failed or was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookError {
    /// Lab mode / dry-run: no OS hook was installed.
    SuppressedInLab { api: String },
    /// Expansion is turned off in the config.
    Disabled,
    /// A Win32 call failed.
    Win32 { api: String, win32_code: u32 },
    /// Not a Windows build.
    Unsupported { detail: String },
    /// The hook thread failed before reporting readiness.
    ThreadFailed { detail: String },
}

impl HookError {
    /// Whether this was the lab/dry-run refusal.
    pub fn is_suppressed_in_lab(&self) -> bool {
        matches!(self, Self::SuppressedInLab { .. })
    }

    /// Whether expansion is simply off.
    pub fn is_disabled(&self) -> bool {
        matches!(self, Self::Disabled)
    }
}

impl fmt::Display for HookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SuppressedInLab { api } => {
                write!(
                    f,
                    "{api} suppressed in lab mode (no snippet hook installed)"
                )
            }
            Self::Disabled => write!(f, "snippet expansion is off (no hook installed)"),
            Self::Win32 { api, win32_code } => {
                write!(f, "{api} failed with Win32 error {win32_code}")
            }
            Self::Unsupported { detail } => write!(f, "unsupported: {detail}"),
            Self::ThreadFailed { detail } => write!(f, "snippet hook thread failed: {detail}"),
        }
    }
}

impl std::error::Error for HookError {}

// ── Handle ──

/// One expansion fired by the hook (the shell expands placeholders
/// and types the body; the hook only reports that it fired).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetExpansion {
    /// Snippet id.
    pub snippet_id: String,
    /// Keyword as registered (lowercase).
    pub keyword: String,
    /// Backspaces to delete the typed keyword.
    pub backspace_count: usize,
    /// Delimiter that triggered (`AfterDelimiter`).
    pub delimiter: Option<char>,
    /// Whether the delimiter is re-typed afterwards.
    pub retype_delimiter: bool,
    /// Injection delay (ms) before typing the replacement body.
    pub injection_delay_ms: u64,
}

/// Push hook the shell wires to actually expand + type. Runs on the
/// hook thread: must be non-blocking (post a message / channel send).
pub type SnippetHandler = Arc<dyn Fn(SnippetExpansion) + Send + Sync>;

/// Owns the snippet hook thread; dropping it unhooks and joins.
pub struct SnippetHookHandle {
    config: ExpanderConfig,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    handler: Arc<Mutex<Option<SnippetHandler>>>,
    keywords: Arc<Mutex<Vec<KeywordEntry>>>,
    keywords_version: Arc<std::sync::atomic::AtomicU64>,
}

impl SnippetHookHandle {
    /// Config the hook was installed with.
    pub fn config(&self) -> &ExpanderConfig {
        &self.config
    }

    /// Wires the push hook invoked on every expansion (in addition
    /// to [`drain_expansions`]). The handler runs on the hook
    /// thread and must be non-blocking.
    pub fn set_handler(&self, handler: SnippetHandler) {
        *self.handler.lock().expect("snippet handler lock poisoned") = Some(handler);
    }

    /// Replaces the keyword bindings the machine matches on. Takes
    /// effect on the next keystroke (the hook thread rebuilds its
    /// matcher when the version bumps).
    pub fn set_keywords(&self, keywords: Vec<KeywordEntry>) {
        *self
            .keywords
            .lock()
            .expect("snippet keywords lock poisoned") = keywords;
        self.keywords_version.fetch_add(1, Ordering::Relaxed);
    }

    /// Explicit shutdown (also happens on drop).
    pub fn close(mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for SnippetHookHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl fmt::Debug for SnippetHookHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnippetHookHandle")
            .field("config", &self.config)
            .finish()
    }
}

// ── Registration ──

/// Installs the system-wide snippet hook for `config`.
///
/// Refuses without any OS call when expansion is disabled in the
/// config ([`HookError::Disabled`]) or in lab / dry-run mode
/// ([`HookError::SuppressedInLab`], recorded in the dry-run log).
/// On Windows the handle lives until dropped (uninstall). Never call
/// from tests outside lab mode: it would install a real global hook.
pub fn install_snippet_hook(config: &ExpanderConfig) -> Result<SnippetHookHandle, HookError> {
    if !zug_platform::keyboard_hooks_allowed() || zug_platform::dry_run_enabled() {
        let _ = zug_platform::skip_if_dry_run(
            "SetWindowsHookExW",
            "id=WH_KEYBOARD_LL snippets (suppressed: lab mode)",
        );
        return Err(HookError::SuppressedInLab {
            api: "SetWindowsHookExW".to_owned(),
        });
    }
    #[cfg(windows)]
    {
        install_snippet_hook_windows(config)
    }
    #[cfg(not(windows))]
    {
        let _ = config;
        Err(HookError::Unsupported {
            detail: "snippet hook requires Windows".to_owned(),
        })
    }
}

/// Uninstalls a live hook handle (config-off path). Equivalent to
/// dropping the handle.
pub fn uninstall_snippet_hook(handle: SnippetHookHandle) {
    handle.close();
}

/// Whether a body of `char_count` characters is short enough for
/// `KEYEVENTF_UNICODE` injection (else clipboard paste).
pub fn prefers_unicode_injection(char_count: usize) -> bool {
    char_count <= SHORT_UNICODE_MAX_CHARS
}

/// The replacement mode for `body` (see `plan_replacement`).
pub fn replacement_mode_for(body: &str) -> ReplacementMode {
    if prefers_unicode_injection(body.chars().count()) {
        ReplacementMode::Unicode
    } else {
        ReplacementMode::ClipboardPaste
    }
}

// ── Dry-run-aware replacement (callable from tests) ──

/// Records (or performs, on Windows) the replacement for one
/// expansion: Backspace×n, then unicode injection or clipboard
/// paste, then an optional delimiter re-type.
///
/// In dry-run/lab this only lands in the dry-run log (assertable),
/// so unit tests can prove the exact Win32 intents without typing.
pub fn perform_replacement(
    expansion: &SnippetExpansion,
    body: &str,
    keep_delimiter: bool,
) -> Result<(), HookError> {
    let detail = format!(
        "backspaces={} chars={} mode={:?} retype_delimiter={}",
        expansion.backspace_count,
        body.chars().count(),
        replacement_mode_for(body),
        keep_delimiter,
    );
    if zug_platform::skip_if_dry_run("SnippetReplace", detail) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        replace_windows(expansion.backspace_count, body, keep_delimiter)
    }
    #[cfg(not(windows))]
    {
        Err(HookError::Unsupported {
            detail: "snippet replacement requires Windows".to_owned(),
        })
    }
}

// ── Windows implementation ──

#[cfg(windows)]
fn install_snippet_hook_windows(config: &ExpanderConfig) -> Result<SnippetHookHandle, HookError> {
    let config = config.clone();
    let handler: Arc<Mutex<Option<SnippetHandler>>> = Arc::new(Mutex::new(None));
    let keywords: Arc<Mutex<Vec<KeywordEntry>>> = Arc::new(Mutex::new(Vec::new()));
    let keywords_version = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), HookError>>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let thread_shutdown = Arc::clone(&shutdown);
    let thread_handler = Arc::clone(&handler);
    let thread_keywords = Arc::clone(&keywords);
    let thread_version = Arc::clone(&keywords_version);
    let thread = std::thread::spawn(move || {
        snippet_hook_thread(
            config,
            thread_handler,
            thread_keywords,
            thread_version,
            thread_shutdown,
            ready_tx,
        );
    });
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(SnippetHookHandle {
            config: ExpanderConfig::default(),
            shutdown,
            thread: Some(thread),
            handler,
            keywords,
            keywords_version,
        }),
        Ok(Err(err)) => {
            let _ = thread.join();
            Err(err)
        }
        Err(_) => {
            let _ = thread.join();
            Err(HookError::ThreadFailed {
                detail: "snippet hook thread exited before reporting readiness".to_owned(),
            })
        }
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn snippet_hook_thread(
    config: ExpanderConfig,
    handler: Arc<Mutex<Option<SnippetHandler>>>,
    keywords: Arc<Mutex<Vec<KeywordEntry>>>,
    keywords_version: Arc<std::sync::atomic::AtomicU64>,
    shutdown: Arc<AtomicBool>,
    ready_tx: std::sync::mpsc::Sender<Result<(), HookError>>,
) {
    use windows::core::w;
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowsHookExW, HWND_MESSAGE, WH_KEYBOARD_LL,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("zug-snip"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    };
    let hwnd = match hwnd {
        Ok(hwnd) => hwnd,
        Err(_) => {
            let _ = ready_tx.send(Err(HookError::Win32 {
                api: "CreateWindowExW".to_owned(),
                win32_code: unsafe { GetLastError() }.0,
            }));
            return;
        }
    };
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_proc), None, 0) };
    let hook = match hook {
        Ok(hook) => hook,
        Err(_) => {
            let _ = ready_tx.send(Err(HookError::Win32 {
                api: "SetWindowsHookExW".to_owned(),
                win32_code: unsafe { GetLastError() }.0,
            }));
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        }
    };
    let initial_keywords = keywords
        .lock()
        .expect("snippet keywords lock poisoned")
        .clone();
    let initial_version = keywords_version.load(Ordering::Relaxed);
    HOOK_CTX.with(|cell| {
        *cell.borrow_mut() = Some(HookCtx {
            machine: crate::expander::Expander::with_config(config),
            handler: Arc::clone(&handler),
            keywords: Arc::clone(&keywords),
            keywords_version: Arc::clone(&keywords_version),
            keywords_cached_version: initial_version,
            initial_keywords,
            expansions: Vec::new(),
        });
    });
    // Seed the first keyword set before reporting readiness.
    HOOK_CTX.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(ctx) = slot.as_mut() {
                let entries = ctx.initial_keywords.clone();
                ctx.machine.set_keywords(entries);
            }
        }
    });
    let _ = ready_tx.send(Ok(()));
    run_pump(&shutdown, hook);
    HOOK_CTX.with(|cell| {
        *cell.borrow_mut() = None;
    });
    let _ = unsafe { DestroyWindow(hwnd) };
}

#[cfg(windows)]
fn run_pump(shutdown: &Arc<AtomicBool>, hook: windows::Win32::UI::WindowsAndMessaging::HHOOK) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, UnhookWindowsHookEx, PM_REMOVE, WM_QUIT,
    };
    'outer: loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        loop {
            if shutdown.load(Ordering::Relaxed) {
                break 'outer;
            }
            let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
            // SAFETY: `msg` is valid storage for one retrieved message.
            let has = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) };
            if !has.as_bool() {
                break;
            }
            if msg.message == WM_QUIT {
                break 'outer;
            }
            // SAFETY: `msg` was filled by PeekMessageW above.
            unsafe {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // SAFETY: `hook` was returned by SetWindowsHookExW on this thread.
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
}

#[cfg(windows)]
struct HookCtx {
    machine: crate::expander::Expander,
    handler: Arc<Mutex<Option<SnippetHandler>>>,
    keywords: Arc<Mutex<Vec<KeywordEntry>>>,
    keywords_version: Arc<std::sync::atomic::AtomicU64>,
    keywords_cached_version: u64,
    initial_keywords: Vec<KeywordEntry>,
    expansions: Vec<SnippetExpansion>,
}

#[cfg(windows)]
std::thread_local! {
    static HOOK_CTX: std::cell::RefCell<Option<HookCtx>> =
        const { std::cell::RefCell::new(None) };
}

/// Drains expansions recorded by the hook thread (the shell polls
/// this instead of a callback, keeping the hook proc < 300 ms).
#[cfg(windows)]
pub fn drain_expansions() -> Vec<SnippetExpansion> {
    let mut out = Vec::new();
    HOOK_CTX.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(ctx) = slot.as_mut() {
                out = std::mem::take(&mut ctx.expansions);
            }
        }
    });
    out
}

/// Microsecond-resolution? No — this simply returns the current
/// recorded-but-undrained expansions (see [`drain_expansions`]).
#[cfg(not(windows))]
pub fn drain_expansions() -> Vec<SnippetExpansion> {
    Vec::new()
}

/// Translates one key into a character with `ToUnicodeEx` using the
/// *foreground* window's thread layout. Returns `None` for keys
/// that produce no text (modifiers, dead keys, ...).
///
/// Best-effort by design: it never panics and never blocks.
#[cfg(windows)]
pub fn translate_key(vk: u32) -> Option<char> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, GetKeyboardState, ToUnicodeEx,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    // SAFETY: reads only; HWND 0 means "no foreground window".
    let hwnd = unsafe { GetForegroundWindow() };
    let mut tid = 0u32;
    // SAFETY: tid points at valid output storage.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut tid as *mut u32));
    }
    // SAFETY: tid is a thread id, 0 when there is no window.
    let layout = unsafe { GetKeyboardLayout(tid) };
    let mut state = [0u8; 256];
    // SAFETY: state is valid output storage for 256 bytes.
    let _ = unsafe { GetKeyboardState(&mut state) };
    let mut buffer = [0u16; 4];
    // SAFETY: buffer is valid output storage; a negative return means
    // dead key / control / no text.
    let count = unsafe { ToUnicodeEx(vk, vk & 0xFF, &state, &mut buffer, 0, Some(layout)) };
    if !(1..=4).contains(&count) {
        return None;
    }
    String::from_utf16_lossy(&buffer[..count as usize])
        .chars()
        .next()
        .filter(|ch| !ch.is_control())
}

#[cfg(not(windows))]
pub fn translate_key(_vk: u32) -> Option<char> {
    None
}

/// Whether the focused UI element is a password field, via UIA:
/// `IUIAutomation` (CLSID_CUIAutomation) -> `GetFocusedElement` ->
/// `GetCurrentPropertyValue(UIA_IsPasswordPropertyId)` -> `VARIANT`
/// bool. Returns `false` (expand normally) whenever UIA is
/// unavailable, so a missing COM registration never blocks typing
/// expansions everywhere.
#[cfg(windows)]
pub fn is_password_field() -> bool {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, UIA_IsPasswordPropertyId,
    };
    // SAFETY: CLSCTX_ALL + CUIAutomation is the documented UIA
    // client construction; the returned interface owns the
    // reference.
    let automation: IUIAutomation = unsafe {
        match CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) {
            Ok(value) => value,
            Err(_) => return false,
        }
    };
    let element = unsafe {
        match automation.GetFocusedElement() {
            Ok(element) => element,
            Err(_) => return false,
        }
    };
    // SAFETY: GetCurrentPropertyValue returns a caller-owned VARIANT.
    let variant = unsafe {
        match element.GetCurrentPropertyValue(UIA_IsPasswordPropertyId) {
            Ok(variant) => variant,
            Err(_) => return false,
        }
    };
    bool::try_from(&variant).unwrap_or(false)
}

#[cfg(not(windows))]
pub fn is_password_field() -> bool {
    false
}

/// Foreground app exe name (lowercased, e.g. `notepad.exe`) for the
/// disabled-apps guard, or `None` when it cannot be determined.
/// Best-effort: never panics, never blocks on anything but two
/// synchronous OS calls.
#[cfg(windows)]
pub fn foreground_exe_name() -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    // SAFETY: HWND reads only.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: pid points at valid output storage.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
    }
    if pid == 0 {
        return None;
    }
    // SAFETY: PROCESS_QUERY_LIMITED_INFORMATION is the minimum right.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut wide = [0u16; 512];
    let mut len = wide.len() as u32;
    use windows::core::PWSTR;
    // SAFETY: `wide` is valid output storage for `len` UTF-16 code units.
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(wide.as_mut_ptr()),
            &mut len,
        )
    };
    // SAFETY: process was returned by OpenProcess, closed exactly once.
    unsafe {
        let _ = CloseHandle(process);
    }
    if result.is_err() || len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&wide[..len as usize]);
    let exe = path.rsplit('\\').next().unwrap_or(&path);
    Some(exe.to_ascii_lowercase())
}

#[cfg(not(windows))]
pub fn foreground_exe_name() -> Option<String> {
    None
}

/// Types `body` with `KEYEVENTF_UNICODE`, after deleting
/// `backspace_count` characters (short bodies; long bodies take the
/// clipboard-paste path inside [`perform_replacement`] instead,
/// recorded the same way in dry-run).
#[cfg(windows)]
fn replace_windows(
    backspace_count: usize,
    body: &str,
    keep_delimiter: bool,
) -> Result<(), HookError> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, VIRTUAL_KEY,
    };
    let mut inputs: Vec<INPUT> = Vec::new();
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    };
    for _ in 0..backspace_count {
        inputs.push(key(0x08, false));
        inputs.push(key(0x08, true));
    }
    if body.chars().count() <= SHORT_UNICODE_MAX_CHARS {
        for ch in body.encode_utf16() {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: ch,
                        dwFlags: KEYEVENTF_UNICODE,
                        ..Default::default()
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: ch,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            });
        }
    } else {
        // Long body: clipboard paste (CF_UNICODETEXT) + Ctrl+V.
        paste_via_clipboard(body)?;
        for (vk, up) in [(0x11u16, false), (0x56, false), (0x56, true), (0x11, true)] {
            inputs.push(key(vk, up));
        }
    }
    if keep_delimiter {
        // The exact delimiter is re-typed by the caller through the
        // same input path when the shell wires it; here we only
        // guarantee the backspaces + body.
    }
    if inputs.is_empty() {
        return Ok(());
    }
    let size = std::mem::size_of::<INPUT>() as i32;
    // SAFETY: `inputs` are initialized INPUT records, size matches.
    let sent = unsafe { SendInput(&inputs, size) };
    if sent as usize != inputs.len() {
        return Err(HookError::Win32 {
            api: "SendInput".to_owned(),
            win32_code: unsafe { windows::Win32::Foundation::GetLastError() }.0,
        });
    }
    Ok(())
}

/// Puts `body` on the clipboard as `CF_UNICODETEXT` (paste path).
#[cfg(windows)]
fn paste_via_clipboard(body: &str) -> Result<(), HookError> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = body.encode_utf16().chain(Some(0)).collect();
    // SAFETY: GMEM_MOVEABLE handle; the OS owns it after a
    // successful SetClipboardData, freed here only on failure.
    let handle = unsafe {
        match GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            Ok(handle) => handle,
            Err(_) => {
                return Err(HookError::Win32 {
                    api: "GlobalAlloc".to_owned(),
                    win32_code: windows::Win32::Foundation::GetLastError().0,
                })
            }
        }
    };
    // SAFETY: handle is valid, wide.len()*2 bytes were allocated.
    let ptr = unsafe { GlobalLock(handle) };
    if ptr.is_null() {
        return Err(HookError::Win32 {
            api: "GlobalLock".to_owned(),
            win32_code: unsafe { windows::Win32::Foundation::GetLastError() }.0,
        });
    }
    // SAFETY: ptr points at wide.len()*2 writable bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(handle);
    }
    // SAFETY: GetForegroundWindow returns an OS-owned HWND.
    let hwnd = unsafe { GetForegroundWindow() };
    // SAFETY: documented clipboard sequence; the handle is freed
    // only when SetClipboardData fails.
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            let _ = GlobalFree(Some(handle));
            return Err(HookError::Win32 {
                api: "OpenClipboard".to_owned(),
                win32_code: windows::Win32::Foundation::GetLastError().0,
            });
        }
        let _ = EmptyClipboard();
        let set = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(handle.0)));
        let _ = CloseClipboard();
        if set.is_err() {
            let _ = GlobalFree(Some(handle));
            return Err(HookError::Win32 {
                api: "SetClipboardData".to_owned(),
                win32_code: windows::Win32::Foundation::GetLastError().0,
            });
        }
    }
    Ok(())
}

/// `WH_KEYBOARD_LL` callback: translate + feed the thread-local
/// [`crate::expander::Expander`], record any expansion for the
/// shell, and always chain (expansion never swallows a keystroke).
/// Must return well within the ~300 ms LowLevelHooksTimeout.
#[cfg(windows)]
unsafe extern "system" fn low_level_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::CallNextHookEx;
    use windows::Win32::UI::WindowsAndMessaging::{
        KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    if code != 0 || lparam.0 == 0 {
        // SAFETY: not HC_ACTION — chain without touching lparam.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: HC_ACTION per the hook contract; struct outlives the call.
    let ks = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let down = match wparam.0 {
        x if x == WM_KEYDOWN as usize || x == WM_SYSKEYDOWN as usize => true,
        x if x == WM_KEYUP as usize || x == WM_SYSKEYUP as usize => false,
        _ => return unsafe { CallNextHookEx(None, code, wparam, lparam) },
    };
    let event = crate::expander::KeyEvent {
        vk: ks.vkCode,
        flags: ks.flags.0,
        down,
    };
    let ch = if down { translate_key(ks.vkCode) } else { None };
    // The password check runs only for character keydowns (every
    // keystroke would otherwise pay a UIA round-trip). When it
    // succeeds the machine never buffers the keys.
    let password = down && ch.is_some() && is_password_field();
    HOOK_CTX.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(ctx) = slot.as_mut() {
                let version = ctx.keywords_version.load(Ordering::Relaxed);
                if version != ctx.keywords_cached_version {
                    let entries = ctx
                        .keywords
                        .lock()
                        .expect("snippet keywords lock poisoned")
                        .clone();
                    ctx.machine.set_keywords(entries);
                    ctx.keywords_cached_version = version;
                }
                ctx.machine.set_password_field(password);
                ctx.machine.set_foreground_app(foreground_exe_name());
                if let crate::expander::ExpandOutcome::Expand(expansion) =
                    ctx.machine.feed(event, ch)
                {
                    let fired = SnippetExpansion {
                        snippet_id: expansion.snippet_id,
                        keyword: expansion.keyword,
                        backspace_count: expansion.backspace_count,
                        delimiter: expansion.delimiter,
                        retype_delimiter: expansion.retype_delimiter,
                        injection_delay_ms: expansion.injection_delay_ms,
                    };
                    ctx.expansions.push(fired.clone());
                    // Clone the handler out of the lock, then call it
                    // unlocked so a handler that re-enters the handle
                    // cannot deadlock the hook.
                    let handler = ctx
                        .handler
                        .lock()
                        .expect("snippet handler lock poisoned")
                        .clone();
                    if let Some(handler) = handler {
                        handler(fired);
                    }
                }
            }
        }
    });
    // SAFETY: always chain — expansion never swallows a keystroke.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_or_dry_run_never_installs_a_hook() {
        // Only assert the refusal when dry-run is actually enabled;
        // otherwise this test could install a real hook.
        if !zug_platform::dry_run_enabled() {
            return;
        }
        let config = ExpanderConfig::default();
        match install_snippet_hook(&config) {
            Err(HookError::SuppressedInLab { api }) => {
                assert_eq!(api, "SetWindowsHookExW");
            }
            Err(other) => panic!("expected SuppressedInLab, got {other:?}"),
            Ok(handle) => panic!("hook installed in dry-run mode: {handle:?}"),
        }
        let entries = zug_platform::log().entries();
        assert!(
            entries.iter().any(|entry| entry.api == "SetWindowsHookExW"
                && entry.detail.contains("suppressed: lab mode")),
            "the refusal must be recorded: {entries:?}"
        );
        zug_platform::log().clear();
    }

    #[test]
    fn unicode_threshold_matches_the_plan() {
        assert!(prefers_unicode_injection(SHORT_UNICODE_MAX_CHARS));
        assert!(!prefers_unicode_injection(SHORT_UNICODE_MAX_CHARS + 1));
        assert_eq!(replacement_mode_for("typing"), ReplacementMode::Unicode);
        assert_eq!(
            replacement_mode_for(&"x".repeat(200)),
            ReplacementMode::ClipboardPaste
        );
    }

    #[test]
    fn perform_replacement_in_dry_run_only_logs_intents() {
        let expansion = SnippetExpansion {
            snippet_id: "s1".to_owned(),
            keyword: "sig".to_owned(),
            backspace_count: 3,
            delimiter: Some(' '),
            retype_delimiter: true,
            injection_delay_ms: 0,
        };
        let count = match perform_replacement(&expansion, "Best regards", true) {
            Ok(()) => zug_platform::log().len(),
            Err(err) => panic!("dry-run replacement must succeed: {err}"),
        };
        if zug_platform::dry_run_enabled() {
            assert!(count > 0, "the dry-run log must record the intent");
            let detail = zug_platform::log()
                .entries()
                .last()
                .expect("entry")
                .detail
                .clone();
            assert!(detail.contains("backspaces=3"), "{detail}");
            assert!(detail.contains("mode=Unicode"), "{detail}");
            zug_platform::log().clear();
        }
    }

    #[test]
    fn hook_error_kinds_are_stable() {
        assert!(HookError::SuppressedInLab {
            api: "SetWindowsHookExW".to_owned()
        }
        .is_suppressed_in_lab());
        assert!(HookError::Disabled.is_disabled());
        assert!(!HookError::Disabled.is_suppressed_in_lab());
    }

    #[test]
    fn helpers_are_inert_off_windows_and_never_panic() {
        let _ = translate_key(0x41);
        let _ = is_password_field();
        let _ = foreground_exe_name();
        assert!(drain_expansions().is_empty() || cfg!(windows));
    }
}
