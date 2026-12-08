//! Real Windows system-tray host (Hidden Icons surface).
//!
//! Unlike the platform tray wrapper ([`zug_platform::tray`]) which only
//! adds an icon to the launcher's own visible window, this owns a dedicated
//! hidden message window on its own thread (`"zug-tray-host"`) so the icon
//! survives the launcher window being hidden, re-adds itself after Explorer
//! restarts (`WM_TASKBARCREATED`), and can show a native context menu.
//!
//! * Left-click / `NIN_SELECT` sends [`TrayAction::Open`] over an
//!   `mpsc` channel the shell polls via [`TrayHost::try_recv`].
//! * Right-click shows the native Win32 popup (Open Zug / Quick AI /
//!   Settings / Pause Hotkeys / Quit Zug).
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

/// Hover copy for the tray icon (shell truncates at 127 chars).
pub const TRAY_TOOLTIP: &str = "Zug Launcher (Alt+Space)";

/// Tray callback message: `WM_USER + 1`.
pub const TRAY_CALLBACK_MESSAGE: u32 = 0x0401;

/// Custom message to add/remove the icon (`wparam` = visible flag).
const TRAY_SET_VISIBLE_MESSAGE: u32 = 0x0402;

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
    /// Quit Zug.
    Quit,
}

impl TrayAction {
    /// Every action, in menu order.
    pub const ALL: [Self; 5] = [
        Self::Open,
        Self::AiChat,
        Self::Settings,
        Self::PauseHotkeys,
        Self::Quit,
    ];

    /// Native menu label, verbatim (brief order).
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open Zug",
            Self::AiChat => "Quick AI",
            Self::Settings => "Settings",
            Self::PauseHotkeys => "Pause Hotkeys",
            Self::Quit => "Quit Zug",
        }
    }

    /// Stable id.
    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::AiChat => "quick-ai",
            Self::Settings => "settings",
            Self::PauseHotkeys => "pause-hotkeys",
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
            Self::Quit => 5,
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
    /// "Pause Hotkeys" from this value). No OS call needed.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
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
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_visible = Arc::clone(&visible_state);
        let thread_paused = Arc::clone(&paused_state);
        let handle = std::thread::Builder::new()
            .name("zug-tray-host".to_owned())
            .spawn(move || {
                tray_thread_main(tx, thread_paused, thread_visible, ready_tx);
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
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    taskbar_created_msg: u32,
}

#[cfg(windows)]
thread_local! {
    static TRAY_THREAD_STATE: std::cell::RefCell<Option<TrayThreadState>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
type TrayStateSnapshot = (
    mpsc::Sender<TrayAction>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    windows::Win32::UI::WindowsAndMessaging::HICON,
    u32,
);

fn tray_state_clone() -> Option<TrayStateSnapshot> {
    TRAY_THREAD_STATE.with(|cell| {
        let guard = cell.try_borrow().ok()?;
        let state = guard.as_ref()?;
        Some((
            state.sender.clone(),
            Arc::clone(&state.paused),
            Arc::clone(&state.visible),
            state.hicon,
            state.taskbar_created_msg,
        ))
    })
}

/// Sends `action` over the channel owned by the tray thread.
#[cfg(windows)]
fn send_tray_action(action: TrayAction) {
    if let Some((sender, _, _, _, _)) = tray_state_clone() {
        let _ = sender.send(action);
    }
}

/// Creates the tray `HICON` from the 32x32 PNG in `zug.ico`, falling back
/// to the stock application icon.
#[cfg(windows)]
fn create_hicon_windows() -> windows::Win32::UI::WindowsAndMessaging::HICON {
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
                return hicon;
            }
        }
    }
    // SAFETY: `None`/`IDI_APPLICATION` needs no live storage.
    unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() }
}

#[cfg(windows)]
fn add_tray_icon_windows(
    hwnd: windows::Win32::Foundation::HWND,
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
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
    let tip: Vec<u16> = TRAY_TOOLTIP.encode_utf16().chain([0]).collect();
    for (index, unit) in tip.iter().copied().take(data.szTip.len()).enumerate() {
        data.szTip[index] = unit;
    }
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
    // Menu order per brief: Open Zug, Quick AI, Settings, separator,
    // Pause Hotkeys (checked when paused), separator, Quit Zug.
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
        let utf16: Vec<u16> = TrayAction::PauseHotkeys
            .label()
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
    if let Some((sender, paused, visible, hicon, taskbar_created_msg)) = tray_state_clone() {
        if taskbar_created_msg != 0 && msg == taskbar_created_msg {
            // Explorer restarted: re-add the icon if it should be visible.
            if visible.load(Ordering::Relaxed) {
                let _ = add_tray_icon_windows(hwnd, hicon);
            }
            return LRESULT(0);
        }
        if msg == TRAY_CALLBACK_MESSAGE {
            let code = (lparam.0 as u32) & 0xffff;
            if is_left_click(code) {
                let _ = sender.send(TrayAction::Open);
                return LRESULT(0);
            }
            if is_right_click(code) {
                let paused_now = paused.load(Ordering::Relaxed);
                if let Some(action) = show_tray_menu(hwnd, paused_now) {
                    let _ = sender.send(action);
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
            if let Some((_, paused, _, _, _)) = tray_state_clone() {
                if let Some(action) = show_tray_menu(hwnd, paused.load(Ordering::Relaxed)) {
                    send_tray_action(action);
                }
            }
            LRESULT(0)
        }
        TRAY_SET_VISIBLE_MESSAGE => {
            let want_visible = (wparam.0 & 1) != 0;
            if let Some((_, _, visible, hicon, _)) = tray_state_clone() {
                visible.store(want_visible, Ordering::Relaxed);
                if want_visible {
                    let _ = add_tray_icon_windows(hwnd, hicon);
                } else {
                    let _ = remove_tray_icon_windows(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = remove_tray_icon_windows(hwnd);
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
    ready: mpsc::Sender<isize>,
) {
    use windows::core::w;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyIcon, DispatchMessageW, GetMessageW, RegisterClassW,
        RegisterWindowMessageW, TranslateMessage, UnregisterClassW, HWND_MESSAGE, MSG,
        WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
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
    let hicon = create_hicon_windows();
    TRAY_THREAD_STATE.with(|cell| {
        *cell.borrow_mut() = Some(TrayThreadState {
            sender,
            paused: Arc::clone(&paused),
            visible: Arc::clone(&visible),
            hicon,
            taskbar_created_msg,
        });
    });
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("ZugTrayHostWindow"),
            w!("Zug Tray Host"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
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
            if !hicon.0.is_null() {
                let _ = unsafe { DestroyIcon(hicon) };
            }
            let _ = ready.send(0);
            return;
        }
    };
    let _ = ready.send(hwnd.0 as isize);
    if visible.load(Ordering::Relaxed) {
        let _ = add_tray_icon_windows(hwnd, hicon);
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
    if !hicon.0.is_null() {
        // SAFETY: created once above; destroyed exactly once here.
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
        assert_eq!(TrayAction::ALL.len(), 5);
        let labels: Vec<&str> = TrayAction::ALL.iter().map(|a| a.label()).collect();
        assert_eq!(
            labels,
            vec![
                "Open Zug",
                "Quick AI",
                "Settings",
                "Pause Hotkeys",
                "Quit Zug"
            ]
        );
        let ids: Vec<&str> = TrayAction::ALL.iter().map(|a| a.id()).collect();
        assert_eq!(
            ids,
            vec!["open", "quick-ai", "settings", "pause-hotkeys", "quit"]
        );
        for action in TrayAction::ALL {
            assert_eq!(TrayAction::from_menu_id(action.menu_id()), Some(action));
        }
        assert_eq!(TrayAction::from_menu_id(0), None);
        assert_eq!(TrayAction::from_menu_id(99), None);
        assert_eq!(TRAY_TOOLTIP, "Zug Launcher (Alt+Space)");
        assert_eq!(TRAY_CALLBACK_MESSAGE, 0x0401);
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
