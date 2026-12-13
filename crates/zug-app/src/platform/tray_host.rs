//! Real Windows system-tray host (Hidden Icons surface).
//!
//! Unlike the platform tray wrapper ([`zug_platform::tray`]) which only
//! adds an icon to the launcher's own visible window, this owns a dedicated
//! **hidden top-level** window on its own thread (`"zug-tray-host"`)
//! (`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, no `HWND_MESSAGE` parent) so the
//! icon survives the launcher window being hidden, re-adds itself after
//! Explorer restarts (`WM_TASKBARCREATED`), and can show a native context
//! menu.
//!
//! It is top-level on purpose: `WM_TASKBARCREATED` is a *broadcast* message
//! and Windows never delivers broadcasts to message-only windows, so the
//! message-only window this used to create lost the icon for the rest of the
//! session whenever Explorer restarted.
//!
//! * Left-click / `NIN_SELECT` sends [`TrayAction::Open`] over an
//!   `mpsc` channel the shell polls via [`TrayHost::try_recv`].
//! * Right-click shows the native Win32 popup (Open Zug / Quick AI /
//!   Settings / Pause Hotkeys / Check for Updates / Quit Zug).
//! * [`TrayHost::show_balloon`] pops a `NIF_INFO` balloon — the hotkey
//!   conflict notice ("Alt+Space is already in use — rebind in Settings")
//!   replaces the old forced boot window.
//! * [`TrayHost::set_tooltip`] keeps the hover copy in step with the live
//!   launcher chord and the pause state.
//! * In lab or dry-run mode (`zug_platform::lab_mode()` or
//!   `zug_platform::dry_run_enabled()`) [`TrayHost::start`] returns a
//!   no-op stub with zero OS calls, so lab and tests never touch the tray.
//!
//! The 32x32 PNG inside `assets/zug.ico` becomes the real `HICON` via
//! `CreateIconFromResourceEx` (falling back to `LoadIconW(None,
//! IDI_APPLICATION)`), and `Shell_NotifyIconW(NIM_ADD)` registers the icon
//! with `NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP` and
//! `NOTIFYICON_VERSION_4`.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::Duration;

/// Hover copy for the tray icon with the default chord and hotkeys running.
/// The shell truncates `szTip` at 127 chars; [`tooltip_for`] is what the live
/// icon actually shows.
pub const TRAY_TOOLTIP: &str = "Zug Launcher (Alt+Space)";

/// Longest tooltip Win32 shows (`szTip` is 128 UTF-16 units, NUL included).
pub const TRAY_TOOLTIP_MAX_CHARS: usize = 127;
/// `szInfoTitle` is 64 UTF-16 units, NUL included.
pub const BALLOON_TITLE_MAX_CHARS: usize = 63;
/// `szInfo` is 256 UTF-16 units, NUL included.
pub const BALLOON_BODY_MAX_CHARS: usize = 255;

/// Tray callback message: `WM_USER + 1`.
pub const TRAY_CALLBACK_MESSAGE: u32 = 0x0401;

/// Custom message to add/remove the icon (`wparam` = visible flag).
const TRAY_SET_VISIBLE_MESSAGE: u32 = 0x0402;

/// Custom message to apply the pending tooltip.
const TRAY_SET_TOOLTIP_MESSAGE: u32 = 0x0403;

/// Custom message to pop the pending balloon.
const TRAY_BALLOON_MESSAGE: u32 = 0x0404;

/// First `NIM_ADD` attempts: the shell may still be enumerating its tray on a
/// fast logon, and a rejected `NIM_ADD` used to lose the icon for good.
pub const TRAY_ADD_ATTEMPTS: u32 = 8;
/// Delay between [`TRAY_ADD_ATTEMPTS`] attempts (≤ 400 ms, tray thread only).
pub const TRAY_ADD_RETRY_DELAY: Duration = Duration::from_millis(50);

/// Hover copy for a live icon: the configured launcher chord plus the pause
/// state, clamped to what the shell will display.
///
/// `chord` is `config.toml`'s launcher hotkey (`Alt+Space` by default). An
/// empty, `none` or `off` chord means "no launcher hotkey", and the tooltip
/// then just names the app instead of promising a dead chord.
pub fn tooltip_for(chord: &str, paused: bool) -> String {
    let chord = chord.trim();
    let has_chord = !chord.is_empty()
        && !chord.eq_ignore_ascii_case("none")
        && !chord.eq_ignore_ascii_case("off");
    let mut text = if has_chord {
        format!("Zug Launcher ({chord})")
    } else {
        "Zug Launcher".to_owned()
    };
    if paused {
        text.push_str(" — hotkeys paused");
    }
    clamp_chars(&text, TRAY_TOOLTIP_MAX_CHARS)
}

/// Truncates `text` so its **UTF-16** encoding fits in `max_units` code units
/// (never splits a surrogate pair, never panics).
///
/// Win32 sizes these tray fields in `WCHAR`s, not in Rust `char`s: counting
/// `chars` let 127 non-BMP characters encode to 254 units and overran `szTip`
/// (`szInfoTitle`/`szInfo` the same way), which also left no room for the
/// terminating NUL — `Shell_NotifyIconW` then read past the field. The `max`
/// arguments below are already "units that fit next to the NUL".
pub fn clamp_chars(text: &str, max_units: usize) -> String {
    clamp_utf16_units(text, max_units)
}

/// [`clamp_chars`] by its real meaning: truncate to `max_units` UTF-16 units.
pub fn clamp_utf16_units(text: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let width = ch.len_utf16();
        if used + width > max_units {
            break;
        }
        used += width;
        out.push(ch);
    }
    out
}

/// Copies `text` into a fixed `WCHAR` field, clamped by UTF-16 units so the
/// last unit always stays NUL and a surrogate pair is never split.
#[cfg(windows)]
fn write_wide_field(field: &mut [u16], text: &str, max_units: usize) {
    if field.is_empty() {
        return;
    }
    let capacity = max_units.min(field.len() - 1);
    let mut written = 0usize;
    for unit in clamp_utf16_units(text, capacity).encode_utf16() {
        if written >= capacity {
            break;
        }
        field[written] = unit;
        written += 1;
    }
    field[written] = 0;
}

/// Icon uid inside the helper window (one icon per host).
const TRAY_UID: u32 = 1;

/// `NIN_KEYSELECT` (keyboard select on the tray icon) is not re-exported by
/// windows-rs; `NIN_SELECT` is (`0x0400`).
const NIN_KEYSELECT: u32 = 1;

/// The bundled Zug icon (multi-size ICO with PNG entries).
const ZUG_ICO: &[u8] = include_bytes!("../../../../assets/zug.ico");

/// What a tray click means for the shell poll loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayAction {
    /// Left-click (or Open Zug): show the launcher on root search.
    Open,
    /// Quick AI menu item.
    AiChat,
    /// Settings menu item.
    Settings,
    /// Pause/resume hotkeys (checkmarked when paused).
    PauseHotkeys,
    /// Run the launcher's `Check for Updates` command.
    CheckForUpdates,
    /// Quit Zug.
    Quit,
}

impl TrayAction {
    /// Every action, in menu order.
    pub const ALL: [Self; 6] = [
        Self::Open,
        Self::AiChat,
        Self::Settings,
        Self::PauseHotkeys,
        Self::CheckForUpdates,
        Self::Quit,
    ];

    /// Native menu label, verbatim (brief order).
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open Zug",
            Self::AiChat => "Quick AI",
            Self::Settings => "Settings",
            Self::PauseHotkeys => "Pause Hotkeys",
            Self::CheckForUpdates => "Check for Updates",
            Self::Quit => "Quit Zug",
        }
    }

    /// The pause item's label follows the state, so the label and the
    /// checkmark can never disagree with the shell's paused flag.
    pub fn pause_label(paused: bool) -> &'static str {
        if paused {
            "Resume Hotkeys"
        } else {
            "Pause Hotkeys"
        }
    }

    /// Stable id.
    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::AiChat => "quick-ai",
            Self::Settings => "settings",
            Self::PauseHotkeys => "pause-hotkeys",
            Self::CheckForUpdates => "check-for-updates",
            Self::Quit => "quit",
        }
    }

    /// Win32 menu item id (1-based; 0 is reserved).
    pub fn menu_id(self) -> u32 {
        match self {
            Self::Open => 1,
            Self::AiChat => 2,
            Self::Settings => 3,
            Self::PauseHotkeys => 4,
            Self::CheckForUpdates => 5,
            Self::Quit => 6,
        }
    }

    /// Win32 menu item id back to an action. `None` for separators /
    /// cancelled menus.
    pub fn from_menu_id(id: u32) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|action| action.menu_id() == id)
    }
}

// ── ICO parsing (pure, cross-platform) ──

/// One decoded ICO entry (owned image bytes, usually a PNG).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IcoImage {
    /// Width in pixels (0-encoded 256 is normalised to 256).
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Raw image bytes for this entry.
    pub bytes: Box<[u8]>,
}

/// All entries in an ICO resource, in file order. Invalid/truncated bytes
/// yield an empty vec.
pub fn parse_ico_images(data: &[u8]) -> Vec<IcoImage> {
    let count = data
        .get(4..6)
        .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
        .unwrap_or(0);
    let mut images = Vec::with_capacity(count.min(32));
    for index in 0..count {
        let entry_start = 6 + index * 16;
        let Some(entry) = data.get(entry_start..entry_start + 16) else {
            break;
        };
        let width = if entry[0] == 0 {
            256
        } else {
            u32::from(entry[0])
        };
        let height = if entry[1] == 0 {
            256
        } else {
            u32::from(entry[1])
        };
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let Some(end) = offset.checked_add(size) else {
            continue;
        };
        let Some(bytes) = data.get(offset..end) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        images.push(IcoImage {
            width,
            height,
            bytes: bytes.into(),
        });
    }
    images
}

/// The 32x32 entry if present, otherwise the largest entry <= 48px.
pub fn find_ico_image(data: &[u8]) -> Option<IcoImage> {
    let images = parse_ico_images(data);
    if let Some(found) = images
        .iter()
        .find(|image| image.width == 32 && image.height == 32)
    {
        return Some(found.clone());
    }
    images
        .into_iter()
        .filter(|image| image.width <= 48 && image.height <= 48)
        .max_by_key(|image| (image.width, image.height))
}

// ── Host ──

/// The shell-side handle for the tray thread. Cheap to query; real Win32
/// ownership lives on the `"zug-tray-host"` thread.
pub struct TrayHost {
    receiver: Mutex<mpsc::Receiver<TrayAction>>,
    hwnd: isize,
    thread: Option<std::thread::JoinHandle<()>>,
    visible: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    /// Current hover copy (the tray thread reads it for every `NIM_ADD`,
    /// including the post-Explorer-restart re-add).
    tooltip: Arc<Mutex<String>>,
    /// Balloon to pop on the tray thread: `(title, body)`.
    balloon: Arc<Mutex<Option<(String, String)>>>,
    stub: bool,
}

impl TrayHost {
    /// Starts the tray host (real thread on Windows, stub in lab/dry-run
    /// or on non-Windows builds). `visible` is the initial
    /// `show_in_system_tray` value.
    pub fn start(visible: bool) -> Self {
        if zug_platform::lab_mode() || zug_platform::dry_run_enabled() {
            return Self::stub(visible);
        }
        #[cfg(not(windows))]
        {
            Self::stub(visible)
        }
        #[cfg(windows)]
        {
            Self::start_windows(visible)
        }
    }

    fn stub(visible: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        // Dropping `tx` immediately makes `try_recv` map `Disconnected` to
        // `None`, exactly like "no click has arrived yet".
        drop(tx);
        Self {
            receiver: Mutex::new(rx),
            hwnd: 0,
            thread: None,
            visible: Arc::new(AtomicBool::new(visible)),
            paused: Arc::new(AtomicBool::new(false)),
            tooltip: Arc::new(Mutex::new(TRAY_TOOLTIP.to_owned())),
            balloon: Arc::new(Mutex::new(None)),
            stub: true,
        }
    }

    /// One queued tray action, if any. `None` for stubs and when empty.
    pub fn try_recv(&self) -> Option<TrayAction> {
        self.receiver.lock().ok().and_then(|rx| rx.try_recv().ok())
    }

    /// Adds/removes the icon on the tray thread via a posted message.
    pub fn set_visible(&self, visible: bool) {
        self.visible.store(visible, Ordering::Relaxed);
        if self.stub {
            return;
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            if self.hwnd != 0 {
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(self.hwnd as *mut _)),
                        TRAY_SET_VISIBLE_MESSAGE,
                        WPARAM(if visible { 1 } else { 0 }),
                        LPARAM(0),
                    )
                };
            }
        }
        #[cfg(not(windows))]
        {
            let _ = visible;
        }
    }

    /// Records the paused flag (the next context menu checkmarks
    /// "Pause Hotkeys" from this value). No OS call needed — pair it with
    /// [`TrayHost::set_tooltip`] so the hover copy matches the menu label.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// Applies new hover copy (clamped to the shell's 127-char limit).
    ///
    /// The host stores it before posting, so an `NIM_ADD` retry or the
    /// post-Explorer-restart re-add always uses the latest text.
    pub fn set_tooltip(&self, tooltip: &str) {
        let clamped = clamp_chars(tooltip, TRAY_TOOLTIP_MAX_CHARS);
        if let Ok(mut guard) = self.tooltip.lock() {
            if *guard == clamped {
                return;
            }
            *guard = clamped;
        }
        if self.stub {
            return;
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            if self.hwnd != 0 {
                // SAFETY: the message carries no pointers; the tray thread
                // reads the tooltip from the shared mutex.
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(self.hwnd as *mut _)),
                        TRAY_SET_TOOLTIP_MESSAGE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
        }
    }

    /// The tooltip the icon currently shows (or would show on the next add).
    pub fn tooltip(&self) -> String {
        self.tooltip
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Pops a `NIF_INFO` balloon from the tray icon.
    ///
    /// Used for the boot hotkey-conflict notice instead of force-showing the
    /// launcher. A stub host (lab/dry-run) records the request and makes no
    /// OS call; the tray thread adds the icon first if it is not up yet.
    pub fn show_balloon(&self, title: &str, body: &str) {
        let request = (
            clamp_chars(title, BALLOON_TITLE_MAX_CHARS),
            clamp_chars(body, BALLOON_BODY_MAX_CHARS),
        );
        if let Ok(mut guard) = self.balloon.lock() {
            *guard = Some(request);
        }
        if self.stub {
            return;
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            if self.hwnd != 0 {
                // SAFETY: the message carries no pointers; the tray thread
                // reads the balloon text from the shared mutex.
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(self.hwnd as *mut _)),
                        TRAY_BALLOON_MESSAGE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
        }
    }

    /// The balloon waiting to be shown (last request wins), if any.
    pub fn pending_balloon(&self) -> Option<(String, String)> {
        self.balloon.lock().ok().and_then(|guard| guard.clone())
    }

    /// Whether the icon is currently requested visible.
    pub fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }

    /// Whether hotkeys are currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// `true` for the lab/dry-run/non-Windows no-op host.
    pub fn is_stub(&self) -> bool {
        self.stub
    }

    #[cfg(windows)]
    fn start_windows(visible: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let visible_state = Arc::new(AtomicBool::new(visible));
        let paused_state = Arc::new(AtomicBool::new(false));
        let tooltip_state = Arc::new(Mutex::new(TRAY_TOOLTIP.to_owned()));
        let balloon_state: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_visible = Arc::clone(&visible_state);
        let thread_paused = Arc::clone(&paused_state);
        let thread_tooltip = Arc::clone(&tooltip_state);
        let thread_balloon = Arc::clone(&balloon_state);
        let handle = std::thread::Builder::new()
            .name("zug-tray-host".to_owned())
            .spawn(move || {
                tray_thread_main(
                    tx,
                    thread_paused,
                    thread_visible,
                    thread_tooltip,
                    thread_balloon,
                    ready_tx,
                );
            });
        let (hwnd, thread) = match handle {
            Ok(handle) => {
                let hwnd = ready_rx.recv().unwrap_or(0);
                (hwnd, Some(handle))
            }
            Err(_) => (0, None),
        };
        let stub = thread.is_none();
        Self {
            receiver: Mutex::new(rx),
            hwnd,
            thread,
            visible: visible_state,
            paused: paused_state,
            tooltip: tooltip_state,
            balloon: balloon_state,
            stub,
        }
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        if self.stub {
            return;
        }
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
            if self.hwnd != 0 {
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(self.hwnd as *mut _)),
                        WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
        }
        if let Some(handle) = self.thread.take() {
            // Never join ourselves (Drop could in principle run on the
            // tray thread; it normally runs on the shell thread).
            if std::thread::current().id() != handle.thread().id() {
                let _ = handle.join();
            }
        }
        self.hwnd = 0;
    }
}

// ── Win32 implementation (Windows only) ──

/// This executable's module handle. Declared by hand (like
/// `desktop_hooks::module_instance`): `zug-app` does not enable the
/// `Win32_System_LibraryLoader` feature, and kernel32 is linked anyway.
#[cfg(windows)]
fn module_instance() -> *mut std::ffi::c_void {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> isize;
    }
    // SAFETY: NULL asks for this executable's module handle; no ownership
    // side effects.
    unsafe { GetModuleHandleW(std::ptr::null()) as *mut std::ffi::c_void }
}

#[cfg(windows)]
struct TrayThreadState {
    sender: mpsc::Sender<TrayAction>,
    paused: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    tooltip: Arc<Mutex<String>>,
    balloon: Arc<Mutex<Option<(String, String)>>>,
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    taskbar_created_msg: u32,
}

#[cfg(windows)]
thread_local! {
    static TRAY_THREAD_STATE: std::cell::RefCell<Option<TrayThreadState>> =
        const { std::cell::RefCell::new(None) };
    /// Whether `Shell_NotifyIconW(NIM_ADD)` currently owns an icon. A
    /// `NIM_MODIFY` (tooltip/balloon) only lands on an icon that exists, so
    /// the balloon path retries the add when Explorer restarted under us.
    static TRAY_ICON_ADDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Everything the window proc needs, cloned out of the thread-local so the
/// proc never holds a `RefCell` borrow across a menu pump or an OS call.
#[cfg(windows)]
#[derive(Clone)]
struct TrayStateSnapshot {
    sender: mpsc::Sender<TrayAction>,
    paused: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    tooltip: Arc<Mutex<String>>,
    balloon: Arc<Mutex<Option<(String, String)>>>,
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    taskbar_created_msg: u32,
}

#[cfg(windows)]
fn tray_state_clone() -> Option<TrayStateSnapshot> {
    TRAY_THREAD_STATE.with(|cell| {
        let guard = cell.try_borrow().ok()?;
        let state = guard.as_ref()?;
        Some(TrayStateSnapshot {
            sender: state.sender.clone(),
            paused: Arc::clone(&state.paused),
            visible: Arc::clone(&state.visible),
            tooltip: Arc::clone(&state.tooltip),
            balloon: Arc::clone(&state.balloon),
            hicon: state.hicon,
            taskbar_created_msg: state.taskbar_created_msg,
        })
    })
}

/// The tooltip text the tray thread should use right now.
#[cfg(windows)]
fn current_tooltip(tooltip: &Mutex<String>) -> String {
    tooltip
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_else(|_| TRAY_TOOLTIP.to_owned())
}

/// The pending balloon, taken out of the shared slot (last request wins).
#[cfg(windows)]
fn take_balloon(balloon: &Mutex<Option<(String, String)>>) -> Option<(String, String)> {
    balloon.lock().ok().and_then(|mut guard| guard.take())
}

/// Adds the icon with `tooltip` and remembers whether it landed.
#[cfg(windows)]
fn try_add_tray_icon(
    hwnd: windows::Win32::Foundation::HWND,
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    tooltip: &Mutex<String>,
) -> bool {
    let added = add_tray_icon_windows(hwnd, hicon, &current_tooltip(tooltip));
    TRAY_ICON_ADDED.with(|cell| cell.set(added));
    added
}

/// Sends `action` over the channel owned by the tray thread.
#[cfg(windows)]
fn send_tray_action(action: TrayAction) {
    if let Some(state) = tray_state_clone() {
        let _ = state.sender.send(action);
    }
}

/// Creates the tray `HICON` from the 32x32 PNG in `zug.ico`, falling back
/// to the stock application icon.
///
/// Returns the handle and whether this process **owns** it. The stock
/// `LoadIconW(None, IDI_APPLICATION)` handle is shared by the system and must
/// never be passed to `DestroyIcon`; only `CreateIconFromResourceEx` produces
/// a handle the tray thread may destroy.
#[cfg(windows)]
fn create_hicon_windows() -> (windows::Win32::UI::WindowsAndMessaging::HICON, bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, LoadIconW, IDI_APPLICATION, LR_DEFAULTCOLOR,
    };
    if let Some(image) = find_ico_image(ZUG_ICO) {
        // SAFETY: `image.bytes` is a live valid ICO/PNG buffer for the
        // duration of the call; `ficon=true` selects an icon resource.
        let created = unsafe {
            CreateIconFromResourceEx(
                &image.bytes,
                true,
                0x0003_0000,
                image.width as i32,
                image.height as i32,
                LR_DEFAULTCOLOR,
            )
        };
        if let Ok(hicon) = created {
            if !hicon.0.is_null() {
                return (hicon, true);
            }
        }
    }
    // SAFETY: `None`/`IDI_APPLICATION` needs no live storage. The returned
    // handle is shared, hence `owned = false`.
    (
        unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() },
        false,
    )
}

#[cfg(windows)]
fn add_tray_icon_windows(
    hwnd: windows::Win32::Foundation::HWND,
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    tooltip: &str,
) -> bool {
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_SETVERSION, NOTIFYICONDATAW,
        NOTIFYICON_VERSION_4,
    };
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY_CALLBACK_MESSAGE,
        hIcon: hicon,
        ..Default::default()
    };
    write_wide_field(&mut data.szTip, tooltip, TRAY_TOOLTIP_MAX_CHARS);
    // SAFETY: `data` is valid out-storage and outlives the call; the
    // handle is validated by Win32.
    let added = unsafe { windows::Win32::UI::Shell::Shell_NotifyIconW(NIM_ADD, &data as *const _) }
        .as_bool();
    if added {
        let mut version = data;
        version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: same struct/handle as above.
        let _ = unsafe {
            windows::Win32::UI::Shell::Shell_NotifyIconW(NIM_SETVERSION, &version as *const _)
        };
    }
    added
}

/// `NIM_MODIFY` with the current hover copy (`NIF_TIP | NIF_SHOWTIP`).
///
/// A no-icon-yet call just returns `false`: the tray thread retries the add
/// on the next balloon/visible request.
#[cfg(windows)]
fn update_tray_tooltip_windows(hwnd: windows::Win32::Foundation::HWND, tooltip: &str) -> bool {
    use windows::Win32::UI::Shell::{NIF_SHOWTIP, NIF_TIP, NIM_MODIFY, NOTIFYICONDATAW};
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_TIP | NIF_SHOWTIP,
        ..Default::default()
    };
    write_wide_field(&mut data.szTip, tooltip, TRAY_TOOLTIP_MAX_CHARS);
    // SAFETY: `data` outlives the call; the handle is validated by Win32.
    unsafe { windows::Win32::UI::Shell::Shell_NotifyIconW(NIM_MODIFY, &data as *const _) }.as_bool()
}

/// `NIM_MODIFY` with `NIF_INFO`: the one-shot balloon (hotkey conflict notice).
#[cfg(windows)]
fn show_balloon_windows(hwnd: windows::Win32::Foundation::HWND, title: &str, body: &str) -> bool {
    use windows::Win32::UI::Shell::{NIF_INFO, NIIF_INFO, NIM_MODIFY, NOTIFYICONDATAW};
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    write_wide_field(&mut data.szInfoTitle, title, BALLOON_TITLE_MAX_CHARS);
    write_wide_field(&mut data.szInfo, body, BALLOON_BODY_MAX_CHARS);
    // SAFETY: `data` outlives the call; the handle is validated by Win32.
    unsafe { windows::Win32::UI::Shell::Shell_NotifyIconW(NIM_MODIFY, &data as *const _) }.as_bool()
}

#[cfg(windows)]
fn remove_tray_icon_windows(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::Shell::{NIM_DELETE, NOTIFYICONDATAW};
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    // SAFETY: `data` outlives the call; the handle is validated by Win32.
    unsafe { windows::Win32::UI::Shell::Shell_NotifyIconW(NIM_DELETE, &data as *const _) }.as_bool()
}

#[cfg(windows)]
fn is_left_click(code: u32) -> bool {
    use windows::Win32::UI::Shell::NIN_SELECT;
    use windows::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDBLCLK, WM_LBUTTONUP};
    matches!(
        code,
        WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_SELECT | NIN_KEYSELECT
    )
}

#[cfg(windows)]
fn is_right_click(code: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{WM_CONTEXTMENU, WM_RBUTTONUP};
    matches!(code, WM_RBUTTONUP | WM_CONTEXTMENU)
}

/// Shows the native context menu and returns the chosen action, if any.
/// Must be called without holding `TRAY_THREAD_STATE` (the popup pumps
/// messages).
#[cfg(windows)]
fn show_tray_menu(hwnd: windows::Win32::Foundation::HWND, paused: bool) -> Option<TrayAction> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CheckMenuItem, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW,
        SetForegroundWindow, TrackPopupMenu, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
    };
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    if menu.is_invalid() {
        return None;
    }
    // Menu order: Open Zug, Quick AI, Settings, separator, Pause/Resume
    // Hotkeys (checked when paused), Check for Updates, separator, Quit Zug.
    let mut ok = true;
    for action in [TrayAction::Open, TrayAction::AiChat, TrayAction::Settings] {
        let utf16: Vec<u16> = action.label().encode_utf16().chain([0]).collect();
        if ok
            && unsafe {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    action.menu_id() as usize,
                    PCWSTR(utf16.as_ptr()),
                )
            }
            .is_err()
        {
            ok = false;
        }
    }
    if ok && unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }.is_err() {
        ok = false;
    }
    {
        // The label follows the state: "Pause Hotkeys" while running,
        // "Resume Hotkeys" while paused (the checkmark says the same thing).
        let utf16: Vec<u16> = TrayAction::pause_label(paused)
            .encode_utf16()
            .chain([0])
            .collect();
        if ok
            && unsafe {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    TrayAction::PauseHotkeys.menu_id() as usize,
                    PCWSTR(utf16.as_ptr()),
                )
            }
            .is_err()
        {
            ok = false;
        }
        let check = if paused { MF_CHECKED } else { MF_UNCHECKED };
        let _ = unsafe { CheckMenuItem(menu, TrayAction::PauseHotkeys.menu_id(), check.0) };
    }
    {
        let utf16: Vec<u16> = TrayAction::CheckForUpdates
            .label()
            .encode_utf16()
            .chain([0])
            .collect();
        if ok
            && unsafe {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    TrayAction::CheckForUpdates.menu_id() as usize,
                    PCWSTR(utf16.as_ptr()),
                )
            }
            .is_err()
        {
            ok = false;
        }
    }
    if ok && unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }.is_err() {
        ok = false;
    }
    {
        let utf16: Vec<u16> = TrayAction::Quit.label().encode_utf16().chain([0]).collect();
        if ok
            && unsafe {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    TrayAction::Quit.menu_id() as usize,
                    PCWSTR(utf16.as_ptr()),
                )
            }
            .is_err()
        {
            ok = false;
        }
    }
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    // SAFETY: `hwnd` is the tray helper window on this thread.
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        )
    };
    // Required after TPM_RETURNCMD so the menu dismisses correctly.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
    let _ = unsafe { DestroyMenu(menu) };
    if !ok {
        return None;
    }
    TrayAction::from_menu_id(cmd.0 as u32)
}

/// Tray helper window procedure.
#[cfg(windows)]
unsafe extern "system" fn tray_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, DestroyWindow, PostQuitMessage, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP,
    };
    if let Some(state) = tray_state_clone() {
        if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
            // Explorer restarted (or the tray was rebuilt): re-add the icon
            // if it should be visible. Only a top-level window ever receives
            // this broadcast, which is why the helper window is not
            // message-only.
            if state.visible.load(Ordering::Relaxed) {
                let _ = try_add_tray_icon(hwnd, state.hicon, &state.tooltip);
            }
            return LRESULT(0);
        }
        if msg == TRAY_CALLBACK_MESSAGE {
            let code = (lparam.0 as u32) & 0xffff;
            if is_left_click(code) {
                let _ = state.sender.send(TrayAction::Open);
                return LRESULT(0);
            }
            if is_right_click(code) {
                let paused_now = state.paused.load(Ordering::Relaxed);
                if let Some(action) = show_tray_menu(hwnd, paused_now) {
                    let _ = state.sender.send(action);
                }
                return LRESULT(0);
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
    }
    match msg {
        WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
            send_tray_action(TrayAction::Open);
            LRESULT(0)
        }
        WM_RBUTTONUP | WM_CONTEXTMENU => {
            if let Some(state) = tray_state_clone() {
                if let Some(action) = show_tray_menu(hwnd, state.paused.load(Ordering::Relaxed)) {
                    send_tray_action(action);
                }
            }
            LRESULT(0)
        }
        TRAY_SET_VISIBLE_MESSAGE => {
            let want_visible = (wparam.0 & 1) != 0;
            if let Some(state) = tray_state_clone() {
                state.visible.store(want_visible, Ordering::Relaxed);
                if want_visible {
                    let _ = try_add_tray_icon(hwnd, state.hicon, &state.tooltip);
                } else {
                    let _ = remove_tray_icon_windows(hwnd);
                    TRAY_ICON_ADDED.with(|cell| cell.set(false));
                }
            }
            LRESULT(0)
        }
        TRAY_SET_TOOLTIP_MESSAGE => {
            if let Some(state) = tray_state_clone() {
                let tip = current_tooltip(&state.tooltip);
                if TRAY_ICON_ADDED.with(std::cell::Cell::get) {
                    let _ = update_tray_tooltip_windows(hwnd, &tip);
                }
            }
            LRESULT(0)
        }
        TRAY_BALLOON_MESSAGE => {
            if let Some(state) = tray_state_clone() {
                // A balloon rides the icon, so a hidden (or Explorer-restarted)
                // icon is re-added before the notice is posted.
                if !TRAY_ICON_ADDED.with(std::cell::Cell::get) {
                    let _ = try_add_tray_icon(hwnd, state.hicon, &state.tooltip);
                }
                if let Some((title, body)) = take_balloon(&state.balloon) {
                    let _ = show_balloon_windows(hwnd, &title, &body);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = remove_tray_icon_windows(hwnd);
            TRAY_ICON_ADDED.with(|cell| cell.set(false));
            // SAFETY: `hwnd` is the window this proc belongs to.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: posts WM_QUIT to this thread's queue.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The `"zug-tray-host"` thread body: register, create the helper window,
/// optionally add the icon, then pump messages until `WM_QUIT`.
#[cfg(windows)]
fn tray_thread_main(
    sender: mpsc::Sender<TrayAction>,
    paused: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    tooltip: Arc<Mutex<String>>,
    balloon: Arc<Mutex<Option<(String, String)>>>,
    ready: mpsc::Sender<isize>,
) {
    use windows::core::w;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyIcon, DispatchMessageW, GetMessageW, RegisterClassW,
        RegisterWindowMessageW, TranslateMessage, UnregisterClassW, MSG, WINDOW_EX_STYLE,
        WINDOW_STYLE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    let instance = HINSTANCE(module_instance());
    let class = WNDCLASSW {
        lpfnWndProc: Some(tray_wndproc),
        hInstance: instance,
        lpszClassName: w!("ZugTrayHostWindow"),
        ..Default::default()
    };
    // SAFETY: `class` points at live storage, names our own proc/class,
    // and is copied by user32.
    let atom = unsafe { RegisterClassW(&class) };
    // 1410 (ERROR_CLASS_ALREADY_EXISTS): another host in this process
    // already registered it; proceed with the existing class.
    let already = unsafe { windows::Win32::Foundation::GetLastError() }.0 == 1410;
    if atom == 0 && !already {
        let _ = ready.send(0);
        return;
    }
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let (hicon, hicon_owned) = create_hicon_windows();
    TRAY_THREAD_STATE.with(|cell| {
        *cell.borrow_mut() = Some(TrayThreadState {
            sender,
            paused: Arc::clone(&paused),
            visible: Arc::clone(&visible),
            tooltip: Arc::clone(&tooltip),
            balloon: Arc::clone(&balloon),
            hicon,
            taskbar_created_msg,
        });
    });
    // Hidden **top-level** window: `WS_EX_TOOLWINDOW` keeps it out of the
    // taskbar and Alt+Tab, `WS_EX_NOACTIVATE` keeps it from ever taking
    // focus, and the absent `HWND_MESSAGE` parent is what lets
    // `WM_TASKBARCREATED` (a broadcast, never delivered to message-only
    // windows) arrive here.
    let ex_style = WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0);
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            w!("ZugTrayHostWindow"),
            w!("Zug Tray Host"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    };
    let hwnd = match hwnd {
        Ok(hwnd) => hwnd,
        Err(_) => {
            TRAY_THREAD_STATE.with(|cell| {
                *cell.borrow_mut() = None;
            });
            // Only a handle this process created may be destroyed: the stock
            // `IDI_APPLICATION` icon is shared with every other process.
            if hicon_owned && !hicon.0.is_null() {
                let _ = unsafe { DestroyIcon(hicon) };
            }
            let _ = ready.send(0);
            return;
        }
    };
    let _ = ready.send(hwnd.0 as isize);
    if visible.load(Ordering::Relaxed) {
        // The shell's tray may still be enumerating right after logon, and a
        // rejected `NIM_ADD` used to lose the icon until the next Explorer
        // restart. Retry briefly on this thread (never on the shell thread).
        for attempt in 0..TRAY_ADD_ATTEMPTS {
            if try_add_tray_icon(hwnd, hicon, &tooltip) {
                break;
            }
            if attempt + 1 < TRAY_ADD_ATTEMPTS {
                std::thread::sleep(TRAY_ADD_RETRY_DELAY);
            }
        }
    }
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is valid storage; GetMessageW blocks until a
        // message arrives and returns 0 on WM_QUIT.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: `msg` was filled by GetMessageW above.
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    let _ = remove_tray_icon_windows(hwnd);
    TRAY_ICON_ADDED.with(|cell| cell.set(false));
    if hicon_owned && !hicon.0.is_null() {
        // SAFETY: `hicon_owned` is true only for a handle from
        // `CreateIconFromResourceEx`; it is destroyed exactly once, here. The
        // `LoadIconW` fallback is a shared system icon and is left alone.
        let _ = unsafe { DestroyIcon(hicon) };
    }
    TRAY_THREAD_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    let _ = unsafe { UnregisterClassW(w!("ZugTrayHostWindow"), Some(instance)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_ico(entries: &[(u8, u8, &[u8])]) -> Vec<u8> {
        let count = entries.len() as u16;
        let mut data = Vec::new();
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&count.to_le_bytes());
        let mut images: Vec<u8> = Vec::new();
        let mut offset = 6 + entries.len() * 16;
        for (width, height, bytes) in entries {
            data.push(*width);
            data.push(*height);
            data.push(0);
            data.push(0);
            data.extend_from_slice(&1u16.to_le_bytes());
            data.extend_from_slice(&32u16.to_le_bytes());
            data.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            data.extend_from_slice(&(offset as u32).to_le_bytes());
            images.extend_from_slice(bytes);
            offset += bytes.len();
        }
        data.extend_from_slice(&images);
        data
    }

    #[test]
    fn tray_action_labels_and_menu_ids_are_stable() {
        assert_eq!(TrayAction::ALL.len(), 6);
        let labels: Vec<&str> = TrayAction::ALL.iter().map(|a| a.label()).collect();
        assert_eq!(
            labels,
            vec![
                "Open Zug",
                "Quick AI",
                "Settings",
                "Pause Hotkeys",
                "Check for Updates",
                "Quit Zug"
            ]
        );
        let ids: Vec<&str> = TrayAction::ALL.iter().map(|a| a.id()).collect();
        assert_eq!(
            ids,
            vec![
                "open",
                "quick-ai",
                "settings",
                "pause-hotkeys",
                "check-for-updates",
                "quit"
            ]
        );
        for action in TrayAction::ALL {
            assert_eq!(TrayAction::from_menu_id(action.menu_id()), Some(action));
        }
        assert_eq!(TrayAction::from_menu_id(0), None);
        assert_eq!(TrayAction::from_menu_id(99), None);
        // Quit stays the last item (and the last menu id) whatever is added
        // above it, so a stale id can never quit the app.
        assert_eq!(TrayAction::Quit.menu_id(), TrayAction::ALL.len() as u32);
        assert_eq!(TrayAction::ALL[TrayAction::ALL.len() - 1], TrayAction::Quit);
        assert_eq!(TRAY_TOOLTIP, "Zug Launcher (Alt+Space)");
        assert_eq!(TRAY_CALLBACK_MESSAGE, 0x0401);
    }

    #[test]
    fn tray_tooltip_follows_chord_and_pause_state() {
        // Default chord, running: exactly the documented hover copy.
        assert_eq!(tooltip_for("Alt+Space", false), TRAY_TOOLTIP);
        // A rebound chord shows up live instead of the stale default.
        assert_eq!(
            tooltip_for("Ctrl+Shift+K", false),
            "Zug Launcher (Ctrl+Shift+K)"
        );
        // Paused says so, and the chord stays visible.
        assert_eq!(
            tooltip_for("Alt+Space", true),
            "Zug Launcher (Alt+Space) — hotkeys paused"
        );
        assert!(tooltip_for("Alt+Space", true).ends_with("— hotkeys paused"));
        // No launcher chord: never promise a dead hotkey.
        assert_eq!(tooltip_for("", false), "Zug Launcher");
        assert_eq!(tooltip_for("  none ", false), "Zug Launcher");
        assert_eq!(tooltip_for("OFF", false), "Zug Launcher");
        assert_eq!(tooltip_for("", true), "Zug Launcher — hotkeys paused");
        // The shell truncates at 127 chars, so we never send more.
        let long = tooltip_for(&"K".repeat(400), true);
        assert_eq!(long.chars().count(), TRAY_TOOLTIP_MAX_CHARS);
        assert_eq!(clamp_chars("short", TRAY_TOOLTIP_MAX_CHARS), "short");
        assert_eq!(clamp_chars("abcdef", 3), "abc");
        // Char-boundary safe (a multi-byte char is never split).
        assert_eq!(clamp_chars("aé€𝄞", 3), "aé€");
    }

    /// Win32 sizes the tray fields in UTF-16 units, so the clamp does too: a
    /// non-BMP character costs two units and a surrogate pair is never split.
    #[test]
    fn clamps_by_utf16_units_not_chars() {
        // `😀` is two code units: it cannot fit in a one-unit budget.
        assert_eq!(clamp_utf16_units("😀", 1), "");
        assert_eq!(clamp_utf16_units("a😀", 2), "a");
        assert_eq!(clamp_utf16_units("a😀", 3), "a😀");
        assert_eq!(clamp_utf16_units("é😀", 3), "é😀");
        // 200 astral characters are 400 units, so only 63 whole ones fit 127.
        let astral = "😀".repeat(200);
        let clamped = clamp_chars(&astral, TRAY_TOOLTIP_MAX_CHARS);
        assert!(clamped.encode_utf16().count() <= TRAY_TOOLTIP_MAX_CHARS);
        assert_eq!(clamped.chars().count(), 63);
        // A tooltip built from astral text never overruns `szTip`.
        let tooltip = tooltip_for(&astral, true);
        assert!(tooltip.encode_utf16().count() <= TRAY_TOOLTIP_MAX_CHARS);
    }

    /// A fixed `WCHAR` field always ends in NUL and never holds half a pair.
    #[cfg(windows)]
    #[test]
    fn wide_fields_stay_nul_terminated() {
        let mut field = [0xFFFF_u16; 8];
        write_wide_field(&mut field, "ab😀", 7);
        assert_eq!(&field[..5], &[b'a' as u16, b'b' as u16, 0xD83D, 0xDE00, 0]);
        assert_eq!(field[5], 0xFFFF, "untouched tail keeps its value");

        // A full budget still leaves the last unit for the NUL.
        let mut full = [0xFFFF_u16; 4];
        write_wide_field(&mut full, "abcdef", 4);
        assert_eq!(full, [b'a' as u16, b'b' as u16, b'c' as u16, 0]);

        // An empty text clears the field.
        let mut empty = [b'x' as u16; 4];
        write_wide_field(&mut empty, "", 4);
        assert_eq!(empty, [0, b'x' as u16, b'x' as u16, b'x' as u16]);
    }

    #[test]
    fn tray_pause_label_tracks_the_paused_flag() {
        assert_eq!(TrayAction::PauseHotkeys.label(), "Pause Hotkeys");
        assert_eq!(TrayAction::pause_label(false), "Pause Hotkeys");
        assert_eq!(TrayAction::pause_label(true), "Resume Hotkeys");
    }

    #[test]
    fn ico_parser_finds_the_32x32_png() {
        let image = find_ico_image(ZUG_ICO).expect("zug.ico must contain a 32x32 PNG");
        assert_eq!(image.width, 32);
        assert_eq!(image.height, 32);
        assert_eq!(&image.bytes[0..8], b"\x89PNG\r\n\x1a\n");
        let entries = parse_ico_images(ZUG_ICO);
        assert_eq!(entries.len(), 4);
        assert!(entries.iter().any(|e| e.width == 16 && e.height == 16));
        assert!(entries.iter().any(|e| e.width == 32 && e.height == 32));
        assert!(entries.iter().any(|e| e.width == 48 && e.height == 48));
        assert!(entries.iter().any(|e| e.width == 256 && e.height == 256));
    }

    #[test]
    fn ico_parser_prefers_32_then_largest_le_48() {
        let png = b"\x89PNG\r\n\x1a\npayload";
        let data = make_test_ico(&[(16, 16, png), (32, 32, png), (48, 48, png), (0, 0, png)]);
        let found = find_ico_image(&data).expect("32x32 entry");
        assert_eq!((found.width, found.height), (32, 32));
        let data = make_test_ico(&[(16, 16, png), (48, 48, png)]);
        let found = find_ico_image(&data).expect("48x48 fallback");
        assert_eq!((found.width, found.height), (48, 48));
        assert_eq!(find_ico_image(&make_test_ico(&[(0, 0, png)])), None);
        assert_eq!(find_ico_image(b"not an ico"), None);
        assert_eq!(find_ico_image(&[]), None);
    }

    #[test]
    fn lab_start_makes_zero_os_calls() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let _ = zug_platform::applied().take();

        let host = TrayHost::start(true);
        assert!(host.is_stub());
        assert!(host.is_visible());
        assert_eq!(host.try_recv(), None);
        host.set_visible(false);
        assert!(!host.is_visible());
        host.set_paused(true);
        assert!(host.is_paused());
        assert_eq!(host.try_recv(), None);
        // The stub keeps the tooltip/balloon bookkeeping the shell relies on
        // without ever touching Win32.
        assert_eq!(host.tooltip(), TRAY_TOOLTIP);
        host.set_tooltip(&tooltip_for("Ctrl+Space", true));
        assert_eq!(host.tooltip(), "Zug Launcher (Ctrl+Space) — hotkeys paused");
        host.show_balloon("Alt+Space is already in use", "Rebind in Settings");
        assert_eq!(
            host.pending_balloon(),
            Some((
                "Alt+Space is already in use".to_owned(),
                "Rebind in Settings".to_owned()
            ))
        );

        assert!(
            zug_platform::log().is_empty(),
            "lab start must not log OS intents: {:?}",
            zug_platform::log().entries()
        );
        assert!(
            zug_platform::applied().is_empty(),
            "lab start must not apply OS calls"
        );
        drop(host);
        assert!(zug_platform::log().is_empty());
        assert!(zug_platform::applied().is_empty());

        let host = TrayHost::start(false);
        assert!(host.is_stub());
        assert!(!host.is_visible());
        assert!(zug_platform::log().is_empty());
        drop(host);

        zug_platform::set_lab_mode(prior_flag);
        zug_platform::log().clear();
        let _ = zug_platform::applied().take();
    }
}
