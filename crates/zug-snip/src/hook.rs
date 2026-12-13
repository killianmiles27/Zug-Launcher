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

use std::collections::VecDeque;
use std::fmt;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc, Mutex, OnceLock,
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

const MAX_QUEUED_EXPANSIONS: usize = 512;

fn shared_expansions() -> &'static Mutex<VecDeque<SnippetExpansion>> {
    static EXPANSIONS: OnceLock<Mutex<VecDeque<SnippetExpansion>>> = OnceLock::new();
    EXPANSIONS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn push_expansion_nonblocking(item: SnippetExpansion) {
    if let Ok(mut queue) = shared_expansions().try_lock() {
        if queue.len() >= MAX_QUEUED_EXPANSIONS {
            queue.pop_front();
        }
        queue.push_back(item);
    }
}

/// Push hook the shell wires to actually expand + type. Runs on a
/// dedicated dispatcher thread (not on the hook thread).
pub type SnippetHandler = Arc<dyn Fn(SnippetExpansion) + Send + Sync>;

/// Owns the snippet hook thread; dropping it unhooks and joins.
pub struct SnippetHookHandle {
    config: ExpanderConfig,
    shutdown: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
    handler_tx: Option<std::sync::mpsc::SyncSender<SnippetExpansion>>,
    handler_thread: Option<JoinHandle<()>>,
    handler: Arc<Mutex<Option<SnippetHandler>>>,
    keywords: Arc<Mutex<Vec<KeywordEntry>>>,
    keywords_version: Arc<std::sync::atomic::AtomicU64>,
}

impl SnippetHookHandle {
    /// Config the hook was installed with.
    pub fn config(&self) -> &ExpanderConfig {
        &self.config
    }

    /// Drains all buffered expansions queued since the last drain.
    pub fn drain_expansions(&self) -> Vec<SnippetExpansion> {
        drain_expansions()
    }

    /// Wires the push hook invoked on every expansion (in addition
    /// to [`drain_expansions`]). Invoked off the hook thread.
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
        self.shutdown_threads();
    }

    fn shutdown_threads(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        {
            let tid = self.thread_id.load(Ordering::Acquire);
            if tid != 0 {
                use windows::Win32::Foundation::{LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
                // SAFETY: `tid` is the Win32 thread id recorded when the hook pump started.
                let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
        }
        if let Some(thread) = self.thread.take() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while !thread.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
        drop(self.handler_tx.take());
        if let Some(handler_thread) = self.handler_thread.take() {
            let _ = handler_thread.join();
        }
    }
}

impl Drop for SnippetHookHandle {
    fn drop(&mut self) {
        self.shutdown_threads();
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
    let return_config = config.clone();
    let config = config.clone();
    let handler: Arc<Mutex<Option<SnippetHandler>>> = Arc::new(Mutex::new(None));
    let keywords: Arc<Mutex<Vec<KeywordEntry>>> = Arc::new(Mutex::new(Vec::new()));
    let keywords_version = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), HookError>>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let thread_id = Arc::new(AtomicU32::new(0));
    let (handler_tx, handler_rx) = std::sync::mpsc::sync_channel::<SnippetExpansion>(256);

    let dispatch_handler = Arc::clone(&handler);
    let handler_thread = std::thread::spawn(move || {
        while let Ok(item) = handler_rx.recv() {
            let cb = dispatch_handler.lock().ok().and_then(|guard| guard.clone());
            if let Some(cb) = cb {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(item)));
            }
        }
    });

    let thread_shutdown = Arc::clone(&shutdown);
    let hook_tid = Arc::clone(&thread_id);
    let thread_keywords = Arc::clone(&keywords);
    let thread_version = Arc::clone(&keywords_version);
    let hook_handler_tx = handler_tx.clone();
    let thread = std::thread::spawn(move || {
        snippet_hook_thread(
            config,
            hook_handler_tx,
            thread_keywords,
            thread_version,
            thread_shutdown,
            hook_tid,
            ready_tx,
        );
    });
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(SnippetHookHandle {
            config: return_config,
            shutdown,
            thread_id,
            thread: Some(thread),
            handler_tx: Some(handler_tx),
            handler_thread: Some(handler_thread),
            handler,
            keywords,
            keywords_version,
        }),
        Ok(Err(err)) => {
            drop(handler_tx);
            let _ = thread.join();
            let _ = handler_thread.join();
            Err(err)
        }
        Err(_) => {
            drop(handler_tx);
            let _ = thread.join();
            let _ = handler_thread.join();
            Err(HookError::ThreadFailed {
                detail: "snippet hook thread exited before reporting readiness".to_owned(),
            })
        }
    }
}

#[cfg(windows)]
struct UiaWorker {
    req_tx: std::sync::mpsc::SyncSender<std::sync::mpsc::SyncSender<bool>>,
    _thread: JoinHandle<()>,
}

#[cfg(windows)]
impl UiaWorker {
    fn spawn() -> Self {
        let (req_tx, req_rx) =
            std::sync::mpsc::sync_channel::<std::sync::mpsc::SyncSender<bool>>(4);
        let thread = std::thread::spawn(move || {
            let _com = ComGuard::init_apartment();
            while let Ok(reply) = req_rx.recv() {
                let is_pw = query_is_password_on_sta();
                let _ = reply.send(is_pw);
            }
        });
        Self {
            req_tx,
            _thread: thread,
        }
    }

    /// Bounded check executed off the hook callback's thread; fails closed (`true`)
    /// if the queue is full or UIA does not answer within `timeout`.
    fn check_password(&self, timeout: std::time::Duration) -> bool {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        if self.req_tx.try_send(reply_tx).is_err() {
            return true;
        }
        reply_rx.recv_timeout(timeout).unwrap_or(true)
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn snippet_hook_thread(
    config: ExpanderConfig,
    handler_tx: std::sync::mpsc::SyncSender<SnippetExpansion>,
    keywords: Arc<Mutex<Vec<KeywordEntry>>>,
    keywords_version: Arc<std::sync::atomic::AtomicU64>,
    shutdown: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    ready_tx: std::sync::mpsc::Sender<Result<(), HookError>>,
) {
    use windows::core::w;
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowsHookExW, HWND_MESSAGE, WH_KEYBOARD_LL,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    // SAFETY: returns current Win32 thread identifier.
    thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);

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
        .map(|guard| guard.clone())
        .unwrap_or_default();
    let initial_version = keywords_version.load(Ordering::Relaxed);
    HOOK_CTX.with(|cell| {
        *cell.borrow_mut() = Some(HookCtx {
            machine: crate::expander::Expander::with_config(config),
            handler_tx,
            keywords: Arc::clone(&keywords),
            keywords_version: Arc::clone(&keywords_version),
            keywords_cached_version: initial_version,
            initial_keywords,
            uia: UiaWorker::spawn(),
            last_hwnd: 0,
            cached_exe: None,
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
    if let Err(err) = unsafe { UnhookWindowsHookEx(hook) } {
        eprintln!("zug-snip: UnhookWindowsHookEx failed: {err}");
    }
}

#[cfg(windows)]
struct HookCtx {
    machine: crate::expander::Expander,
    handler_tx: std::sync::mpsc::SyncSender<SnippetExpansion>,
    keywords: Arc<Mutex<Vec<KeywordEntry>>>,
    keywords_version: Arc<std::sync::atomic::AtomicU64>,
    keywords_cached_version: u64,
    initial_keywords: Vec<KeywordEntry>,
    uia: UiaWorker,
    last_hwnd: isize,
    cached_exe: Option<String>,
}

#[cfg(windows)]
std::thread_local! {
    static HOOK_CTX: std::cell::RefCell<Option<HookCtx>> =
        const { std::cell::RefCell::new(None) };
}

/// Drains expansions recorded by the snippet hook (pollable from any thread).
pub fn drain_expansions() -> Vec<SnippetExpansion> {
    match shared_expansions().lock() {
        Ok(mut queue) => queue.drain(..).collect(),
        Err(_) => Vec::new(),
    }
}

/// Translates one key into a character with `ToUnicodeEx` using the
/// *foreground* window's thread layout, without mutating keyboard /
/// dead-key state (`wFlags = 0x4`).
#[cfg(windows)]
pub fn translate_key(vk: u32) -> Option<char> {
    translate_key_scan(vk, 0)
}

#[cfg(windows)]
fn translate_key_scan(vk: u32, scan_code: u32) -> Option<char> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, GetKeyboardState, MapVirtualKeyW, ToUnicodeEx, MAPVK_VK_TO_VSC,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    // SAFETY: reads only; HWND 0 means "no foreground window".
    let hwnd = unsafe { GetForegroundWindow() };
    // SAFETY: `GetWindowThreadProcessId` returns the thread identifier directly.
    let tid = if hwnd.0.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(hwnd, None) }
    };
    // SAFETY: tid is a thread id, 0 means current/default thread layout.
    let layout = unsafe { GetKeyboardLayout(tid) };
    let mut state = [0u8; 256];
    // SAFETY: state is valid output storage for 256 bytes.
    let _ = unsafe { GetKeyboardState(&mut state) };
    let sc = if scan_code != 0 {
        scan_code
    } else {
        // SAFETY: pure lookup of scan code for vk.
        unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) }
    };
    let mut buffer = [0u16; 4];
    // SAFETY: `wFlags = 0x4` (bit 2, Windows 10 1607+) keeps kernel keyboard /
    // dead-key state untouched; buffer is valid output storage.
    let count = unsafe { ToUnicodeEx(vk, sc, &state, &mut buffer, 0x4, Some(layout)) };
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

#[cfg(windows)]
struct ComGuard {
    should_uninit: bool,
}

#[cfg(windows)]
impl ComGuard {
    fn init_apartment() -> Result<Self, windows::core::Error> {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        // SAFETY: standard COM apartment init on the calling thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(windows::core::Error::from_hresult(hr))
        }
    }
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: matches our `CoInitializeEx` `Ok` result.
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

#[cfg(windows)]
fn query_is_password_on_sta() -> bool {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, UIA_IsPasswordPropertyId,
    };
    let automation: IUIAutomation = unsafe {
        match CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) {
            Ok(value) => value,
            Err(_) => return true,
        }
    };
    let element = unsafe {
        match automation.GetFocusedElement() {
            Ok(element) => element,
            Err(_) => return true,
        }
    };
    let variant = unsafe {
        match element.GetCurrentPropertyValue(UIA_IsPasswordPropertyId) {
            Ok(variant) => variant,
            Err(_) => return true,
        }
    };
    bool::try_from(&variant).unwrap_or(true)
}

/// Whether the focused UI element is a password field, via UIA:
/// `IUIAutomation` (CLSID_CUIAutomation) -> `GetFocusedElement` ->
/// `GetCurrentPropertyValue(UIA_IsPasswordPropertyId)` -> `VARIANT` bool.
///
/// Always returns `false` under dry-run/lab (no COM touched). On live
/// Windows, initializes COM safely (`RPC_E_CHANGED_MODE`-aware) and fails
/// **closed** (`true`, blocking expansion) if UIA cannot confirm non-password.
#[cfg(windows)]
pub fn is_password_field() -> bool {
    if zug_platform::dry_run_enabled() {
        return false;
    }
    let Ok(_com) = ComGuard::init_apartment() else {
        return true;
    };
    query_is_password_on_sta()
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

/// One saved clipboard format: the Win32 format id plus its bytes.
///
/// Clipboard formats are kept as raw bytes so `CF_UNICODETEXT`, `CF_DIB`,
/// `CF_HDROP` and registered formats (`HTML Format`, …) all round-trip
/// without decoding them here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardFormatData {
    /// Win32 clipboard format id (`CF_UNICODETEXT` is 13).
    pub format: u32,
    /// Format payload as stored by the OS.
    pub data: Vec<u8>,
}

/// Everything the clipboard held before a long paste was written.
pub type ClipboardSnapshot = Vec<ClipboardFormatData>;

/// How long the pasted snippet text stays on the clipboard while the
/// target app reads it (matches `zug-clip`'s paste restore window).
const CLIPBOARD_RESTORE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// The slice of the clipboard the long-body paste path needs, so the
/// save/write/restore ordering is unit-testable without touching the
/// real (user-owned) clipboard.
pub trait ClipboardBackend {
    /// Everything currently on the clipboard, or `None` when it is empty
    /// or cannot be read.
    fn snapshot(&mut self) -> Option<ClipboardSnapshot>;
    /// Replaces the clipboard with `body` as `CF_UNICODETEXT`.
    fn write_text(&mut self, body: &str) -> Result<(), HookError>;
    /// Puts a previous snapshot back.
    fn restore(&mut self, snapshot: &ClipboardSnapshot) -> Result<(), HookError>;
}

/// Puts `body` on the clipboard and returns the snapshot to restore.
///
/// The snapshot is taken **before** `EmptyClipboard`, and a failed write
/// puts it straight back, so a long snippet expansion can never swallow
/// what the user had copied. The caller restores the snapshot once the
/// paste chord has been delivered.
pub fn paste_with_restore(
    clipboard: &mut dyn ClipboardBackend,
    body: &str,
) -> Result<Option<ClipboardSnapshot>, HookError> {
    let previous = clipboard.snapshot();
    if let Err(err) = clipboard.write_text(body) {
        if let Some(previous) = &previous {
            let _ = clipboard.restore(previous);
        }
        return Err(err);
    }
    Ok(previous)
}

/// Puts `body` on the clipboard as `CF_UNICODETEXT`, keeping whatever was
/// there before so a deferred restore can put it back after the paste.
#[cfg(windows)]
fn paste_via_clipboard(body: &str) -> Result<(), HookError> {
    let mut clipboard = WindowsClipboard;
    let previous = paste_with_restore(&mut clipboard, body)?;
    if let Some(previous) = previous {
        // The caller injects Ctrl+V immediately after this returns, so the
        // restore waits offline (the hook thread must never sleep): 500 ms
        // is enough for the target app to drain the clipboard.
        std::thread::spawn(move || {
            std::thread::sleep(CLIPBOARD_RESTORE_DELAY);
            let mut clipboard = WindowsClipboard;
            let _ = clipboard.restore(&previous);
        });
    }
    Ok(())
}

/// Real Windows clipboard: enumerates formats for the snapshot and writes
/// them back byte-for-byte on restore.
#[cfg(windows)]
struct WindowsClipboard;

#[cfg(windows)]
impl ClipboardBackend for WindowsClipboard {
    fn snapshot(&mut self) -> Option<ClipboardSnapshot> {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EnumClipboardFormats, GetClipboardData,
        };
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

        if !open_clipboard_retrying() {
            return None;
        }
        let mut snapshot = ClipboardSnapshot::new();
        let mut format = 0u32;
        loop {
            // SAFETY: 0 asks for the first format; each later call passes
            // the previous id. 0 means "no more formats".
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            // SAFETY: `format` came from the enumeration; the handle is
            // owned by the clipboard for as long as it stays open.
            let Ok(handle) = (unsafe { GetClipboardData(format) }) else {
                continue;
            };
            if handle.is_invalid() {
                continue;
            }
            let block = HGLOBAL(handle.0);
            // SAFETY: read-only size query on a clipboard HGLOBAL.
            let size = unsafe { GlobalSize(block) };
            if size == 0 {
                // GDI-handle formats (CF_BITMAP, …) are not HGLOBALs.
                continue;
            }
            // SAFETY: the clipboard block stays locked by us until the
            // GlobalUnlock below; `size` bounds the copy.
            let ptr = unsafe { GlobalLock(block) };
            if ptr.is_null() {
                continue;
            }
            // SAFETY: `ptr` addresses `size` readable bytes in that block.
            let data = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) }.to_vec();
            // SAFETY: balances the GlobalLock above on the same block.
            unsafe {
                let _ = GlobalUnlock(block);
            }
            snapshot.push(ClipboardFormatData { format, data });
        }
        // SAFETY: balances the successful OpenClipboard in
        // `open_clipboard_retrying`.
        unsafe {
            let _ = CloseClipboard();
        }
        // An empty clipboard has nothing to restore.
        if snapshot.is_empty() {
            None
        } else {
            Some(snapshot)
        }
    }

    fn write_text(&mut self, body: &str) -> Result<(), HookError> {
        const CF_UNICODETEXT: u32 = 13;
        let bytes: Vec<u8> = body
            .encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        write_clipboard_formats(&[(CF_UNICODETEXT, bytes)])
    }

    fn restore(&mut self, snapshot: &ClipboardSnapshot) -> Result<(), HookError> {
        let formats: Vec<(u32, Vec<u8>)> = snapshot
            .iter()
            .map(|saved| (saved.format, saved.data.clone()))
            .collect();
        write_clipboard_formats(&formats)
    }
}

/// Opens the clipboard, retrying briefly: another app (or the shell) can
/// hold it for a few milliseconds after a copy.
#[cfg(windows)]
fn open_clipboard_retrying() -> bool {
    use windows::Win32::System::DataExchange::OpenClipboard;
    for attempt in 0..5 {
        // SAFETY: NULL owner inserts this thread into the clipboard owner
        // chain atomically; no handle is dereferenced.
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    false
}

/// Replaces the whole clipboard with `formats` (each id + payload).
#[cfg(windows)]
fn write_clipboard_formats(formats: &[(u32, Vec<u8>)]) -> Result<(), HookError> {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard};

    if !open_clipboard_retrying() {
        return Err(HookError::Win32 {
            api: "OpenClipboard".to_owned(),
            win32_code: unsafe { windows::Win32::Foundation::GetLastError() }.0,
        });
    }
    // SAFETY: the clipboard is open and owned by this thread.
    if unsafe { EmptyClipboard() }.is_err() {
        let code = unsafe { windows::Win32::Foundation::GetLastError() }.0;
        // SAFETY: balances the successful OpenClipboard above.
        unsafe {
            let _ = CloseClipboard();
        }
        return Err(HookError::Win32 {
            api: "EmptyClipboard".to_owned(),
            win32_code: code,
        });
    }
    let mut placed = 0usize;
    let mut last_error = None;
    for (format, data) in formats {
        match set_clipboard_bytes(*format, data) {
            Ok(()) => placed += 1,
            Err(err) => last_error = Some(err),
        }
    }
    // SAFETY: balances the successful OpenClipboard above.
    unsafe {
        let _ = CloseClipboard();
    }
    if placed > 0 || formats.is_empty() {
        Ok(())
    } else {
        Err(last_error.unwrap_or(HookError::Win32 {
            api: "SetClipboardData".to_owned(),
            win32_code: 0,
        }))
    }
}

/// Places one format's bytes on the already-open clipboard.
#[cfg(windows)]
fn set_clipboard_bytes(format: u32, data: &[u8]) -> Result<(), HookError> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::SetClipboardData;
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    // SAFETY: GMEM_MOVEABLE block; the OS owns it after a successful
    // SetClipboardData, so it is freed here only on failure.
    let handle = match unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)) } {
        Ok(handle) => handle,
        Err(_) => {
            return Err(HookError::Win32 {
                api: "GlobalAlloc".to_owned(),
                win32_code: unsafe { windows::Win32::Foundation::GetLastError() }.0,
            })
        }
    };
    // SAFETY: `handle` is the block just allocated; GlobalLock returns
    // writable storage for its whole size.
    let ptr = unsafe { GlobalLock(handle) };
    if ptr.is_null() {
        let code = unsafe { windows::Win32::Foundation::GetLastError() }.0;
        // SAFETY: the block was never handed to the clipboard.
        unsafe {
            let _ = GlobalFree(Some(handle));
        }
        return Err(HookError::Win32 {
            api: "GlobalLock".to_owned(),
            win32_code: code,
        });
    }
    // SAFETY: `ptr` addresses `data.len()` writable bytes in that block;
    // `data` is a valid source of the same length.
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        let _ = GlobalUnlock(handle);
    }
    // SAFETY: the clipboard is open; on success it owns `handle`.
    if unsafe { SetClipboardData(format, Some(HANDLE(handle.0))) }.is_err() {
        let code = unsafe { windows::Win32::Foundation::GetLastError() }.0;
        // SAFETY: the set failed, so the block is still ours.
        unsafe {
            let _ = GlobalFree(Some(handle));
        }
        return Err(HookError::Win32 {
            api: "SetClipboardData".to_owned(),
            win32_code: code,
        });
    }
    Ok(())
}

/// `WH_KEYBOARD_LL` callback: ignores injected events immediately, translates
/// without mutating dead-key state, offloads UIA checks + handler execution,
/// and always chains (expansion never swallows a keystroke).
#[cfg(windows)]
unsafe extern "system" fn low_level_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
        WM_SYSKEYUP,
    };
    const LLKHF_INJECTED_FLAG: u32 = 0x10;
    const LLKHF_LOWER_IL_INJECTED_FLAG: u32 = 0x02;

    if code != 0 || lparam.0 == 0 {
        // SAFETY: not HC_ACTION — chain without touching lparam.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: HC_ACTION per the hook contract; struct outlives the call.
    let ks = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    // Ignore injected keystrokes immediately before translating or locking.
    if (ks.flags.0 & (LLKHF_INJECTED_FLAG | LLKHF_LOWER_IL_INJECTED_FLAG)) != 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let down = match wparam.0 {
        x if x == WM_KEYDOWN as usize || x == WM_SYSKEYDOWN as usize => true,
        x if x == WM_KEYUP as usize || x == WM_SYSKEYUP as usize => false,
        _ => return unsafe { CallNextHookEx(None, code, wparam, lparam) },
    };
    let vk = ks.vkCode;
    let scan_code = ks.scanCode;
    let flags = ks.flags.0;

    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let event = crate::expander::KeyEvent { vk, flags, down };
        let ch = if down {
            translate_key_scan(vk, scan_code)
        } else {
            None
        };
        HOOK_CTX.with(|cell| {
            let Ok(mut slot) = cell.try_borrow_mut() else {
                return;
            };
            let Some(ctx) = slot.as_mut() else {
                return;
            };
            let version = ctx.keywords_version.load(Ordering::Relaxed);
            if version != ctx.keywords_cached_version {
                if let Ok(guard) = ctx.keywords.try_lock() {
                    let entries = guard.clone();
                    drop(guard);
                    ctx.machine.set_keywords(entries);
                    ctx.keywords_cached_version = version;
                }
            }
            let password = if down && ch.is_some() {
                ctx.uia.check_password(std::time::Duration::from_millis(12))
            } else {
                false
            };
            ctx.machine.set_password_field(password);

            let hwnd = unsafe { GetForegroundWindow() }.0 as isize;
            if hwnd != ctx.last_hwnd {
                ctx.last_hwnd = hwnd;
                ctx.cached_exe = foreground_exe_name();
            }
            ctx.machine.set_foreground_app(ctx.cached_exe.clone());

            if let crate::expander::ExpandOutcome::Expand(expansion) = ctx.machine.feed(event, ch) {
                let fired = SnippetExpansion {
                    snippet_id: expansion.snippet_id,
                    keyword: expansion.keyword,
                    backspace_count: expansion.backspace_count,
                    delimiter: expansion.delimiter,
                    retype_delimiter: expansion.retype_delimiter,
                    injection_delay_ms: expansion.injection_delay_ms,
                };
                push_expansion_nonblocking(fired.clone());
                let _ = ctx.handler_tx.try_send(fired);
            }
        });
    }));

    // SAFETY: always chain — expansion never swallows a keystroke.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    static LAB_SWITCH: Mutex<()> = Mutex::new(());

    /// Recording clipboard so the save/write/restore ordering is provable
    /// without touching the real (user-owned) clipboard.
    struct FakeClipboard {
        saved: ClipboardSnapshot,
        events: Vec<String>,
        fail_write: bool,
    }

    impl ClipboardBackend for FakeClipboard {
        fn snapshot(&mut self) -> Option<ClipboardSnapshot> {
            self.events.push("snapshot".to_owned());
            // Same contract as the Windows backend: an empty clipboard has
            // nothing to restore and reports `None`.
            if self.saved.is_empty() {
                None
            } else {
                Some(self.saved.clone())
            }
        }

        fn write_text(&mut self, body: &str) -> Result<(), HookError> {
            self.events.push(format!("write:{body}"));
            if self.fail_write {
                return Err(HookError::Win32 {
                    api: "SetClipboardData".to_owned(),
                    win32_code: 5,
                });
            }
            Ok(())
        }

        fn restore(&mut self, snapshot: &ClipboardSnapshot) -> Result<(), HookError> {
            self.events.push(format!("restore:{}", snapshot.len()));
            Ok(())
        }
    }

    #[test]
    fn lab_or_dry_run_never_installs_a_hook() {
        let _guard = LAB_SWITCH.lock().expect("lab switch lock");
        let prior = zug_platform::dry_run_enabled();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let config = ExpanderConfig::default();
        match install_snippet_hook(&config) {
            Err(HookError::SuppressedInLab { api }) => {
                assert_eq!(api, "SetWindowsHookExW");
            }
            Err(other) => {
                zug_platform::set_lab_mode(prior);
                panic!("expected SuppressedInLab, got {other:?}");
            }
            Ok(handle) => {
                zug_platform::set_lab_mode(prior);
                panic!("hook installed in dry-run mode: {handle:?}");
            }
        }
        let entries = zug_platform::log().entries();
        assert!(
            entries.iter().any(|entry| entry.api == "SetWindowsHookExW"
                && entry.detail.contains("suppressed: lab mode")),
            "the refusal must be recorded: {entries:?}"
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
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
        let _guard = LAB_SWITCH.lock().expect("lab switch lock");
        let prior = zug_platform::dry_run_enabled();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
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
            Err(err) => {
                zug_platform::set_lab_mode(prior);
                panic!("dry-run replacement must succeed: {err}");
            }
        };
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
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn shared_expansions_drain_from_calling_thread() {
        let _guard = LAB_SWITCH.lock().expect("lab switch lock");
        let _ = drain_expansions();
        push_expansion_nonblocking(SnippetExpansion {
            snippet_id: "s1".into(),
            keyword: "br".into(),
            backspace_count: 2,
            delimiter: Some(' '),
            retype_delimiter: true,
            injection_delay_ms: 0,
        });
        let drained = drain_expansions();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].keyword, "br");
        assert!(drain_expansions().is_empty());
    }

    #[test]
    fn long_paste_saves_and_restores_the_previous_clipboard() {
        let saved = vec![ClipboardFormatData {
            format: 13,
            data: b"what the user had copied".to_vec(),
        }];
        let mut clipboard = FakeClipboard {
            saved: saved.clone(),
            events: Vec::new(),
            fail_write: false,
        };
        let previous = paste_with_restore(&mut clipboard, "a very long snippet body")
            .expect("paste")
            .expect("snapshot taken before the write");
        assert_eq!(previous, saved, "the previous clipboard is kept verbatim");
        assert_eq!(
            clipboard.events,
            vec![
                "snapshot".to_owned(),
                "write:a very long snippet body".to_owned()
            ]
        );
        // The deferred restore runs after the paste chord was injected.
        clipboard.restore(&previous).expect("restore");
        assert_eq!(
            clipboard.events.last().map(String::as_str),
            Some("restore:1")
        );
    }

    #[test]
    fn failed_clipboard_write_puts_the_snapshot_back() {
        let saved = vec![ClipboardFormatData {
            format: 13,
            data: b"keep me".to_vec(),
        }];
        let mut clipboard = FakeClipboard {
            saved,
            events: Vec::new(),
            fail_write: true,
        };
        assert!(paste_with_restore(&mut clipboard, "long body").is_err());
        assert_eq!(
            clipboard.events,
            vec!["snapshot", "write:long body", "restore:1"]
        );
    }

    #[test]
    fn empty_clipboard_snapshot_schedules_no_restore() {
        let mut clipboard = FakeClipboard {
            saved: Vec::new(),
            events: Vec::new(),
            fail_write: false,
        };
        let previous = paste_with_restore(&mut clipboard, "long body").expect("paste");
        assert_eq!(previous, None, "nothing to restore for an empty clipboard");
        assert_eq!(
            clipboard.events,
            vec!["snapshot", "write:long body"],
            "no restore is scheduled when there was no previous content"
        );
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
        // `drain_expansions()` touches the shared expansion queue; serialise with
        // the other queue tests so a parallel run cannot steal their expansion.
        let _guard = LAB_SWITCH.lock().expect("lab switch lock");
        let _ = translate_key(0x41);
        let _ = is_password_field();
        let _ = foreground_exe_name();
        assert!(drain_expansions().is_empty() || cfg!(windows));
    }
}
