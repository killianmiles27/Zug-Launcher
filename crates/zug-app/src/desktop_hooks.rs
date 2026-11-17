//! Live desktop hook controller for non-lab `zug.exe` (DESK-04B).
//!
//! [`DesktopHooks`] owns every runtime hook the launcher can install
//! outside lab mode:
//!
//! * clipboard capture (CLIP-01..11): a [`zug_clip::ClipboardStore`]
//!   at `%LOCALAPPDATA%\Zug\clipboard.db`, opened with DPAPI blob
//!   encryption ON (CLIP-03: nothing plaintext is ever written), fed
//!   by a background thread that arms only when Win32's
//!   `GetClipboardSequenceNumber` advances
//!   ([`zug_clip::capture::read_clipboard_formats`] + the
//!   [`zug_clip::privacy::PrivacyFilter`] run *outside* the store
//!   lock; the lock covers the insert only). [`zug_clip::capture::ClipboardListener`]
//!   registration happens once the launcher HWND is known and is torn
//!   down again by [`DesktopHooks::close`];
//! * Start Menu replacement (CORE-02): [`crate::start_menu::try_install`],
//!   toggled with [`DesktopHooks::set_start_menu`], polled with
//!   [`DesktopHooks::poll_start_menu_tap`];
//! * Win+V replacement (CLIP-12): `zug_clip::winv::install_win_v_hook`
//!   with [`zug_clip::winv::ReplaceWinVOptions::enabled`], toggled
//!   with [`DesktopHooks::set_winv`], polled with
//!   [`DesktopHooks::poll_winv`];
//! * Hyper Key (WINT-04): [`crate::hyper_hook::try_install`], toggled
//!   with [`DesktopHooks::set_hyper`];
//! * snippet expansion (SNIP-01): `zug_snip::hook::install_snippet_hook`
//!   with keyword entries loaded from
//!   `ConfigStore::from_env().snapshot().snippets` (and the snippet
//!   store when present), toggled with [`DesktopHooks::set_snippets`];
//! * per-command hotkeys (SRCH-07): [`DesktopHooks::set_command_hotkeys`]
//!   registers configured/default tap bindings
//!   ([`default_command_hotkeys`]) through
//!   `zug_platform::hotkey::register_hotkey` (via
//!   [`zug_search::hotkeys::HotkeyRegistry::try_register_all`]) and
//!   [`DesktopHooks::poll_command_hotkey`] drains the triggers.
//!
//! Construction is non-lab only: [`DesktopHooks::start`] refuses every
//! install in lab/dry-run (each underlying installer also refuses on
//! its own guard, returning a suppressed status) and never opens the
//! on-disk clipboard store under dry-run. `main.rs` constructs it in
//! the non-lab branch only, so lab layout dumps and ui-lint never see
//! it. Dropping (or [`DesktopHooks::close`]) unregisters the clipboard
//! listener, wakes the capture thread and joins it — the wake is a
//! condition variable, so shutdown never waits on a fixed poll sleep.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use zug_clip::capture::{self, CaptureOutcome, ClipboardListener};
use zug_clip::item::FormatBlob;
use zug_clip::privacy::PrivacyFilter;
use zug_clip::winv::{install_win_v_hook, ReplaceWinVOptions, WinVHookHandle, WinVTrigger};
use zug_clip::{ClipError, ClipboardStore};
use zug_search::hotkeys::{CommandHotkey, HotkeyMode, HotkeyRegistry};
use zug_snip::hook::{install_snippet_hook, SnippetHookHandle};
use zug_snip::{ExpanderConfig, KeywordEntry};

use crate::hyper_hook::{try_install as hyper_try_install, HyperHook};
use crate::start_menu::{try_install as start_menu_try_install, StartMenuHook};

/// How often the capture thread re-reads
/// `GetClipboardSequenceNumber`.
///
/// A poll instead of a window proc: the launcher window belongs to GPUI,
/// so `WM_CLIPBOARDUPDATE` cannot be consumed here. 120 ms keeps the
/// detected-copy latency imperceptible while costing one cheap user32
/// read per tick, and the sequence gate means a poll that finds the same
/// sequence does no clipboard read at all.
const CAPTURE_POLL_INTERVAL: Duration = Duration::from_millis(120);

/// Modifier-clean virtual keys for the default command hotkeys.
const VK_C: u32 = 0x0043;
const VK_F: u32 = 0x0046;
const VK_A: u32 = 0x0041;
const VK_S: u32 = 0x0053;

/// Snapshot of which desktop hooks are live (Settings/diagnostics).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopHooksStatus {
    /// Start Menu replacement hook installed.
    pub start_menu_active: bool,
    /// Win+V replacement hook installed.
    pub winv_active: bool,
    /// Hyper Key hook installed.
    pub hyper_active: bool,
    /// Snippet expansion hook installed.
    pub snippets_active: bool,
    /// Clipboard capture store open and capturing.
    pub clipboard_active: bool,
    /// Clipboard blobs are DPAPI encrypted at rest (CLIP-03). Always
    /// `true` when `clipboard_active` in a live run: the store is only
    /// ever opened through [`open_encrypted_clipboard_store`].
    pub clipboard_encrypted: bool,
    /// Per-command hotkey handles registered.
    pub command_hotkeys: usize,
}

/// Runtime controller owning every live desktop hook.
pub struct DesktopHooks {
    clipboard_store: Option<Arc<Mutex<ClipboardStore>>>,
    clipboard_listener: Option<ClipboardListener>,
    capture_shutdown: Option<Arc<AtomicBool>>,
    capture_signal: Option<Arc<CaptureSignal>>,
    capture_thread: Option<std::thread::JoinHandle<()>>,
    start_menu: Option<StartMenuHook>,
    winv: Option<WinVHookHandle>,
    hyper: Option<HyperHook>,
    snippets: Option<SnippetHookHandle>,
    hotkeys: Vec<(String, zug_platform::hotkey::HotkeyHandle)>,
    /// The binding set behind `hotkeys`, so re-applying the same set
    /// (a config reload that did not touch hotkeys) is a no-op instead
    /// of a close/re-register cycle.
    hotkey_bindings: Vec<CommandHotkey>,
}

impl DesktopHooks {
    /// Starts the controller for the live (non-lab) process.
    ///
    /// Under dry-run/lab this installs nothing: the clipboard store
    /// is not opened, no capture thread runs, and the toggle slots
    /// stay empty (each `try_install` in lab would report
    /// `SuppressedInLab` anyway, so the status honestly reads
    /// inactive). Toggle calls are safe at any time: they are no-ops
    /// that leave the hook off while lab/dry-run, because every
    /// underlying installer refuses on its own guard.
    pub fn start() -> Self {
        let mut hooks = Self {
            clipboard_store: None,
            clipboard_listener: None,
            capture_shutdown: None,
            capture_signal: None,
            capture_thread: None,
            start_menu: None,
            winv: None,
            hyper: None,
            snippets: None,
            hotkeys: Vec::new(),
            hotkey_bindings: Vec::new(),
        };
        if zug_platform::dry_run_enabled() {
            return hooks;
        }
        hooks.open_clipboard_store();
        hooks
    }

    /// Opens `%LOCALAPPDATA%\Zug\clipboard.db` (DPAPI encrypted) and
    /// spawns the capture thread. No-op when a store is already open.
    fn open_clipboard_store(&mut self) {
        if self.clipboard_store.is_some() {
            return;
        }
        let path = clipboard_db_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(store) = open_encrypted_clipboard_store(&path) else {
            return;
        };
        let store = Arc::new(Mutex::new(store));
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = CaptureSignal::new();
        let thread_store = Arc::clone(&store);
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_signal = Arc::clone(&signal);
        let thread = std::thread::Builder::new()
            .name("zug-clip-capture".to_owned())
            .spawn(move || capture_loop(thread_store, thread_shutdown, thread_signal));
        let Ok(thread) = thread else {
            return;
        };
        self.clipboard_store = Some(store);
        self.capture_shutdown = Some(shutdown);
        self.capture_signal = Some(signal);
        self.capture_thread = Some(thread);
    }

    /// The shared clipboard store, when capture is running. The
    /// Clipboard History view reads through this.
    pub fn clipboard_store(&self) -> Option<Arc<Mutex<ClipboardStore>>> {
        self.clipboard_store.clone()
    }

    /// Registers the launcher window for `WM_CLIPBOARDUPDATE`
    /// delivery (CLIP-01) and keeps the handle so
    /// [`DesktopHooks::close`] can unregister it. Dry-run gated inside
    /// [`ClipboardListener`], so this is safe in tests.
    pub fn set_clipboard_window(&mut self, hwnd: isize) {
        if let Some(previous) = self.clipboard_listener.take() {
            let _ = previous.stop();
        }
        let listener = ClipboardListener { hwnd };
        if listener.start().is_ok() {
            self.clipboard_listener = Some(listener);
        }
        // A fresh registration means the next copy should be picked up
        // without waiting for the next poll tick.
        if let Some(signal) = &self.capture_signal {
            signal.notify();
        }
    }

    // ── Start Menu replacement (CORE-02) ──

    /// Toggles the Start Menu replacement hook. Safe on startup and
    /// at runtime; installing in lab/dry-run reports suppressed and
    /// leaves the hook off.
    pub fn set_start_menu(&mut self, enabled: bool) {
        match (enabled, self.start_menu.is_some()) {
            (true, false) => {
                self.start_menu = Some(start_menu_try_install(true));
            }
            (false, true) => {
                if let Some(hook) = self.start_menu.take() {
                    hook.close();
                }
            }
            _ => {}
        }
    }

    /// Whether the Start Menu hook is live.
    pub fn start_menu_active(&self) -> bool {
        self.start_menu
            .as_ref()
            .is_some_and(|hook| hook.is_installed())
    }

    /// Drains one bare-Win tap event, if any (the caller toggles
    /// Zug open).
    pub fn poll_start_menu_tap(&self) -> bool {
        self.start_menu
            .as_ref()
            .is_some_and(|hook| hook.poll_tap().is_some())
    }

    // ── Win+V replacement (CLIP-12) ──

    /// Toggles the Win+V replacement hook.
    pub fn set_winv(&mut self, enabled: bool) {
        match (enabled, self.winv.is_some()) {
            (true, false) => {
                self.winv = install_win_v_hook(ReplaceWinVOptions::enabled()).ok();
            }
            (false, true) => {
                if let Some(handle) = self.winv.take() {
                    handle.close();
                }
            }
            _ => {}
        }
    }

    /// Whether the Win+V hook is live.
    pub fn winv_active(&self) -> bool {
        self.winv.is_some()
    }

    /// Drains one Win+V intercept, if any (the caller opens Zug
    /// directly to Clipboard History).
    pub fn poll_winv(&self) -> bool {
        self.winv
            .as_ref()
            .is_some_and(|handle| handle.try_recv().is_ok())
    }

    /// Drains one raw Win+V trigger, if any.
    pub fn poll_winv_trigger(&self) -> Option<WinVTrigger> {
        self.winv.as_ref().and_then(|handle| handle.try_recv().ok())
    }

    // ── Hyper Key (WINT-04) ──

    /// Toggles the Hyper Key hook.
    pub fn set_hyper(&mut self, enabled: bool) {
        match (enabled, self.hyper.is_some()) {
            (true, false) => {
                self.hyper = Some(hyper_try_install(true));
            }
            (false, true) => {
                if let Some(hook) = self.hyper.take() {
                    hook.close();
                }
            }
            _ => {}
        }
    }

    /// Whether the Hyper hook is live.
    pub fn hyper_active(&self) -> bool {
        self.hyper.as_ref().is_some_and(|hook| hook.is_installed())
    }

    // ── Snippet expansion (SNIP-01) ──

    /// Toggles snippet expansion. Keywords are loaded from
    /// `ConfigStore::from_env().snapshot().snippets` (plus the
    /// snippet store when present); expansions are typed via
    /// `zug_snip::hook::perform_replacement` with the configured
    /// body. Installing in lab/dry-run is suppressed inside
    /// `install_snippet_hook`, so this stays off there.
    pub fn set_snippets(&mut self, enabled: bool) {
        match (enabled, self.snippets.is_some()) {
            (true, false) => {
                let config = ExpanderConfig::default();
                if let Ok(handle) = install_snippet_hook(&config) {
                    handle.set_handler(snippet_handler());
                    handle.set_keywords(snippet_keywords());
                    self.snippets = Some(handle);
                }
            }
            (false, true) => {
                if let Some(handle) = self.snippets.take() {
                    handle.close();
                }
            }
            _ => {}
        }
    }

    /// Whether snippet expansion is live.
    pub fn snippets_active(&self) -> bool {
        self.snippets.is_some()
    }

    // ── Per-command hotkeys (SRCH-07) ──

    /// Registers per-command hotkeys via
    /// `zug_platform::hotkey::register_hotkey` (through
    /// [`HotkeyRegistry::try_register_all`]). Previously registered
    /// handles are unregistered first, and re-applying an identical set
    /// is a no-op (a config reload must not churn Win32 registrations).
    ///
    /// Only [`HotkeyMode::Tap`] bindings are registered: hold-to-show
    /// and double-tap bindings need the `WH_KEYBOARD_LL` machines in
    /// `zug_search::hotkeys`, which the live shell does not install, so
    /// they are dropped instead of being mis-registered as taps. In
    /// lab/dry-run every registration is suppressed and no handle is
    /// kept.
    pub fn set_command_hotkeys(&mut self, bindings: Vec<CommandHotkey>) {
        let bindings = registrable_bindings(bindings);
        if bindings == self.hotkey_bindings {
            return;
        }
        for (_, handle) in self.hotkeys.drain(..) {
            handle.close();
        }
        self.hotkey_bindings = bindings.clone();
        if bindings.is_empty() {
            return;
        }
        let registry = HotkeyRegistry::from_entries(bindings);
        let entries = registry.entries();
        let results = registry.try_register_all();
        for (entry, result) in entries.into_iter().zip(results) {
            if let Ok(handle) = result {
                self.hotkeys.push((entry.command_id.clone(), handle));
            }
        }
    }

    /// Number of registered per-command hotkeys.
    pub fn command_hotkey_count(&self) -> usize {
        self.hotkeys.len()
    }

    /// The binding set the last [`Self::set_command_hotkeys`] applied
    /// (registrable entries only), for Settings/diagnostics.
    pub fn command_hotkeys(&self) -> &[CommandHotkey] {
        &self.hotkey_bindings
    }

    /// Drains the next per-command hotkey trigger, if any, returning
    /// the command id it launches.
    pub fn poll_command_hotkey(&self) -> Option<String> {
        for (command_id, handle) in &self.hotkeys {
            if handle.try_recv().is_ok() {
                return Some(command_id.clone());
            }
        }
        None
    }

    // ── Toggle helpers (command rows) ──

    /// Flips the Start Menu replacement and returns its new state.
    pub fn toggle_start_menu(&mut self) -> bool {
        let next = !self.start_menu_active();
        self.set_start_menu(next);
        self.start_menu_active()
    }

    /// Flips the Win+V replacement and returns its new state.
    pub fn toggle_winv(&mut self) -> bool {
        let next = !self.winv_active();
        self.set_winv(next);
        self.winv_active()
    }

    /// Flips the Hyper Key and returns its new state.
    pub fn toggle_hyper(&mut self) -> bool {
        let next = !self.hyper_active();
        self.set_hyper(next);
        self.hyper_active()
    }

    /// Flips snippet expansion and returns its new state.
    pub fn toggle_snippets(&mut self) -> bool {
        let next = !self.snippets_active();
        self.set_snippets(next);
        self.snippets_active()
    }

    /// Status summary for Settings/diagnostics.
    pub fn status(&self) -> DesktopHooksStatus {
        DesktopHooksStatus {
            start_menu_active: self.start_menu_active(),
            winv_active: self.winv_active(),
            hyper_active: self.hyper_active(),
            snippets_active: self.snippets_active(),
            clipboard_active: self.clipboard_store.is_some(),
            clipboard_encrypted: self
                .clipboard_store
                .as_ref()
                .and_then(|store| store.lock().ok().map(|store| store.encryption_enabled()))
                .unwrap_or(false),
            command_hotkeys: self.hotkeys.len(),
        }
    }

    /// Uninstalls every hook and stops clipboard capture (also on
    /// drop).
    ///
    /// Shutdown is bounded: the clipboard listener is unregistered, the
    /// capture thread is woken through its condition variable and is
    /// detached if it has not finished within 500 ms.
    pub fn close(&mut self) {
        if let Some(hook) = self.start_menu.take() {
            hook.close();
        }
        if let Some(handle) = self.winv.take() {
            handle.close();
        }
        if let Some(hook) = self.hyper.take() {
            hook.close();
        }
        if let Some(handle) = self.snippets.take() {
            handle.close();
        }
        for (_, handle) in self.hotkeys.drain(..) {
            handle.close();
        }
        self.hotkey_bindings.clear();
        if let Some(listener) = self.clipboard_listener.take() {
            let _ = listener.stop();
        }
        if let Some(flag) = self.capture_shutdown.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(signal) = self.capture_signal.take() {
            signal.notify();
        }
        if let Some(thread) = self.capture_thread.take() {
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            while !thread.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if thread.is_finished() {
                let _ = thread.join();
            } else {
                tracing::warn!("clipboard capture did not stop within 500 ms; detaching");
            }
        }
        self.clipboard_store = None;
    }
}

impl Drop for DesktopHooks {
    fn drop(&mut self) {
        self.close();
    }
}

impl std::fmt::Debug for DesktopHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopHooks")
            .field("status", &self.status())
            .finish()
    }
}

/// `%LOCALAPPDATA%\Zug\clipboard.db` (falling back to a temp dir
/// off Windows).
pub fn clipboard_db_path() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join("Zug").join("clipboard.db");
        }
    }
    std::env::temp_dir().join("Zug").join("clipboard.db")
}

/// Opens (creating if needed) the clipboard store at `path` with DPAPI
/// blob encryption ON (CLIP-03).
///
/// This is the only way the live launcher opens the store: history is
/// ciphertext at rest, decrypted through the current user's DPAPI key.
/// Under dry-run the encryption is the reversible test transform inside
/// `zug_clip::crypto`, so tests/lab never touch the keystore — and
/// `DesktopHooks::start` does not even open a store there.
pub fn open_encrypted_clipboard_store(path: &std::path::Path) -> Result<ClipboardStore, ClipError> {
    let mut store = ClipboardStore::open(path)?;
    store.set_encryption(true);
    Ok(store)
}

/// The default per-command hotkeys the live shell installs (SRCH-07).
///
/// All four are `Tap` bindings: `Ctrl+Alt+Shift` plus a letter is a
/// chord no common Windows app claims, and `RegisterHotKey` conflicts
/// (the OS or another launcher already owning the chord) are skipped
/// per binding by [`DesktopHooks::set_command_hotkeys`]. A settings
/// surface for user-assigned per-command chords lands with SRCH-07's
/// settings page; until then these defaults are the deliverable.
pub fn default_command_hotkeys() -> Vec<CommandHotkey> {
    [
        ("clipboard-history", VK_C),
        ("search-files", VK_F),
        ("quick-ai", VK_A),
        ("open-settings", VK_S),
    ]
    .into_iter()
    .map(|(command_id, vk)| {
        CommandHotkey::tap(
            command_id,
            zug_platform::hotkey::HotkeyDef {
                ctrl: true,
                alt: true,
                shift: true,
                win: false,
                vk,
                no_repeat: true,
            },
        )
    })
    .collect()
}

/// Per-command hotkey bindings for a config snapshot (SRCH-07).
///
/// Today the snapshot only has to *load*: the per-command chord table
/// arrives with SRCH-07's settings page, and this is the single place
/// that will read it, so `main.rs`'s config re-read loop needs no change
/// when that table lands. A blank `hotkey` in `config.toml` (the
/// documented "launcher hotkey" setting) is the one switch that applies
/// today: it means "claim no global chords", so the per-command defaults
/// are skipped too and Zug stops owning `Ctrl+Alt+Shift+<letter>`.
pub fn command_hotkeys_from_config(snapshot: &ConfigSnapshot) -> Vec<CommandHotkey> {
    if snapshot.app.hotkey.trim().is_empty() {
        return Vec::new();
    }
    default_command_hotkeys()
}

/// Keeps the bindings `RegisterHotKey` can install.
///
/// `HotkeyMode::HoldToShow` and `HotkeyMode::DoubleTapModifier` fire from
/// the `WH_KEYBOARD_LL` machines in `zug_search::hotkeys`, fed by a
/// keyboard hook the live shell does not install yet; registering them
/// as plain taps would fire at the wrong moment, so they are filtered
/// out here and documented as unsupported on this path.
pub fn registrable_bindings(
    bindings: impl IntoIterator<Item = CommandHotkey>,
) -> Vec<CommandHotkey> {
    bindings
        .into_iter()
        .filter(|binding| binding.mode == HotkeyMode::Tap)
        .collect()
}

/// Wake + shutdown signal for the capture thread.
///
/// A condition variable instead of a fixed 1 s sleep: `close()` wakes
/// the thread immediately (bounded shutdown) and a fresh clipboard
/// registration is picked up on the next tick instead of a second later.
#[derive(Default)]
struct CaptureSignal {
    tick: Mutex<bool>,
    condvar: Condvar,
}

impl CaptureSignal {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Wakes the capture loop now.
    fn notify(&self) {
        let mut pending = self
            .tick
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *pending = true;
        self.condvar.notify_all();
    }

    /// Blocks until notified or `timeout` elapses.
    fn wait(&self, timeout: Duration) {
        let mut pending = self
            .tick
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if !*pending {
            let (next, _timed_out) = self
                .condvar
                .wait_timeout(pending, timeout)
                .unwrap_or_else(|poison| poison.into_inner());
            pending = next;
        }
        *pending = false;
    }
}

/// Sequence-number gate for clipboard capture (CLIP-01/02).
///
/// The live path has no window proc for `WM_CLIPBOARDUPDATE`, so the
/// capture thread polls Win32's `GetClipboardSequenceNumber`: a copy is
/// inspected exactly once, on the tick where the sequence advanced, and
/// a copy the privacy filter dropped is **never** revisited on a later
/// poll under whatever app happens to be in front then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SequenceTracker {
    last: Option<u32>,
}

impl SequenceTracker {
    /// Records `sequence`; `true` when it is new (a fresh copy).
    pub fn observe(&mut self, sequence: u32) -> bool {
        if self.last == Some(sequence) {
            return false;
        }
        self.last = Some(sequence);
        true
    }

    /// The last sequence inspected (`None` before the first copy).
    pub fn last(&self) -> Option<u32> {
        self.last
    }
}

/// Background capture loop: one sequence-gated, privacy-filtered
/// capture per clipboard change.
///
/// The foreground app is read in the same iteration the sequence
/// advanced, so the recorded source belongs to *this* copy; the
/// clipboard read and the privacy filter both run outside the store
/// lock, which is taken only for the insert.
fn capture_loop(
    store: Arc<Mutex<ClipboardStore>>,
    shutdown: Arc<AtomicBool>,
    signal: Arc<CaptureSignal>,
) {
    let filter = PrivacyFilter::with_defaults().ok();
    let mut tracker = SequenceTracker::default();
    // Whatever is already on the clipboard when Zug starts is not a copy
    // the user made with history running: mark it inspected so the first
    // poll neither stores it nor attributes it to the current foreground
    // app. The next real copy advances the sequence.
    if let Some(sequence) = clipboard_sequence_number() {
        tracker.observe(sequence);
    }
    while !shutdown.load(Ordering::Relaxed) {
        signal.wait(CAPTURE_POLL_INTERVAL);
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let Some(sequence) = clipboard_sequence_number() else {
            continue;
        };
        // Cheap gate first: an idle poll reads no clipboard and no
        // foreground window.
        if tracker.last() == Some(sequence) {
            continue;
        }
        let source = capture::foreground_app_name().unwrap_or_else(|| "Zug".to_owned());
        let _ = capture_sequence(
            &mut tracker,
            sequence,
            &source,
            filter.as_ref(),
            capture::read_clipboard_formats,
            &store,
        );
    }
}

/// Inspects the clipboard once for a new sequence number.
///
/// Returns `None` when `sequence` was already inspected (nothing is
/// read: no clipboard open, no foreground read, no store write), and
/// the [`CaptureOutcome`] of the one attempt otherwise. `read` is
/// injected so the gate, the privacy filter and the lock discipline are
/// unit-testable without touching the host clipboard.
fn capture_sequence(
    tracker: &mut SequenceTracker,
    sequence: u32,
    source: &str,
    filter: Option<&PrivacyFilter>,
    read: impl FnOnce() -> Result<Vec<FormatBlob>, ClipError>,
    store: &Mutex<ClipboardStore>,
) -> Option<CaptureOutcome> {
    if !tracker.observe(sequence) {
        return None;
    }
    let formats = match read() {
        Ok(formats) => formats,
        Err(ClipError::DryRun(_)) => return Some(CaptureOutcome::DryRunSkipped),
        Err(_) => return Some(CaptureOutcome::EmptyClipboard),
    };
    // Privacy filtering runs on the already-read bytes, outside the
    // store lock: an excluded copy never reaches SQLite, and no mutex
    // is held while the filter's regexes run.
    if let Some(filter) = filter {
        if filter.should_ignore(&formats, source) {
            return Some(CaptureOutcome::Filtered);
        }
    }
    let captured_at_ms = capture::now_unix_ms();
    let mut guard = store.lock().unwrap_or_else(|poison| poison.into_inner());
    // The lock covers only the fast insert (group + dedupe + one
    // transaction); no Win32 call and no retry waits on it.
    capture::capture_formats(&mut guard, formats, source, captured_at_ms).ok()
}

/// Current Win32 clipboard sequence number, or `None` under dry-run
/// (the real call is recorded and skipped).
fn clipboard_sequence_number() -> Option<u32> {
    if zug_platform::skip_if_dry_run("GetClipboardSequenceNumber", "clipboard=sequence") {
        return None;
    }
    #[cfg(windows)]
    {
        // SAFETY: `GetClipboardSequenceNumber` takes no arguments and
        // returns a plain counter for this window station; it owns no
        // handles and cannot fail with an error code.
        let sequence =
            unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        (sequence != 0).then_some(sequence)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Keyword entries for the snippet machine: the snippet store wins
/// when it opens, falling back to `snippets.toml` config entries.
fn snippet_keywords() -> Vec<KeywordEntry> {
    let store_path = snippets_db_path();
    if let Ok(store) = zug_snip::store::SnippetStore::open(&store_path) {
        if let Ok(snippets) = store.list() {
            let entries: Vec<KeywordEntry> = snippets
                .into_iter()
                .filter(|snippet| !snippet.keyword.trim().is_empty())
                .map(|snippet| {
                    let mut entry = KeywordEntry::new(snippet.keyword.clone(), snippet.id.clone());
                    entry.snippet_name = snippet.name.clone();
                    entry
                })
                .collect();
            if !entries.is_empty() {
                return entries;
            }
        }
    }
    ConfigStore::from_env()
        .snapshot()
        .snippets
        .into_iter()
        .filter(|snippet| !snippet.keyword.trim().is_empty())
        .map(|snippet| {
            let mut entry = KeywordEntry::new(&snippet.keyword, &snippet.keyword);
            entry.snippet_name = snippet.description.clone();
            entry
        })
        .collect()
}

/// `%LOCALAPPDATA%\Zug\snippets.db`.
fn snippets_db_path() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join("Zug").join("snippets.db");
        }
    }
    std::env::temp_dir().join("Zug").join("snippets.db")
}

/// Handler the snippet hook calls (off the hook thread) on every
/// expansion: resolves the body (store first, then config) and types
/// it via [`install_snippet_hook`]s companion
/// `zug_snip::hook::perform_replacement` (dry-run gated inside).
fn snippet_handler() -> zug_snip::hook::SnippetHandler {
    Arc::new(|expansion| {
        let body = snippet_body(&expansion.keyword, &expansion.snippet_id);
        let _ = zug_snip::hook::perform_replacement(&expansion, &body, expansion.retype_delimiter);
    })
}

/// Resolves a snippet body by keyword (store, then config).
fn snippet_body(keyword: &str, snippet_id: &str) -> String {
    if let Ok(store) = zug_snip::store::SnippetStore::open(&snippets_db_path()) {
        if let Ok(Some(snippet)) = store.get_by_keyword(keyword) {
            return snippet.body;
        }
        if let Ok(Some(snippet)) = store.get(snippet_id) {
            return snippet.body;
        }
    }
    ConfigStore::from_env()
        .snapshot()
        .snippets
        .into_iter()
        .find(|snippet| snippet.keyword.eq_ignore_ascii_case(keyword))
        .map(|snippet| snippet.text)
        .unwrap_or_default()
}

use zug_config::{ConfigSnapshot, ConfigStore};

#[cfg(test)]
mod tests {
    use super::*;
    use zug_clip::item::FORMAT_UNICODE_TEXT;

    fn text_blob(text: &str) -> FormatBlob {
        FormatBlob::new(
            FORMAT_UNICODE_TEXT,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )
    }

    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        prior_flag
    }

    fn restore_dry_run(prior_flag: bool) {
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn clipboard_db_path_ends_in_zug_clipboard_db() {
        let path = clipboard_db_path();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("clipboard.db")
        );
        assert!(path.to_string_lossy().contains("Zug"));
    }

    #[test]
    fn lab_start_installs_nothing_and_toggles_stay_off() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();

        let mut hooks = DesktopHooks::start();
        assert!(hooks.clipboard_store().is_none());
        let status = hooks.status();
        assert_eq!(status, DesktopHooksStatus::default());
        assert!(!status.clipboard_encrypted);

        // Every toggle is safe in lab but leaves the hook off: the
        // underlying installers refuse on their own guards.
        hooks.set_start_menu(true);
        hooks.set_winv(true);
        hooks.set_hyper(true);
        hooks.set_snippets(true);
        assert_eq!(hooks.status(), DesktopHooksStatus::default());
        assert!(!hooks.poll_start_menu_tap());
        assert!(!hooks.poll_winv());
        assert_eq!(hooks.poll_command_hotkey(), None);
        // The clipboard listener registration is dry-run gated too.
        hooks.set_clipboard_window(0x1234);

        // Per-command hotkeys register nothing in lab.
        let def = zug_platform::hotkey::HotkeyDef::launcher_default();
        hooks.set_command_hotkeys(vec![CommandHotkey::tap("toggle-hdr", def)]);
        assert_eq!(hooks.command_hotkey_count(), 0);

        // Toggling back off is a clean no-op.
        hooks.set_start_menu(false);
        hooks.set_winv(false);
        hooks.set_hyper(false);
        hooks.set_snippets(false);
        hooks.close();
        assert!(hooks.clipboard_store().is_none());
        restore_dry_run(prior_flag);
    }

    #[test]
    fn status_summary_reports_all_fields() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let hooks = DesktopHooks::start();
        let status = hooks.status();
        assert!(!status.start_menu_active);
        assert!(!status.winv_active);
        assert!(!status.hyper_active);
        assert!(!status.snippets_active);
        assert!(!status.clipboard_active);
        assert!(!status.clipboard_encrypted);
        assert_eq!(status.command_hotkeys, 0);
        restore_dry_run(prior_flag);
    }

    #[test]
    fn clipboard_store_opens_with_dpapi_encryption_on() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let dir = std::env::temp_dir().join(format!(
            "zug-clip-enc-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("clipboard.db");
        let mut store = open_encrypted_clipboard_store(&path).expect("store opens");
        assert!(
            store.encryption_enabled(),
            "the live store must never be plaintext (CLIP-03)"
        );
        // Prove it at the byte level: the item is readable through the
        // API and its plaintext never appears in the file (dry-run uses
        // the reversible test transform instead of DPAPI, so this holds
        // without touching the user's key store).
        let item = zug_clip::item::build_item(
            vec![text_blob("hdr calibration notes")],
            "Notepad++",
            1_000,
        )
        .expect("item");
        store.insert(&item).expect("insert");
        let stored = store.get(&item.id).expect("get").expect("row");
        assert_eq!(
            stored.editable_text(),
            "hdr calibration notes",
            "the API decrypts transparently"
        );
        drop(store);
        let mut raw = std::fs::read(&path).unwrap_or_default();
        for suffix in ["-wal", "-shm"] {
            let mut candidate = path.clone().into_os_string();
            candidate.push(suffix);
            raw.extend(std::fs::read(PathBuf::from(candidate)).unwrap_or_default());
        }
        assert!(
            !raw.windows(b"hdr calibration notes".len())
                .any(|window| window == b"hdr calibration notes"),
            "stored bytes must not contain the plaintext"
        );
        let _ = std::fs::remove_dir_all(&dir);
        restore_dry_run(prior_flag);
    }

    #[test]
    fn sequence_gate_inspects_each_copy_once_and_never_revisits_a_blocked_one() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let store = Mutex::new(ClipboardStore::in_memory().expect("store"));
        let filter = PrivacyFilter::with_defaults().expect("filter");
        let mut tracker = SequenceTracker::default();
        let reads = std::cell::Cell::new(0usize);
        let attempt = |tracker: &mut SequenceTracker, sequence: u32, source: &str, text: &str| {
            capture_sequence(
                tracker,
                sequence,
                source,
                Some(&filter),
                || {
                    reads.set(reads.get() + 1);
                    Ok(vec![text_blob(text)])
                },
                &store,
            )
        };

        // Sequence 7: a password-manager source app is on the denylist,
        // so the copy is dropped and nothing is stored.
        assert_eq!(
            attempt(&mut tracker, 7, "1Password", "hunter2"),
            Some(CaptureOutcome::Filtered)
        );
        assert_eq!(store.lock().expect("store").count().expect("count"), 0);
        assert_eq!(reads.get(), 1);

        // The same sequence is never inspected again — not even when the
        // foreground app changed to a denylist-clean one. This is the
        // regression: polling used to re-capture every second and
        // attribute the old secret copy to whatever app was in front.
        assert_eq!(attempt(&mut tracker, 7, "Notepad", "hunter2"), None);
        assert_eq!(attempt(&mut tracker, 7, "Arc", "hunter2"), None);
        assert_eq!(reads.get(), 1, "a blocked copy is never re-read");
        assert_eq!(store.lock().expect("store").count().expect("count"), 0);

        // A genuine new copy advances the sequence and is captured.
        assert_eq!(
            attempt(&mut tracker, 8, "Notepad", "hdr calibration notes"),
            Some(CaptureOutcome::Captured)
        );
        assert_eq!(reads.get(), 2);
        assert_eq!(store.lock().expect("store").count().expect("count"), 1);

        // Same content again on a new sequence: deduped by hash.
        assert_eq!(
            attempt(&mut tracker, 9, "Notepad", "hdr calibration notes"),
            Some(CaptureOutcome::Duplicate)
        );
        assert_eq!(store.lock().expect("store").count().expect("count"), 1);
        assert_eq!(tracker.last(), Some(9));
        restore_dry_run(prior_flag);
    }

    #[test]
    fn sequence_tracker_gate_is_strictly_monotonic_per_value() {
        let mut tracker = SequenceTracker::default();
        assert_eq!(tracker.last(), None);
        assert!(tracker.observe(1));
        assert!(!tracker.observe(1));
        assert!(tracker.observe(2));
        assert!(!tracker.observe(2));
        // A sequence number is a counter, but the gate only compares
        // for equality: any value it has not inspected counts as a new
        // copy.
        assert!(tracker.observe(1));
        assert_eq!(tracker.last(), Some(1));
    }

    #[test]
    fn default_command_hotkeys_cover_the_four_views_as_taps() {
        let bindings = default_command_hotkeys();
        let ids: Vec<&str> = bindings
            .iter()
            .map(|binding| binding.command_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec![
                "clipboard-history",
                "search-files",
                "quick-ai",
                "open-settings"
            ]
        );
        for binding in &bindings {
            assert_eq!(binding.mode, HotkeyMode::Tap);
            assert!(binding.def.ctrl && binding.def.alt && binding.def.shift);
            assert!(!binding.def.win);
            assert!(binding.def.no_repeat);
            // Never Alt+Space: the launcher chord belongs to CORE-01.
            assert_ne!(
                binding.def,
                zug_platform::hotkey::HotkeyDef::launcher_default()
            );
        }
        // Every default survives the registrable filter.
        assert_eq!(registrable_bindings(bindings).len(), 4);
    }

    #[test]
    fn hook_only_modes_are_filtered_out_of_the_registerhotkey_path() {
        let def = zug_platform::hotkey::HotkeyDef::launcher_default();
        let bindings = vec![
            CommandHotkey::tap("clipboard-history", def),
            CommandHotkey::hold("search-files", def, 400),
            CommandHotkey::double_tap("quick-ai", VK_S, 300),
        ];
        let registrable = registrable_bindings(bindings);
        assert_eq!(registrable.len(), 1);
        assert_eq!(registrable[0].command_id, "clipboard-history");
        assert_eq!(registrable[0].mode, HotkeyMode::Tap);
    }
}
