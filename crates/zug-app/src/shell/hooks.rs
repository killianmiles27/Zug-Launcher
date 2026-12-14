//! Live desktop hook controller for non-lab `zug.exe` (DESK-04B).
//!
//! [`DesktopHooks`] owns every runtime hook the launcher can install
//! outside lab mode:
//!
//! * clipboard capture (CLIP-01..11): a [`zug_clip::ClipboardStore`]
//!   at `%LOCALAPPDATA%\Zug\clipboard.db`, opened with DPAPI blob
//!   encryption ON (CLIP-03: nothing plaintext is ever written), fed
//!   by a background thread that owns a hidden message-only window
//!   (`HWND_MESSAGE`) registered with
//!   [`zug_clip::capture::ClipboardListener`]. The thread blocks in
//!   `GetMessageW`, so a copy is captured the moment `WM_CLIPBOARDUPDATE`
//!   arrives (no polling, no latency, no idle CPU) and the copy is
//!   attributed to `GetClipboardOwner()` rather than to whichever window
//!   happens to be in front afterwards ([`attribute_clipboard_source`]).
//!   [`zug_clip::capture::read_clipboard_formats`] and the
//!   [`zug_clip::privacy::PrivacyFilter`] run *outside* the store lock;
//!   the lock covers the insert only. A polling loop remains only as the
//!   fallback when the message window cannot be created;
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
//!   splits the configured bindings ([`parse_command_hotkeys_toml`],
//!   [`default_command_hotkeys`]) into `Tap` chords registered through
//!   `zug_platform::hotkey::register_hotkey` (via
//!   [`zug_search::hotkeys::HotkeyRegistry::try_register_all`]) and
//!   `HoldToShow` / `DoubleTapModifier` bindings driven by a dedicated
//!   `WH_KEYBOARD_LL` pump thread feeding
//!   [`zug_search::hotkeys::HoldToShowStateMachine`] /
//!   [`zug_search::hotkeys::DoubleTapModifierStateMachine`].
//!   [`DesktopHooks::poll_command_hotkey`] drains the hold/double-tap
//!   triggers from one ordered queue, one per poll: a hold's release
//!   (`Hide`) is always returned after its own `Show`.
//!
//! Every source that can arrive while the launcher is hidden also wakes
//! the caller's event loop instead of waiting for its housekeeping tick
//! ([`DesktopHooks::notify`]): the Win+V hook thread signals through
//! `WinVHookHandle::set_handler`, the hold/double-tap pump signals after
//! pushing a trigger, and every registered tap chord exposes its own
//! platform notifier ([`DesktopHooks::tap_hotkey_notifiers`]). `main.rs`
//! folds those into the loop's `hotkey_wakes`, so a hidden launcher shows
//! on the press instead of up to one housekeeping interval later.
//!
//! Construction is non-lab only: [`DesktopHooks::start`] refuses every
//! install in lab/dry-run (each underlying installer also refuses on
//! its own guard, returning a suppressed status) and never opens the
//! on-disk clipboard store under dry-run. `main.rs` constructs it in
//! the non-lab branch only, so lab layout dumps and ui-lint never see
//! it. Dropping (or [`DesktopHooks::close`]) unregisters the clipboard
//! listener, posts `WM_CLOSE` to the capture window, wakes both hook
//! threads and joins them with a 500 ms bound, so shutdown never waits
//! on a fixed poll sleep or on a stuck thread.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use zug_clip::capture::{self, CaptureOutcome, ClipboardListener};
use zug_clip::item::FormatBlob;
use zug_clip::privacy::PrivacyFilter;
use zug_clip::retention::RetentionPolicy;
use zug_clip::winv::{install_win_v_hook, ReplaceWinVOptions, WinVHookHandle};
use zug_clip::{ClipError, ClipboardStore};
use zug_platform::hotkey::{HotkeyDef, KeyEvent, TriggerNotify};
use zug_search::hotkeys::{
    CommandHotkey, DoubleTapModifierStateMachine, DoubleTapOutcome, HoldOutcome,
    HoldToShowStateMachine, HotkeyMode, HotkeyRegistry, DEFAULT_DOUBLE_TAP_WINDOW_MS,
    DEFAULT_HOLD_THRESHOLD_MS,
};
use zug_snip::hook::{install_snippet_hook, SnippetHookHandle};
use zug_snip::{ExpanderConfig, KeywordEntry};

use crate::clipboard_self_write::SelfWriteGuard;
use crate::hyper_hook::{try_install as hyper_try_install, HyperHook};
use crate::start_menu::{try_install as start_menu_try_install, StartMenuHook};

/// Fallback capture poll interval.
///
/// The live capture thread owns its own message-only window and blocks in
/// `GetMessageW`, so `WM_CLIPBOARDUPDATE` captures a copy with no polling
/// at all. This interval is only used when that window cannot be created
/// (and on non-Windows builds): 120 ms keeps the detected-copy latency
/// imperceptible, and the sequence gate means a poll that finds the same
/// sequence does no clipboard read at all.
const CAPTURE_POLL_INTERVAL: Duration = Duration::from_millis(120);

/// Upper bound on joining a hook thread during shutdown.
const SHUTDOWN_JOIN_MS: u64 = 500;

/// Retention the encrypted clipboard DB enforces (CLIP-03).
///
/// Raycast keeps three months of history and every retention option
/// (`1d`…`unlimited`) is free here; 90 days is the shipped default. Pinned
/// entries are never pruned (`CLIP-08`), so a user's "keep this forever"
/// signal wins over age.
pub const CLIPBOARD_RETENTION: RetentionPolicy = RetentionPolicy::Days(90);

/// How often the capture thread re-runs retention pruning.
pub const CLIPBOARD_PRUNE_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// `SetTimer` id for the capture window's retention timer.
#[cfg(windows)]
const CLIPBOARD_PRUNE_TIMER_ID: usize = 0x5A01;

/// Deletes history older than [`CLIPBOARD_RETENTION`] from `store`.
///
/// Returns how many items were deleted (0 when nothing was old enough or
/// the DB refused the delete — pruning must never take the capture thread
/// down with it). Pinned items survive.
pub fn prune_clipboard_store(store: &mut ClipboardStore, now_ms: i64) -> usize {
    match CLIPBOARD_RETENTION.prune(store, now_ms) {
        Ok(0) => 0,
        Ok(deleted) => {
            tracing::info!("clipboard retention pruned {deleted} item(s)");
            deleted
        }
        Err(err) => {
            tracing::warn!("clipboard retention prune failed: {err}");
            0
        }
    }
}

/// [`prune_clipboard_store`] for the store behind the capture thread's mutex.
fn prune_shared_store(store: &Mutex<ClipboardStore>, now_ms: i64) -> usize {
    let mut guard = store.lock().unwrap_or_else(|err| err.into_inner());
    prune_clipboard_store(&mut guard, now_ms)
}

/// Hourly retention schedule for the capture thread.
///
/// Startup prunes once when the store opens
/// ([`DesktopHooks::clipboard_store`] is the read side); the live path then
/// arms a `WM_TIMER` on the capture window so an idle session still prunes
/// every [`CLIPBOARD_PRUNE_INTERVAL`]. This schedule is the fallback when
/// that timer cannot be armed (and the only mechanism in the polling loop
/// and on non-Windows builds): it prunes on the first capture after the
/// interval elapsed.
struct PruneSchedule {
    next: Instant,
}

impl PruneSchedule {
    fn new() -> Self {
        Self {
            next: Instant::now() + CLIPBOARD_PRUNE_INTERVAL,
        }
    }

    /// Whether the interval elapsed; advances the deadline when it did.
    fn due(&mut self) -> bool {
        if Instant::now() < self.next {
            return false;
        }
        self.next = Instant::now() + CLIPBOARD_PRUNE_INTERVAL;
        true
    }
}

/// Hold-to-show poll interval on the command-hotkey hook thread (ms).
///
/// A thread timer wakes the message pump so a held chord shows once the
/// threshold elapses, even when the user holds the key without generating
/// further events. 15 ms bounds the extra latency and costs one wakeup.
#[cfg(windows)]
const COMMAND_HOLD_POLL_MS: u32 = 15;

/// Timer id of the command-hotkey hold poll (`SetTimer`).
#[cfg(windows)]
const COMMAND_HOLD_TIMER_ID: usize = 0x5A6B;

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
    /// Command bindings dropped because their chord was already claimed
    /// (by the launcher chord or an earlier binding).
    pub command_hotkey_conflicts: usize,
}

/// Runtime controller owning every live desktop hook.
pub struct DesktopHooks {
    clipboard_store: Option<Arc<Mutex<ClipboardStore>>>,
    clipboard_listener: Option<ClipboardListener>,
    capture_window: Option<Arc<CaptureWindow>>,
    capture_shutdown: Option<Arc<AtomicBool>>,
    capture_signal: Option<Arc<CaptureSignal>>,
    capture_thread: Option<std::thread::JoinHandle<()>>,
    start_menu: Option<StartMenuHook>,
    winv: Option<WinVHookHandle>,
    hyper: Option<HyperHook>,
    snippets: Option<SnippetHookHandle>,
    hotkeys: Vec<(String, zug_platform::hotkey::HotkeyHandle)>,
    /// The `WH_KEYBOARD_LL` pump behind `HoldToShow` / `DoubleTapModifier`
    /// bindings ([`CommandHotkeyHook`]); `None` when every binding is a
    /// plain tap (or the hook is suppressed in lab/dry-run).
    command_hook: Option<CommandHotkeyHook>,
    /// The binding set behind `hotkeys` / `command_hook`, so re-applying
    /// the same set (a config reload that did not touch hotkeys) is a
    /// no-op instead of a close/re-register cycle.
    hotkey_bindings: Vec<CommandHotkey>,
    /// Chords that command bindings may not claim: the launcher chord.
    reserved_hotkeys: Vec<HotkeyDef>,
    /// Bindings the last [`DesktopHooks::set_command_hotkeys`] dropped as
    /// conflicts (logged once per apply, counted in the status).
    hotkey_conflicts: Vec<HotkeyConflict>,
    /// Wake token shared by every hook thread this controller owns.
    ///
    /// A hidden launcher blocks on the platform wake seam instead of
    /// polling, so a Win+V intercept or a hold/double-tap trigger must
    /// signal it from the thread that produced it: the show path then
    /// starts on the press rather than on the next housekeeping tick.
    notify: TriggerNotify,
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
    pub fn start(clipboard_history_enabled: bool) -> Self {
        let mut hooks = Self {
            clipboard_store: None,
            clipboard_listener: None,
            capture_window: None,
            capture_shutdown: None,
            capture_signal: None,
            capture_thread: None,
            start_menu: None,
            winv: None,
            hyper: None,
            snippets: None,
            hotkeys: Vec::new(),
            command_hook: None,
            hotkey_bindings: Vec::new(),
            reserved_hotkeys: vec![HotkeyDef::launcher_default()],
            hotkey_conflicts: Vec::new(),
            notify: TriggerNotify::new(),
        };
        if !clipboard_history_enabled || zug_platform::dry_run_enabled() {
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
        let Ok(mut store) = open_encrypted_clipboard_store(&path) else {
            return;
        };
        // Retention before capture starts: a DB that grew while Zug was
        // closed never reaches the first Clipboard History list (CLIP-03).
        prune_clipboard_store(&mut store, crate::desktop_catalog::now_unix_millis());
        let store = Arc::new(Mutex::new(store));
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = CaptureSignal::new();
        let window = CaptureWindow::new();
        let thread_store = Arc::clone(&store);
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_signal = Arc::clone(&signal);
        let thread_window = Arc::clone(&window);
        let thread_self_writes = SelfWriteGuard::shared();
        let thread = std::thread::Builder::new()
            .name("zug-clip-capture".to_owned())
            .spawn(move || {
                capture_loop(
                    thread_store,
                    thread_shutdown,
                    thread_signal,
                    thread_window,
                    thread_self_writes,
                )
            });
        let Ok(thread) = thread else {
            return;
        };
        self.clipboard_store = Some(store);
        self.capture_window = Some(window);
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
    ///
    /// Capture itself does not depend on this: the capture thread owns
    /// its own hidden message-only window, so a copy is recorded even
    /// when the launcher window is hidden. This registration is the
    /// launcher's own notification (and stays harmless if GPUI's window
    /// proc ignores the message).
    pub fn set_clipboard_window(&mut self, hwnd: isize) {
        if self.clipboard_store.is_none() {
            return;
        }
        if let Some(previous) = self.clipboard_listener.take() {
            let _ = previous.stop();
        }
        let listener = ClipboardListener { hwnd };
        if listener.start().is_ok() {
            self.clipboard_listener = Some(listener);
        }
        // A fresh registration means the next copy should be picked up
        // without waiting for the next fallback poll tick.
        if let Some(signal) = &self.capture_signal {
            signal.notify();
        }
    }

    /// The shared wake token for this controller's hook threads.
    ///
    /// `main.rs` pushes one clone into the hidden loop's wake set, so a
    /// Win+V intercept or a hold/double-tap trigger shows the launcher on
    /// the press instead of up to one housekeeping interval later. Clones
    /// are signalled by the same hook threads; see
    /// [`Self::tap_hotkey_notifiers`] for the chords registered through
    /// `RegisterHotKey`, which carry their own token.
    pub fn notify(&self) -> TriggerNotify {
        self.notify.clone()
    }

    /// One notifier per registered tap chord (SRCH-07).
    ///
    /// A tap is registered with the platform hotkey thread, which signals
    /// its own token as it queues the trigger, so those chords need one
    /// wake entry each. Hold-to-show / double-tap chords come from this
    /// module's pump instead and are covered by [`Self::notify`].
    pub fn tap_hotkey_notifiers(&self) -> Vec<TriggerNotify> {
        self.hotkeys
            .iter()
            .map(|(_, handle)| handle.notify())
            .collect()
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
                // Wake the hidden launcher from the hook thread itself
                // (CLIP-12): a Win+V press must show Clipboard History on
                // that press, not on the next housekeeping tick. The handler
                // runs on the hook thread and only signals a token.
                if let Some(handle) = &self.winv {
                    let notify = self.notify.clone();
                    handle.set_handler(Arc::new(move || notify.signal()));
                }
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

    /// Registers per-command hotkeys (SRCH-07).
    ///
    /// The bindings are split by mode:
    ///
    /// * [`HotkeyMode::Tap`] goes through
    ///   `zug_platform::hotkey::register_hotkey` (via
    ///   [`HotkeyRegistry::try_register_all`]);
    /// * [`HotkeyMode::HoldToShow`] and [`HotkeyMode::DoubleTapModifier`]
    ///   are fed to the state machines in `zug_search::hotkeys` from one
    ///   dedicated `WH_KEYBOARD_LL` pump thread ([`CommandHotkeyHook`])
    ///   and drained by [`Self::poll_command_hotkey`]. The hook is suppressed in
    ///   lab/dry-run (AGENTS.md §2.2), so those bindings simply stay
    ///   inactive there.
    ///
    /// Previously registered handles are unregistered first, and
    /// re-applying an identical set is a no-op (a config reload must not
    /// churn Win32 registrations).
    pub fn set_command_hotkeys(&mut self, bindings: Vec<CommandHotkey>) {
        if bindings == self.hotkey_bindings {
            return;
        }
        for (_, handle) in self.hotkeys.drain(..) {
            handle.close();
        }
        if let Some(hook) = self.command_hook.take() {
            hook.close();
        }
        self.hotkey_bindings = bindings.clone();
        // Conflicts are resolved before anything is registered, across
        // every mode and against the launcher chord, so a duplicate chord
        // is never handed to the platform (which would silently fall back
        // to a keyboard hook and dispatch both commands).
        let (kept, conflicts) = resolve_command_hotkey_conflicts(&bindings, &self.reserved_hotkeys);
        for conflict in &conflicts {
            tracing::warn!(
                command_id = %conflict.command_id,
                claimed_by = %conflict.claimed_by,
                "command hotkey chord already claimed; binding not registered"
            );
        }
        self.hotkey_conflicts = conflicts;
        let taps = registrable_bindings(kept.clone());
        if !taps.is_empty() {
            let registry = HotkeyRegistry::from_entries(taps);
            let entries = registry.entries();
            let results = registry.try_register_all();
            for (entry, result) in entries.into_iter().zip(results) {
                if let Ok(handle) = result {
                    self.hotkeys.push((entry.command_id.clone(), handle));
                }
            }
        }
        self.command_hook = CommandHotkeyHook::install(&kept, self.notify.clone());
    }

    /// Number of active per-command hotkeys (registered taps plus
    /// hook-driven hold/double-tap bindings).
    pub fn command_hotkey_count(&self) -> usize {
        self.hotkeys.len()
            + self
                .command_hook
                .as_ref()
                .map_or(0, |hook| hook.binding_count())
    }

    /// The binding set the last [`Self::set_command_hotkeys`] applied, for
    /// Settings/diagnostics.
    pub fn command_hotkeys(&self) -> &[CommandHotkey] {
        &self.hotkey_bindings
    }

    /// Drains the next per-command trigger, if any.
    ///
    /// Taps fire on the chord (CORE-01-style) and come back as
    /// `Show`. Hook-driven bindings come from one ordered queue, one
    /// trigger per call: a hold-to-show binding's `Show` once the chord
    /// has been held past its threshold, a double-tap binding's `Show`
    /// on the second modifier tap, and the `Hide` of a hold when the
    /// chord is released. A `Hide` is never returned before its own
    /// `Show`.
    pub fn poll_command_hotkey(&self) -> Option<CommandHotkeyTrigger> {
        for (command_id, handle) in &self.hotkeys {
            if handle.try_recv().is_ok() {
                return Some(CommandHotkeyTrigger::Show(command_id.clone()));
            }
        }
        self.command_hook.as_ref().and_then(CommandHotkeyHook::poll)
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
            command_hotkeys: self.command_hotkey_count(),
            command_hotkey_conflicts: self.hotkey_conflicts.len(),
        }
    }

    /// Stops clipboard capture only: unregisters the clipboard
    /// listener, asks the capture window to close, wakes the capture
    /// thread and joins it with the same 500 ms bound [`Self::close`]
    /// uses, then drops the store handle.
    ///
    /// Every other hook (Start Menu, Win+V, Hyper, snippets, command
    /// hotkeys) is left running. Used when `clipboard_history_enabled`
    /// is turned off at runtime so opting out stops recording
    /// immediately instead of at the next restart. Idempotent: calling
    /// it when capture is already stopped is a no-op. Re-enabling is
    /// restart-only — [`Self::start`] is the only opener — so this
    /// never reopens the store.
    pub fn stop_clipboard_capture(&mut self) {
        if let Some(listener) = self.clipboard_listener.take() {
            let _ = listener.stop();
        }
        if let Some(flag) = self.capture_shutdown.take() {
            flag.store(true, Ordering::Relaxed);
        }
        // `WM_CLOSE` is handled on the capture thread: it unregisters the
        // listener, destroys the window and posts `WM_QUIT`. The thread id
        // fallback covers a window that never got created.
        if let Some(window) = self.capture_window.take() {
            window.request_close();
        }
        if let Some(signal) = self.capture_signal.take() {
            signal.notify();
        }
        if let Some(thread) = self.capture_thread.take() {
            if !join_with_deadline(thread, Duration::from_millis(SHUTDOWN_JOIN_MS)) {
                tracing::warn!(
                    "clipboard capture did not stop within {SHUTDOWN_JOIN_MS} ms; detaching"
                );
            }
        }
        self.clipboard_store = None;
    }

    /// Uninstalls every hook and stops clipboard capture (also on
    /// drop).
    ///
    /// Shutdown is bounded: the clipboard listener is unregistered, the
    /// capture window is asked to close (the pump destroys it, which
    /// posts `WM_QUIT`), the command-hotkey pump is asked to quit, and
    /// each thread is joined with a 500 ms bound before being detached.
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
        if let Some(hook) = self.command_hook.take() {
            hook.close();
        }
        self.hotkey_bindings.clear();
        self.stop_clipboard_capture();
    }
}

impl Drop for DesktopHooks {
    fn drop(&mut self) {
        self.close();
    }
}

impl std::fmt::Debug for DesktopHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Avoid locking the clipboard SQLite store during Debug formatting.
        f.debug_struct("DesktopHooks")
            .field("start_menu_active", &self.start_menu_active())
            .field("winv_active", &self.winv_active())
            .field("hyper_active", &self.hyper_active())
            .field("snippets_active", &self.snippets_active())
            .field("clipboard_active", &self.clipboard_store.is_some())
            .field("command_hotkeys", &self.command_hotkey_count())
            .field("command_hotkey_conflicts", &self.hotkey_conflicts.len())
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

/// Per-command hotkey bindings for `config.toml` (SRCH-07).
///
/// Reads `[command_hotkeys]` from the live `config.toml`
/// ([`zug_config::ConfigPaths`]) and parses it with the pure
/// [`parse_command_hotkeys_toml`]. The launcher-hotkey setting decides
/// whether the four defaults are claimed at all: a blank (or `"none"`)
/// `hotkey` means "claim no global chords", so only chords the user
/// lists explicitly in `[command_hotkeys]` survive.
///
/// `main.rs` calls this on startup and on every config re-read;
/// [`DesktopHooks::set_command_hotkeys`] ignores an unchanged set, so an
/// untouched config costs one small file read per tick and no Win32
/// churn.
///
/// A missing or unreadable file is not an error: it is the first-run
/// state, and the defaults apply.
pub fn command_hotkeys_from_config(snapshot: &ConfigSnapshot) -> Vec<CommandHotkey> {
    let enabled = launcher_hotkey_enabled(&snapshot.app.hotkey);
    let path = zug_config::ConfigPaths::from_env().file(zug_config::ConfigFile::Config);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_command_hotkeys_toml(&text, enabled),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            parse_command_hotkeys_toml("", enabled)
        }
        Err(err) => {
            // No path: the config file sits under the user's profile.
            tracing::warn!(
                "could not read the config for [command_hotkeys]: {err}; keeping defaults"
            );
            parse_command_hotkeys_toml("", enabled)
        }
    }
}

/// Whether the launcher-hotkey setting claims global chords.
///
/// `""` and `"none"` both mean "no launcher chord", and per-command
/// defaults are skipped with it (explicit `[command_hotkeys]` entries
/// still apply).
fn launcher_hotkey_enabled(hotkey: &str) -> bool {
    let hotkey = hotkey.trim();
    !hotkey.is_empty() && !hotkey.eq_ignore_ascii_case("none")
}

/// Parses the `[command_hotkeys]` table of a `config.toml` document.
///
/// The table maps a command id to one of two shapes:
///
/// ```toml
/// [command_hotkeys]
/// clipboard-history = "Ctrl+Alt+Shift+V"                 # tap
/// search-files = "none"                                  # disabled
/// quick-ai = { hotkey = "Ctrl+Alt+Shift+A", mode = "hold-to-show", hold_ms = 500 }
/// open-settings = { hotkey = "Shift", mode = "double-tap", double_tap_ms = 300 }
/// ```
///
/// * Without a `[command_hotkeys]` table the defaults are claimed when
///   `launcher_hotkey_enabled`, and nothing is claimed when it is false.
/// * With the table, the defaults are the starting point (subject to the
///   same switch) and each entry overrides one command: a string is a tap
///   binding, `""` / `"none"` / `"disabled"` removes that command's
///   hotkey, and an inline table picks the mode and its timing.
/// * Invalid entries (unknown mode, unparseable chord, wrong type) are
///   ignored with a `tracing::warn` instead of aborting the whole table,
///   so one typo cannot silently disable every other hotkey.
///
/// The reader is a deliberately small TOML subset (one entry per line,
/// double- or single-quoted strings, integer values, inline tables):
/// `zug-app` has no TOML dependency, and `zug-config` writes exactly this
/// shape. Arrays and multi-line tables are not supported and are ignored.
pub fn parse_command_hotkeys_toml(
    toml_text: &str,
    launcher_hotkey_enabled: bool,
) -> Vec<CommandHotkey> {
    let mut bindings = if launcher_hotkey_enabled {
        default_command_hotkeys()
    } else {
        Vec::new()
    };
    let Some(entries) = command_hotkeys_table(toml_text) else {
        return bindings;
    };
    let mut command_ids: Vec<String> = entries.iter().map(|(id, _)| id.clone()).collect();
    command_ids.sort();
    for command_id in command_ids {
        let Some((_, raw)) = entries.iter().find(|(id, _)| *id == command_id) else {
            continue;
        };
        if let Err(reason) = apply_command_hotkey_override(&mut bindings, &command_id, raw) {
            tracing::warn!("config.toml [command_hotkeys].{command_id}: {reason}; ignored");
        }
    }
    bindings
}

/// Applies one `[command_hotkeys]` entry to `bindings`.
///
/// Returns a human-readable reason when the entry is invalid; the caller
/// logs it and keeps the previous binding.
fn apply_command_hotkey_override(
    bindings: &mut Vec<CommandHotkey>,
    command_id: &str,
    raw: &str,
) -> Result<(), String> {
    let raw = raw.trim();
    if raw.starts_with('{') {
        let fields = parse_inline_table(raw)?;
        let hotkey = fields
            .get("hotkey")
            .ok_or_else(|| "an inline table needs a `hotkey`".to_owned())?;
        if hotkey_is_disabled(hotkey) {
            remove_command_hotkey(bindings, command_id);
            return Ok(());
        }
        let def = parse_hotkey_chord(hotkey)
            .ok_or_else(|| format!("`{hotkey}` is not a hotkey chord"))?;
        let mode = fields.get("mode").map_or("tap", String::as_str);
        match mode.trim().to_ascii_lowercase().as_str() {
            "tap" => upsert_command_hotkey(bindings, CommandHotkey::tap(command_id, def)),
            "hold-to-show" | "hold" => {
                let hold_ms =
                    parse_hotkey_ms(fields.get("hold_ms"))?.unwrap_or(DEFAULT_HOLD_THRESHOLD_MS);
                upsert_command_hotkey(bindings, CommandHotkey::hold(command_id, def, hold_ms));
            }
            "double-tap" | "double_tap" => {
                if def.ctrl || def.alt || def.shift || def.win {
                    tracing::warn!(
                        "config.toml [command_hotkeys].{command_id}: a double-tap binding watches the \
                         modifier itself; extra modifiers are ignored"
                    );
                }
                let window_ms = parse_hotkey_ms(fields.get("double_tap_ms"))?
                    .unwrap_or(DEFAULT_DOUBLE_TAP_WINDOW_MS);
                upsert_command_hotkey(
                    bindings,
                    CommandHotkey::double_tap(command_id, def.vk, window_ms),
                );
            }
            other => return Err(format!("unknown mode `{other}`")),
        }
        return Ok(());
    }
    let chord = parse_toml_string(raw)
        .ok_or_else(|| "expected a quoted hotkey string or an inline table".to_owned())?;
    if hotkey_is_disabled(&chord) {
        remove_command_hotkey(bindings, command_id);
        return Ok(());
    }
    let def =
        parse_hotkey_chord(&chord).ok_or_else(|| format!("`{chord}` is not a hotkey chord"))?;
    upsert_command_hotkey(bindings, CommandHotkey::tap(command_id, def));
    Ok(())
}

/// `true` for the documented "no hotkey" spellings.
fn hotkey_is_disabled(value: &str) -> bool {
    let value = value.trim();
    value.is_empty() || value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("disabled")
}

/// Replaces (or appends) the binding for `binding.command_id`.
fn upsert_command_hotkey(bindings: &mut Vec<CommandHotkey>, binding: CommandHotkey) {
    match bindings
        .iter_mut()
        .find(|existing| existing.command_id == binding.command_id)
    {
        Some(existing) => *existing = binding,
        None => bindings.push(binding),
    }
}

/// Drops the binding for `command_id`.
fn remove_command_hotkey(bindings: &mut Vec<CommandHotkey>, command_id: &str) {
    bindings.retain(|binding| binding.command_id != command_id);
}

/// Parses a `hold_ms` / `double_tap_ms` value.
fn parse_hotkey_ms(value: Option<&String>) -> Result<Option<u64>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    value
        .trim()
        .parse::<u64>()
        .map(|ms| Some(ms.max(1)))
        .map_err(|_| format!("`{value}` is not a whole number of milliseconds"))
}

/// Parses one chord (`"Ctrl+Alt+Shift+V"`, `"Shift"`, `"F13"`).
///
/// Modifiers are `Ctrl`/`Control`, `Alt`, `Shift`, `Win`/`Super`/`Meta`
/// (case-insensitive). A chord that is nothing but modifiers — `"Shift"`
/// for a double-tap binding — treats the last one as the key itself, so
/// its modifier bit is not set. Returns `None` for an empty chord, an
/// unknown key, or two key segments ("A+B").
pub fn parse_hotkey_chord(chord: &str) -> Option<zug_platform::hotkey::HotkeyDef> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut key: Option<&str> = None;
    let mut last_modifier: Option<ChordModifier> = None;
    for part in chord.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        let modifier = ChordModifier::parse(part);
        match modifier {
            Some(modifier) => {
                match modifier {
                    ChordModifier::Ctrl => ctrl = true,
                    ChordModifier::Alt => alt = true,
                    ChordModifier::Shift => shift = true,
                    ChordModifier::Win => win = true,
                }
                last_modifier = Some(modifier);
            }
            None => {
                if key.is_some() {
                    return None;
                }
                key = Some(part);
                last_modifier = None;
            }
        }
    }
    let vk = match key {
        Some(key) => virtual_key_for(key)?,
        // A lone modifier is its own key (double Shift, double Ctrl).
        None => match last_modifier? {
            ChordModifier::Ctrl => {
                ctrl = false;
                vk_for_modifier(ChordModifier::Ctrl)
            }
            ChordModifier::Alt => {
                alt = false;
                vk_for_modifier(ChordModifier::Alt)
            }
            ChordModifier::Shift => {
                shift = false;
                vk_for_modifier(ChordModifier::Shift)
            }
            ChordModifier::Win => {
                win = false;
                vk_for_modifier(ChordModifier::Win)
            }
        },
    };
    Some(zug_platform::hotkey::HotkeyDef {
        ctrl,
        alt,
        shift,
        win,
        vk,
        no_repeat: true,
    })
}

/// The chord modifiers [`parse_hotkey_chord`] understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChordModifier {
    Ctrl,
    Alt,
    Shift,
    Win,
}

impl ChordModifier {
    fn parse(part: &str) -> Option<Self> {
        match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(Self::Ctrl),
            "alt" => Some(Self::Alt),
            "shift" => Some(Self::Shift),
            "win" | "super" | "meta" => Some(Self::Win),
            _ => None,
        }
    }
}

/// Generic virtual-key for a chord modifier (used when a lone modifier is
/// the chord's key).
fn vk_for_modifier(modifier: ChordModifier) -> u32 {
    match modifier {
        ChordModifier::Ctrl => zug_platform::hotkey::VK_CONTROL,
        ChordModifier::Alt => zug_platform::hotkey::VK_MENU,
        ChordModifier::Shift => zug_platform::hotkey::VK_SHIFT,
        ChordModifier::Win => zug_platform::hotkey::VK_LWIN,
    }
}

/// Virtual-key for a chord's key segment.
fn virtual_key_for(name: &str) -> Option<u32> {
    let lower = name.trim().to_ascii_lowercase();
    let named = match lower.as_str() {
        "space" => Some(zug_platform::hotkey::VK_SPACE),
        "tab" => Some(0x0009),
        "enter" | "return" => Some(0x000D),
        "esc" | "escape" => Some(0x001B),
        "backspace" => Some(0x0008),
        "delete" | "del" => Some(0x002E),
        "insert" | "ins" => Some(0x002D),
        "home" => Some(0x0024),
        "end" => Some(0x0023),
        "pageup" | "pgup" => Some(0x0021),
        "pagedown" | "pgdn" => Some(0x0022),
        "left" | "arrowleft" => Some(0x0025),
        "up" | "arrowup" => Some(0x0026),
        "right" | "arrowright" => Some(0x0027),
        "down" | "arrowdown" => Some(0x0028),
        "minus" => Some(0x00BD),
        "plus" | "equal" => Some(0x00BB),
        "comma" => Some(0x00BC),
        "period" => Some(0x00BE),
        "slash" => Some(0x00BF),
        "semicolon" => Some(0x00BA),
        "quote" => Some(0x00DE),
        "backslash" => Some(0x00DC),
        "backtick" | "grave" => Some(0x00C0),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if let Some(number) = lower.strip_prefix('f') {
        if let Ok(number) = number.parse::<u32>() {
            if (1..=24).contains(&number) {
                return Some(0x0070 + number - 1);
            }
        }
    }
    let mut chars = lower.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if ch.is_ascii_alphabetic() {
        return Some(ch.to_ascii_uppercase() as u32);
    }
    if ch.is_ascii_digit() {
        return Some(ch as u32);
    }
    match ch {
        '-' => Some(0x00BD),
        '=' => Some(0x00BB),
        '[' => Some(0x00DB),
        ']' => Some(0x00DD),
        ';' => Some(0x00BA),
        '\'' => Some(0x00DE),
        ',' => Some(0x00BC),
        '.' => Some(0x00BE),
        '/' => Some(0x00BF),
        '\\' => Some(0x00DC),
        '`' => Some(0x00C0),
        _ => None,
    }
}

/// Reads the entries of the `[command_hotkeys]` table as `(id, raw value)`.
///
/// `None` when the table does not appear at all, `Some(entries)` (possibly
/// empty) when it does. Every other table header ends the section, so
/// unrelated config keys are never mistaken for hotkey entries.
fn command_hotkeys_table(toml_text: &str) -> Option<Vec<(String, String)>> {
    let mut inside = false;
    let mut found = false;
    let mut entries: Vec<(String, String)> = Vec::new();
    for line in toml_text.lines() {
        let line = strip_toml_comment(line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            inside = line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
                .is_some_and(|name| name.trim() == "command_hotkeys");
            found |= inside;
            continue;
        }
        if !inside {
            continue;
        }
        match split_assignment(line) {
            Some((key, value)) => entries.push((key, value)),
            // Never echo the raw line: it is unparsed user config.
            None => tracing::warn!(
                "config.toml [command_hotkeys]: ignoring an unparsable line ({} chars)",
                line.len()
            ),
        }
    }
    found.then_some(entries)
}

/// Splits `key = value` at the first `=` outside quotes.
fn split_assignment(line: &str) -> Option<(String, String)> {
    let index = index_outside_quotes(line, '=')?;
    let key = line[..index].trim();
    let key = parse_toml_string(key).unwrap_or_else(|| key.to_owned());
    let value = line[index + 1..].trim();
    if key.is_empty() || value.is_empty() {
        return None;
    }
    Some((key.trim().to_owned(), value.to_owned()))
}

/// Parses `{ a = "x", b = 3 }` into its raw field values.
fn parse_inline_table(raw: &str) -> Result<std::collections::HashMap<String, String>, String> {
    let raw = raw.trim();
    let inner = raw
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .ok_or_else(|| "an inline table must open and close on one line".to_owned())?;
    let mut fields: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for part in split_outside_quotes(inner, ',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let index = index_outside_quotes(part, '=')
            .ok_or_else(|| format!("`{part}` is not a `key = value` pair"))?;
        let key = part[..index].trim();
        let key = parse_toml_string(key).unwrap_or_else(|| key.to_owned());
        let value = part[index + 1..].trim();
        if key.is_empty() || value.is_empty() {
            return Err(format!("`{part}` is not a `key = value` pair"));
        }
        // Strings keep their unquoted text; integers stay verbatim.
        let value = parse_toml_string(value).unwrap_or_else(|| value.to_owned());
        fields.insert(key.trim().to_ascii_lowercase(), value);
    }
    Ok(fields)
}

/// Removes a `#` comment that is not inside a quoted string.
fn strip_toml_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        match quote {
            Some(active) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && active == '"' {
                    escaped = true;
                } else if ch == active {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '#' => return &line[..index],
                _ => {}
            },
        }
    }
    line
}

/// Index of the first `separator` outside a quoted string.
fn index_outside_quotes(line: &str, separator: char) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        match quote {
            Some(active) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && active == '"' {
                    escaped = true;
                } else if ch == active {
                    quote = None;
                }
            }
            None => {
                if ch == separator {
                    return Some(index);
                }
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                }
            }
        }
    }
    None
}

/// Splits `line` at every `separator` outside a quoted string.
fn split_outside_quotes(line: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = line;
    while let Some(index) = index_outside_quotes(rest, separator) {
        parts.push(&rest[..index]);
        rest = &rest[index + separator.len_utf8()..];
    }
    parts.push(rest);
    parts
}

/// Parses a TOML string (`"Ctrl+Alt+V"` or `'Ctrl+Alt+V'`).
fn parse_toml_string(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let mut chars = raw.chars();
    let quote = chars.next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut out = String::new();
    loop {
        let ch = chars.next()?;
        if ch == quote {
            return Some(out);
        }
        if ch == '\\' && quote == '"' {
            let escaped = chars.next()?;
            out.push(match escaped {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            });
            continue;
        }
        out.push(ch);
    }
}

/// Keeps the bindings `RegisterHotKey` can install.
///
/// `HotkeyMode::HoldToShow` and `HotkeyMode::DoubleTapModifier` fire from
/// the `WH_KEYBOARD_LL` machines in `zug_search::hotkeys`
/// ([`CommandHotkeyHook`]) rather than from `RegisterHotKey`; registering
/// them as plain taps would fire at the wrong moment, so
/// [`DesktopHooks::set_command_hotkeys`] splits them out with this filter.
pub fn registrable_bindings(
    bindings: impl IntoIterator<Item = CommandHotkey>,
) -> Vec<CommandHotkey> {
    bindings
        .into_iter()
        .filter(|binding| binding.mode == HotkeyMode::Tap)
        .collect()
}

/// A command binding dropped because its chord is already claimed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyConflict {
    /// The binding that was not registered.
    pub command_id: String,
    /// Who holds the chord: `"launcher"` or the command id of the earlier
    /// binding that won it.
    pub claimed_by: String,
}

/// The identity a chord is claimed under.
///
/// A double-tap binding uses only its modifier key (`vk`); its other
/// modifier flags are ignored at runtime, so two double-tap bindings on the
/// same key conflict whatever flags they carry. Every other mode claims the
/// full chord.
fn chord_claim_key(binding: &CommandHotkey) -> HotkeyDef {
    match binding.mode {
        HotkeyMode::DoubleTapModifier => HotkeyDef {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: binding.def.vk,
            no_repeat: false,
        },
        _ => HotkeyDef {
            no_repeat: false,
            ..binding.def
        },
    }
}

/// Splits `bindings` into the ones that may be armed and the ones that
/// conflict (SRCH-07 audit fix).
///
/// Every chord in `reserved` (the launcher chord) is claimed first, then
/// the bindings are walked in order across **all** modes: the first binding
/// for a chord is kept and every later one is reported as a
/// [`HotkeyConflict`] instead of being registered. Pure, so the rule is
/// unit-testable without Win32.
pub fn resolve_command_hotkey_conflicts(
    bindings: &[CommandHotkey],
    reserved: &[HotkeyDef],
) -> (Vec<CommandHotkey>, Vec<HotkeyConflict>) {
    let mut claimed: std::collections::HashMap<HotkeyDef, String> = reserved
        .iter()
        .map(|def| {
            (
                HotkeyDef {
                    no_repeat: false,
                    ..*def
                },
                "launcher".to_owned(),
            )
        })
        .collect();
    let mut kept = Vec::with_capacity(bindings.len());
    let mut conflicts = Vec::new();
    for binding in bindings {
        let key = chord_claim_key(binding);
        match claimed.get(&key) {
            Some(owner) => conflicts.push(HotkeyConflict {
                command_id: binding.command_id.clone(),
                claimed_by: owner.clone(),
            }),
            None => {
                claimed.insert(key, binding.command_id.clone());
                kept.push(binding.clone());
            }
        }
    }
    (kept, conflicts)
}

// ── Hold-to-show / double-tap dispatcher (SRCH-07) ──

/// What a fed key event or a poll decided for one per-command binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandHotkeyTrigger {
    /// Run/show `command_id`: a double tap fired or a hold passed its
    /// threshold.
    Show(String),
    /// `command_id` was shown by a hold and the chord is now released.
    Hide(String),
}

/// The pure `HoldToShow` + `DoubleTapModifier` dispatcher (SRCH-07).
///
/// One [`HoldToShowStateMachine`] per hold binding and one
/// [`DoubleTapModifierStateMachine`] per double-tap binding; `Tap`
/// bindings never enter here because `RegisterHotKey` fires them
/// directly. Feeding synthetic [`KeyEvent`]s and a `now_ms` makes the
/// whole verdict unit-testable without a keyboard hook, and the live
/// `WH_KEYBOARD_LL` pump drives exactly this type.
#[derive(Debug, Default)]
pub struct CommandHotkeyMachines {
    holds: Vec<(String, HoldToShowStateMachine)>,
    double_taps: Vec<(String, DoubleTapModifierStateMachine)>,
    showing: Option<String>,
}

impl CommandHotkeyMachines {
    /// Builds the machines for every non-tap binding in `bindings`.
    pub fn new(bindings: &[CommandHotkey]) -> Self {
        let mut machines = Self::default();
        for binding in bindings {
            match binding.mode {
                HotkeyMode::Tap => {}
                HotkeyMode::HoldToShow => machines.holds.push((
                    binding.command_id.clone(),
                    HoldToShowStateMachine::new(binding.def, binding.hold_threshold_ms),
                )),
                HotkeyMode::DoubleTapModifier => machines.double_taps.push((
                    binding.command_id.clone(),
                    DoubleTapModifierStateMachine::new(
                        binding.def.vk,
                        binding.double_tap_window_ms,
                    ),
                )),
            }
        }
        machines
    }

    /// Number of hook-driven bindings.
    pub fn len(&self) -> usize {
        self.holds.len() + self.double_taps.len()
    }

    /// `true` when no hold or double-tap binding is configured.
    pub fn is_empty(&self) -> bool {
        self.holds.is_empty() && self.double_taps.is_empty()
    }

    /// The command currently shown by a hold, if any.
    pub fn showing(&self) -> Option<&str> {
        self.showing.as_deref()
    }

    /// Clears pressed state, arming and any ongoing hold.
    pub fn reset(&mut self) {
        for (_, machine) in &mut self.holds {
            machine.reset();
        }
        for (_, machine) in &mut self.double_taps {
            machine.reset();
        }
        self.showing = None;
    }

    /// Feeds one key event at `now_ms` and returns every trigger it
    /// decided.
    pub fn feed(&mut self, event: KeyEvent, now_ms: u64) -> Vec<CommandHotkeyTrigger> {
        let mut triggers = Vec::new();
        for (command_id, machine) in &mut self.holds {
            match machine.feed(event, now_ms) {
                HoldOutcome::Show => {
                    self.showing = Some(command_id.clone());
                    triggers.push(CommandHotkeyTrigger::Show(command_id.clone()));
                }
                HoldOutcome::Hide => {
                    if self.showing.as_deref() == Some(command_id.as_str()) {
                        self.showing = None;
                    }
                    triggers.push(CommandHotkeyTrigger::Hide(command_id.clone()));
                }
                HoldOutcome::Ignored
                | HoldOutcome::PressStarted
                | HoldOutcome::RepeatSuppressed
                | HoldOutcome::InjectedIgnored
                | HoldOutcome::AltGrSuppressed
                | HoldOutcome::ChordMismatch => {}
            }
        }
        for (command_id, machine) in &mut self.double_taps {
            if machine.feed(event, now_ms) == DoubleTapOutcome::Triggered {
                self.showing = Some(command_id.clone());
                triggers.push(CommandHotkeyTrigger::Show(command_id.clone()));
            }
        }
        triggers
    }

    /// Reports hold-threshold transitions at `now_ms` (the pump calls this
    /// from a timer, because a held chord produces no further events).
    pub fn poll(&mut self, now_ms: u64) -> Vec<CommandHotkeyTrigger> {
        let mut triggers = Vec::new();
        for (command_id, machine) in &mut self.holds {
            if machine.poll(now_ms) == HoldOutcome::Show {
                self.showing = Some(command_id.clone());
                triggers.push(CommandHotkeyTrigger::Show(command_id.clone()));
            }
        }
        triggers
    }
}

/// One live `WH_KEYBOARD_LL` pump behind the non-tap bindings.
struct CommandHotkeyHook {
    bindings: Vec<CommandHotkey>,
    receiver: mpsc::Receiver<CommandHotkeyTrigger>,
    pending: Mutex<CommandHotkeyPending>,
    shutdown: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Hold/double-tap triggers drained from the pump, in arrival order.
///
/// One queue for both kinds, so a hold's `Hide` can never overtake its own
/// `Show`.
#[derive(Default)]
struct CommandHotkeyPending {
    queue: VecDeque<CommandHotkeyTrigger>,
}

impl CommandHotkeyPending {
    /// Appends `trigger`. A `Hide` for a command whose `Show` is still
    /// queued means the hold ended before its show ran: that `Show` is
    /// cancelled so the command never runs. The `Hide` stays queued and
    /// hides a visible launcher, so the net result is hidden with no
    /// dispatch.
    fn push(&mut self, trigger: CommandHotkeyTrigger) {
        if let CommandHotkeyTrigger::Hide(command_id) = &trigger {
            let pending_show = self.queue.iter().rposition(
                |queued| matches!(queued, CommandHotkeyTrigger::Show(id) if id == command_id),
            );
            if let Some(index) = pending_show {
                self.queue.remove(index);
            }
        }
        self.queue.push_back(trigger);
    }

    /// The next trigger in arrival order, if any.
    fn pop(&mut self) -> Option<CommandHotkeyTrigger> {
        self.queue.pop_front()
    }
}

impl CommandHotkeyHook {
    /// Installs the pump when `bindings` has at least one non-tap entry.
    ///
    /// Lab/dry-run never installs a keyboard hook (AGENTS.md §2.2): the
    /// refusal is recorded as a `SetWindowsHookExW` dry-run line and no
    /// thread, window or hook exists.
    fn install(bindings: &[CommandHotkey], notify: TriggerNotify) -> Option<Self> {
        let hook_bindings: Vec<CommandHotkey> = bindings
            .iter()
            .filter(|binding| binding.mode != HotkeyMode::Tap)
            .cloned()
            .collect();
        if hook_bindings.is_empty() {
            return None;
        }
        if zug_platform::lab_mode()
            || !zug_platform::keyboard_hooks_allowed()
            || zug_platform::dry_run_enabled()
        {
            let modes: Vec<&str> = hook_bindings
                .iter()
                .map(|binding| binding.mode.as_str())
                .collect();
            let _ = zug_platform::skip_if_dry_run(
                "SetWindowsHookExW",
                format!(
                    "idHook=WH_KEYBOARD_LL modes=[{}] (suppressed: lab mode, no hook installed)",
                    modes.join(",")
                ),
            );
            return None;
        }
        #[cfg(windows)]
        {
            Self::install_windows(hook_bindings, notify)
        }
        #[cfg(not(windows))]
        {
            let _ = (hook_bindings, notify);
            None
        }
    }

    /// Number of hook-driven bindings the pump owns.
    fn binding_count(&self) -> usize {
        self.bindings.len()
    }

    /// Drains the channel into the pending queue, then returns the next
    /// trigger in order, if any.
    fn poll(&self) -> Option<CommandHotkeyTrigger> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        while let Ok(trigger) = self.receiver.try_recv() {
            pending.push(trigger);
        }
        pending.pop()
    }

    /// Stops the pump: sets the shutdown flag, posts `WM_QUIT` to its
    /// thread and joins it with a bounded wait.
    fn close(mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        {
            let thread_id = self.thread_id.load(Ordering::Acquire);
            if thread_id != 0 {
                use windows::Win32::Foundation::{LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
                // SAFETY: `thread_id` is the hook pump's Win32 thread id,
                // recorded when its message queue was created.
                let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
        }
        if let Some(thread) = self.thread.take() {
            if !join_with_deadline(thread, Duration::from_millis(SHUTDOWN_JOIN_MS)) {
                tracing::warn!(
                    "command hotkey hook did not stop within {SHUTDOWN_JOIN_MS} ms; detaching"
                );
            }
        }
    }

    /// Spawns the `WH_KEYBOARD_LL` pump and waits for its readiness
    /// handshake.
    #[cfg(windows)]
    fn install_windows(bindings: Vec<CommandHotkey>, notify: TriggerNotify) -> Option<Self> {
        let (tx, receiver) = mpsc::channel::<CommandHotkeyTrigger>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_id = Arc::new(AtomicU32::new(0));
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_id_for_thread = Arc::clone(&thread_id);
        let thread_bindings = bindings.clone();
        let spawned = std::thread::Builder::new()
            .name("zug-command-hotkeys".to_owned())
            .spawn(move || {
                command_hook_thread(
                    thread_bindings,
                    tx,
                    thread_shutdown,
                    thread_id_for_thread,
                    ready_tx,
                    notify,
                )
            });
        let thread = match spawned {
            Ok(thread) => thread,
            Err(err) => {
                tracing::warn!("command hotkey hook thread failed to start: {err}");
                return None;
            }
        };
        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => Some(Self {
                bindings,
                receiver,
                pending: Mutex::new(CommandHotkeyPending::default()),
                shutdown,
                thread_id,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                tracing::warn!("command hotkey hook installation failed: {err}");
                let _ = join_with_deadline(thread, Duration::from_millis(SHUTDOWN_JOIN_MS));
                None
            }
            Err(err) => {
                tracing::warn!("command hotkey hook did not report readiness: {err}");
                shutdown.store(true, Ordering::Relaxed);
                #[cfg(windows)]
                {
                    let tid = thread_id.load(Ordering::Acquire);
                    if tid != 0 {
                        use windows::Win32::Foundation::{LPARAM, WPARAM};
                        use windows::Win32::UI::WindowsAndMessaging::{
                            PostThreadMessageW, WM_QUIT,
                        };
                        // SAFETY: see `Self::close`.
                        let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
                    }
                }
                let _ = join_with_deadline(thread, Duration::from_millis(SHUTDOWN_JOIN_MS));
                None
            }
        }
    }
}

/// Monotonic milliseconds on one shared clock, for the hook callback and
/// the hold timer (the `KBDLLHOOKSTRUCT.time` field is a different,
/// wrapping clock and is not used for thresholds).
#[cfg(windows)]
fn hook_now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Thread-local state for the `WH_KEYBOARD_LL` callback.
///
/// `WH_KEYBOARD_LL` delivers on the installing thread, so the machines and
/// the sender live in thread-local storage: no locks and no cross-thread
/// state inside the callback, well within the Windows low-level hook
/// timeout.
#[cfg(windows)]
struct CommandHookState {
    machines: CommandHotkeyMachines,
    triggers: mpsc::Sender<CommandHotkeyTrigger>,
    /// Signalled after each trigger is queued, so the consumer wakes
    /// instead of waiting for its next poll tick.
    notify: TriggerNotify,
}

#[cfg(windows)]
std::thread_local! {
    static COMMAND_HOOK_STATE: std::cell::RefCell<Option<CommandHookState>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs the hook pump on its own thread: hidden message-only window,
/// `WH_KEYBOARD_LL`, a hold-poll timer and a blocking `GetMessageW` loop.
#[cfg(windows)]
fn command_hook_thread(
    bindings: Vec<CommandHotkey>,
    triggers: mpsc::Sender<CommandHotkeyTrigger>,
    shutdown: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    ready_tx: mpsc::Sender<Result<(), String>>,
    notify: TriggerNotify,
) {
    use windows::core::w;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetTimer, SetWindowsHookExW, HWND_MESSAGE, WH_KEYBOARD_LL,
        WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    // SAFETY: returns the current Win32 thread identifier.
    thread_id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    // Creating the window also creates this thread's message queue, which
    // is what `PostThreadMessageW(WM_QUIT)` in `close` needs.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("zug-command-hotkeys"),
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
        Err(err) => {
            let _ = ready_tx.send(Err(format!("CreateWindowExW failed: {err}")));
            return;
        }
    };
    // SAFETY: `command_low_level_proc` follows the Win32 hook contract (it
    // dereferences `lparam` only when `code == HC_ACTION`, does no I/O, and
    // always chains with CallNextHookEx).
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(command_low_level_proc), None, 0) };
    let hook = match hook {
        Ok(hook) => hook,
        Err(err) => {
            let _ = ready_tx.send(Err(format!("SetWindowsHookExW failed: {err}")));
            // SAFETY: `hwnd` was created on this thread above.
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        }
    };
    COMMAND_HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = Some(CommandHookState {
            machines: CommandHotkeyMachines::new(&bindings),
            triggers,
            notify,
        });
    });
    // Hold-to-show needs a clock tick even while the user holds the chord
    // still. The timer posts WM_TIMER to this thread's queue, waking the
    // blocking GetMessageW without polling in a loop.
    // SAFETY: a thread timer (no window) posts WM_TIMER to this queue and
    // is killed below.
    let timer = unsafe { SetTimer(None, COMMAND_HOLD_TIMER_ID, COMMAND_HOLD_POLL_MS, None) };
    let needs_hold_timer = bindings
        .iter()
        .any(|b| matches!(b.mode, HotkeyMode::HoldToShow));
    if timer == 0 && needs_hold_timer {
        // SAFETY: unhook + destroy window before reporting failure so no hook leaks.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(hook) };
        COMMAND_HOOK_STATE.with(|cell| {
            *cell.borrow_mut() = None;
        });
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = ready_tx.send(Err("SetTimer failed for HoldToShow command hook".to_owned()));
        return;
    }
    let _ = ready_tx.send(Ok(()));
    run_command_pump(&shutdown, hook);
    if timer != 0 {
        use windows::Win32::UI::WindowsAndMessaging::KillTimer;
        // SAFETY: `timer` is the id returned by SetTimer above on this
        // thread; no other timer uses it.
        let _ = unsafe { KillTimer(None, timer) };
    }
    COMMAND_HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    // SAFETY: `hwnd` was created on this thread and is destroyed once.
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// Blocking pump: `GetMessageW` sleeps until a key event, a hold timer tick
/// or `WM_QUIT` arrives. The hook thread unhooks itself before exiting.
#[cfg(windows)]
fn run_command_pump(
    shutdown: &Arc<AtomicBool>,
    hook: windows::Win32::UI::WindowsAndMessaging::HHOOK,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, TranslateMessage, UnhookWindowsHookEx, MSG, WM_TIMER,
    };
    loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid storage for one message; GetMessageW
        // blocks until a message arrives and returns 0 on WM_QUIT.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        if msg.hwnd.0.is_null() {
            // Thread messages: the hold timer (WM_TIMER).
            if msg.message == WM_TIMER {
                poll_hold_thresholds();
            }
            continue;
        }
        // SAFETY: `msg` was filled by GetMessageW above.
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    // SAFETY: `hook` was returned by SetWindowsHookExW on this thread and
    // is unhooked here exactly once.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
}

/// Reports hold-threshold transitions from the hook thread.
#[cfg(windows)]
fn poll_hold_thresholds() {
    let now_ms = hook_now_ms();
    COMMAND_HOOK_STATE.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        if let Some(state) = slot.as_mut() {
            for trigger in state.machines.poll(now_ms) {
                let _ = state.triggers.send(trigger);
                state.notify.signal();
            }
        }
    });
}

/// `WH_KEYBOARD_LL` callback for the hold/double-tap machines.
///
/// It never swallows a key: the chord reaches the focused app as usual,
/// and only the machines' verdicts are forwarded to the controller. No
/// logging, allocation-light, and a `try_borrow_mut` so a re-entrant call
/// can never panic inside the hook.
#[cfg(windows)]
unsafe extern "system" fn command_low_level_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    if code != 0 || lparam.0 == 0 {
        // SAFETY: the hook contract permits chaining any code untouched.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: per the Win32 hook contract, `lparam` points at a valid
    // KBDLLHOOKSTRUCT when `code == HC_ACTION`; the struct outlives the call.
    let ks = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let down = match wparam.0 {
        x if x == WM_KEYDOWN as usize || x == WM_SYSKEYDOWN as usize => true,
        x if x == WM_KEYUP as usize || x == WM_SYSKEYUP as usize => false,
        _ => {
            // SAFETY: see above; not a key transition we consume.
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
    };
    let event = KeyEvent {
        vk: ks.vkCode,
        flags: ks.flags.0,
        down,
    };
    let now_ms = hook_now_ms();
    COMMAND_HOOK_STATE.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        if let Some(state) = slot.as_mut() {
            for trigger in state.machines.feed(event, now_ms) {
                let _ = state.triggers.send(trigger);
                state.notify.signal();
            }
        }
    });
    // SAFETY: every code path above chains to the next hook exactly once.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Wake + shutdown signal for the fallback capture loop.
///
/// A condition variable instead of a fixed 1 s sleep: `close()` wakes the
/// loop immediately (bounded shutdown) and a fresh clipboard registration
/// is picked up on the next tick instead of a second later. The live
/// message-window path blocks in `GetMessageW` instead and needs no
/// signal, so this only drives [`polling_capture_loop`].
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
/// A copy is inspected exactly once — on the `WM_CLIPBOARDUPDATE` (or the
/// single poll tick) whose sequence advanced — and a copy the privacy
/// filter dropped is **never** revisited under whatever app happens to be
/// in front then.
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
/// The live path owns a hidden message-only window and blocks in
/// `GetMessageW`, so `WM_CLIPBOARDUPDATE` starts the capture immediately
/// — no polling, no latency, no idle CPU. The sequence gate stays as a
/// cheap guard against duplicate notifications.
///
/// The polling path below is only the fallback (no message-only window,
/// or a non-Windows build). Either way the clipboard read and the
/// privacy filter run outside the store lock, which is taken only for the
/// insert.
fn capture_loop(
    store: Arc<Mutex<ClipboardStore>>,
    shutdown: Arc<AtomicBool>,
    signal: Arc<CaptureSignal>,
    window: Arc<CaptureWindow>,
    self_writes: Arc<SelfWriteGuard>,
) {
    #[cfg(windows)]
    if run_capture_message_loop(&store, &shutdown, &window, &self_writes).is_ok() {
        return;
    }
    let _ = &window;
    polling_capture_loop(store, shutdown, signal, self_writes);
}

/// Sequence-gated capture session shared by the message loop: the
/// privacy filter is compiled once, and the sequence gate keeps a
/// duplicate `WM_CLIPBOARDUPDATE` from re-reading the same copy.
struct CaptureSession {
    filter: Option<PrivacyFilter>,
    tracker: SequenceTracker,
    self_writes: Arc<SelfWriteGuard>,
    prune: PruneSchedule,
}

impl CaptureSession {
    fn new(self_writes: Arc<SelfWriteGuard>) -> Self {
        Self {
            filter: PrivacyFilter::with_defaults().ok(),
            tracker: SequenceTracker::default(),
            self_writes,
            prune: PruneSchedule::new(),
        }
    }

    /// Captures the clipboard now, because the owner just changed it.
    ///
    /// Attribution reads `GetClipboardOwner()` in the same callback the
    /// update arrived in, so the recorded source is the app that *made*
    /// this copy — never whatever window happens to be in front by the
    /// time the launcher gets to it. Retention pruning rides along here so
    /// a session prunes even when the hourly `WM_TIMER` could not be armed.
    fn capture_now(&mut self, store: &Mutex<ClipboardStore>) {
        if self.prune.due() {
            prune_shared_store(store, crate::desktop_catalog::now_unix_millis());
        }
        let Some(sequence) = clipboard_sequence_number() else {
            return;
        };
        // Our own write: skip before the owner/foreground lookups too.
        if self.self_writes.contains(sequence) {
            self.tracker.observe(sequence);
            return;
        }
        let source = capture_source_app();
        let _ = capture_sequence(
            &mut self.tracker,
            sequence,
            &source,
            self.filter.as_ref(),
            &self.self_writes,
            capture::read_clipboard_formats,
            store,
        );
    }
}

/// Wakes the capture loop when a `WM_CLIPBOARDUPDATE` arrived.
///
/// Written by the window proc (which runs on the capture thread) and
/// consumed after `DispatchMessageW` returns, so the clipboard work never
/// runs inside the window proc.
#[cfg(windows)]
static CLIPBOARD_UPDATE_PENDING: AtomicBool = AtomicBool::new(false);

/// Wakes the capture loop for the hourly retention prune.
///
/// Set by `WM_TIMER` in the capture window's proc (which runs on the
/// capture thread), consumed after `DispatchMessageW` returns, so the
/// SQLite delete never runs inside the window proc.
#[cfg(windows)]
static CLIPBOARD_PRUNE_DUE: AtomicBool = AtomicBool::new(false);

/// The capture thread's message-only window, shared so [`DesktopHooks::close`]
/// can ask it to shut down from the GPUI thread.
#[derive(Default)]
struct CaptureWindow {
    hwnd: AtomicIsize,
    thread_id: AtomicU32,
}

impl CaptureWindow {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn hwnd(&self) -> isize {
        self.hwnd.load(Ordering::Acquire)
    }

    fn thread_id(&self) -> u32 {
        self.thread_id.load(Ordering::Acquire)
    }

    /// Asks the capture thread to stop.
    ///
    /// `PostMessageW(hwnd, WM_CLOSE)` is the clean path: the window proc
    /// unregisters the clipboard listener, destroys the window and posts
    /// `WM_QUIT`, so `GetMessageW` returns and the thread exits. A thread
    /// message is the fallback for a window that never got created.
    fn request_close(&self) {
        let hwnd = self.hwnd();
        if hwnd != 0 {
            #[cfg(windows)]
            {
                use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
                // SAFETY: `hwnd` was stored by the capture thread after
                // CreateWindowExW; PostMessageW only queues a message and
                // fails harmlessly if the window is already gone.
                let posted = unsafe {
                    PostMessageW(
                        Some(HWND(hwnd as *mut std::ffi::c_void)),
                        WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                }
                .is_ok();
                if posted {
                    return;
                }
            }
        }
        let thread_id = self.thread_id();
        if thread_id != 0 {
            #[cfg(windows)]
            {
                use windows::Win32::Foundation::{LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
                // SAFETY: `thread_id` is the capture thread's Win32 id
                // recorded when its message pump started; posting
                // WM_QUIT only touches that thread's message queue.
                let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
        }
    }
}

/// Registers and runs the message-only capture window.
///
/// `Ok(())` means the pump ran and exited cleanly (the window was
/// destroyed from `WM_CLOSE` or the shutdown flag). `Err(())` means no
/// message window could be set up, so the caller falls back to polling.
#[cfg(windows)]
fn run_capture_message_loop(
    store: &Arc<Mutex<ClipboardStore>>,
    shutdown: &Arc<AtomicBool>,
    window: &Arc<CaptureWindow>,
    self_writes: &Arc<SelfWriteGuard>,
) -> Result<(), ()> {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, DispatchMessageW, GetMessageW, SetTimer, TranslateMessage, MSG,
    };

    let hwnd = create_capture_window()?;
    window.hwnd.store(hwnd.0 as isize, Ordering::Release);
    // SAFETY: returns the current Win32 thread identifier.
    window
        .thread_id
        .store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    let listener = ClipboardListener {
        hwnd: hwnd.0 as isize,
    };
    if listener.start().is_err() {
        // SAFETY: `hwnd` was created on this thread just above.
        let _ = unsafe { DestroyWindow(hwnd) };
        window.hwnd.store(0, Ordering::Release);
        window.thread_id.store(0, Ordering::Release);
        return Err(());
    }
    let mut session = CaptureSession::new(Arc::clone(self_writes));
    // Nothing on the clipboard before this point is a copy made while
    // history was running: WM_CLIPBOARDUPDATE only fires on changes, so
    // every message this loop sees is a real copy.
    CLIPBOARD_UPDATE_PENDING.store(false, Ordering::Release);
    // True hourly retention even when nothing is copied: the timer posts
    // WM_TIMER to the capture window, which wakes `GetMessageW` and sets
    // PRUNE_DUE. The window owns the timer, so `DestroyWindow` below
    // cancels it. A failure here only costs the idle-hour prune (the
    // capture session still prunes on activity).
    // SAFETY: `hwnd` is the capture window created on this thread and the
    // timer is only an id on it; no callback runs on another thread.
    let timer = unsafe {
        SetTimer(
            Some(hwnd),
            CLIPBOARD_PRUNE_TIMER_ID,
            CLIPBOARD_PRUNE_INTERVAL.as_millis() as u32,
            None,
        )
    };
    if timer == 0 {
        tracing::warn!("clipboard retention timer could not be armed; pruning on capture only");
    }
    loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid storage for one message; GetMessageW
        // blocks until a message arrives and returns 0 on WM_QUIT.
        let ret = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: `msg` was filled by GetMessageW above.
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        if CLIPBOARD_PRUNE_DUE.swap(false, Ordering::AcqRel) {
            prune_shared_store(store, crate::desktop_catalog::now_unix_millis());
        }
        if CLIPBOARD_UPDATE_PENDING.swap(false, Ordering::AcqRel) {
            session.capture_now(store);
        }
    }
    // A shutdown-flag exit skips WM_CLOSE: destroy the window here (which
    // also posts WM_QUIT) and unregister the listener.
    // SAFETY: `hwnd` was created on this thread and is destroyed once;
    // both calls fail harmlessly if WM_CLOSE already tore it down.
    let _ = unsafe { DestroyWindow(hwnd) };
    let _ = listener.stop();
    window.hwnd.store(0, Ordering::Release);
    window.thread_id.store(0, Ordering::Release);
    Ok(())
}

/// Registers the capture window class (once per process) and creates the
/// hidden `HWND_MESSAGE` window.
#[cfg(windows)]
fn create_capture_window() -> Result<windows::Win32::Foundation::HWND, ()> {
    use windows::core::w;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
    };
    static REGISTERED: AtomicBool = AtomicBool::new(false);

    let instance = HINSTANCE(module_instance());
    if !REGISTERED.load(Ordering::Acquire) {
        let class = WNDCLASSW {
            lpfnWndProc: Some(clipboard_update_wndproc),
            hInstance: instance,
            lpszClassName: w!("ZugClipboardCaptureWindow"),
            ..Default::default()
        };
        // SAFETY: `class` points at live storage for the call, names our
        // own window proc and class, and the struct is copied by user32.
        if unsafe { RegisterClassW(&class) } == 0 {
            let err = windows::core::Error::from_win32();
            // A retried capture thread may find its own class already
            // registered; anything else is fatal for this path.
            if !is_class_already_registered(err.code()) {
                tracing::warn!("clipboard capture window class registration failed: {err}");
                return Err(());
            }
        }
        REGISTERED.store(true, Ordering::Release);
    }
    // SAFETY: the class is registered above; HWND_MESSAGE makes the window
    // message-only (never shown, no taskbar entry), so it needs no parent
    // and no size.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("ZugClipboardCaptureWindow"),
            w!("Zug clipboard capture"),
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
    hwnd.map_err(|err| {
        tracing::warn!("clipboard capture window creation failed: {err}");
    })
}

/// Whether `code` is Windows' "class already exists" (`1410`).
#[cfg(windows)]
fn is_class_already_registered(code: windows::core::HRESULT) -> bool {
    // `HRESULT_FROM_WIN32(1410)` = `0x8007_0582`.
    code.0 == 0x8007_0582u32 as i32
}

/// This executable's module handle, for [`RegisterClassW`] / `CreateWindowExW`.
///
/// Declared by hand (like `zug_platform::glass`'s resolver): the `windows`
/// crate's `Win32_System_LibraryLoader` feature is not part of `zug-app`'s
/// feature set, and kernel32 is linked anyway.
#[cfg(windows)]
fn module_instance() -> *mut std::ffi::c_void {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> isize;
    }
    // SAFETY: NULL asks for this executable's module handle; the call has
    // no ownership side effects.
    unsafe { GetModuleHandleW(std::ptr::null()) as *mut std::ffi::c_void }
}

/// Window proc of the capture window: the only consumer of
/// `WM_CLIPBOARDUPDATE` in the process.
///
/// It only records the event; the capture itself runs in the owning loop
/// after `DispatchMessageW`, so the window proc stays far inside the
/// Win32 timestamp budget.
#[cfg(windows)]
unsafe extern "system" fn clipboard_update_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, DestroyWindow, PostQuitMessage, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_DESTROY,
        WM_TIMER,
    };
    match msg {
        WM_CLIPBOARDUPDATE => {
            CLIPBOARD_UPDATE_PENDING.store(true, Ordering::Release);
            LRESULT(0)
        }
        WM_TIMER => {
            // Hourly retention tick (see CLIPBOARD_PRUNE_TIMER_ID).
            CLIPBOARD_PRUNE_DUE.store(true, Ordering::Release);
            LRESULT(0)
        }
        WM_CLOSE => {
            // Unregister on the owning thread (WM_CLOSE runs there), then
            // destroy; WM_DESTROY posts WM_QUIT so GetMessageW returns 0.
            let _ = ClipboardListener {
                hwnd: hwnd.0 as isize,
            }
            .stop();
            // SAFETY: `hwnd` is the window this proc belongs to.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: no arguments; posts WM_QUIT to this thread's queue.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            // SAFETY: default processing for a window created here.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

/// Fallback polling loop: one sequence-gated, privacy-filtered capture
/// per clipboard change.
///
/// Only used when the message-only window cannot be created (and on
/// non-Windows builds). Attribution resolves through
/// [`capture_source_app`] (clipboard owner first, foreground only as
/// a fallback) in the same iteration the sequence advanced, and the
/// sequence gate means a poll that finds the same sequence reads
/// neither the clipboard nor the owner/foreground windows.
fn polling_capture_loop(
    store: Arc<Mutex<ClipboardStore>>,
    shutdown: Arc<AtomicBool>,
    signal: Arc<CaptureSignal>,
    self_writes: Arc<SelfWriteGuard>,
) {
    let filter = PrivacyFilter::with_defaults().ok();
    let mut tracker = SequenceTracker::default();
    let mut prune = PruneSchedule::new();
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
        // Retention rides along on the poll tick, so an idle session still
        // prunes hourly without another thread.
        if prune.due() {
            prune_shared_store(&store, crate::desktop_catalog::now_unix_millis());
        }
        let Some(sequence) = clipboard_sequence_number() else {
            continue;
        };
        // Cheap gate first: an idle poll reads no clipboard and no
        // foreground window.
        if tracker.last() == Some(sequence) {
            continue;
        }
        let source = capture_source_app();
        let _ = capture_sequence(
            &mut tracker,
            sequence,
            &source,
            filter.as_ref(),
            &self_writes,
            capture::read_clipboard_formats,
            &store,
        );
    }
}

/// Resolves the source app for one capture — the single attribution
/// rule both capture paths share, so the live message path and the
/// polling fallback cannot drift.
///
/// The clipboard owner wins (see [`attribute_clipboard_source`]);
/// the foreground app is only a fallback when Windows names no
/// owner. Dry-run safe: both lookups record and skip (see
/// [`clipboard_owner_app_name`]), so this resolves to `"Zug"`
/// without touching the host.
fn capture_source_app() -> String {
    let owner = clipboard_owner_app_name();
    let foreground = capture::foreground_app_name();
    attribute_clipboard_source(owner.as_deref(), foreground.as_deref())
}

/// Source app for a copy, from the clipboard owner and the foreground app.
///
/// The clipboard owner is authoritative: `WM_CLIPBOARDUPDATE` can arrive
/// after focus already moved (a password manager that hides itself, a
/// dialog that opens another window), so attributing the copy to
/// `GetForegroundWindow` could launder a secret through an allowed app and
/// past the [`PrivacyFilter`]. The owner wins whenever Windows names one;
/// the foreground app is only the fallback. Pure, so the rule is
/// unit-testable without Win32.
pub fn attribute_clipboard_source(owner: Option<&str>, foreground: Option<&str>) -> String {
    owner
        .and_then(normalize_source_app)
        .or_else(|| foreground.and_then(normalize_source_app))
        .unwrap_or_else(|| "Zug".to_owned())
}

/// Trims a source app name down to its executable stem.
fn normalize_source_app(name: &str) -> Option<String> {
    let name = name.rsplit(['\\', '/']).next().unwrap_or(name).trim();
    if name.is_empty() {
        return None;
    }
    let stem = if name.to_ascii_lowercase().ends_with(".exe") {
        &name[..name.len() - 4]
    } else {
        name
    };
    let stem = stem.trim();
    (!stem.is_empty()).then(|| stem.to_owned())
}

/// Executable stem of the window that currently owns the clipboard, or
/// `None` when Windows names no owner (or under dry-run, where the
/// intended calls are recorded and skipped).
fn clipboard_owner_app_name() -> Option<String> {
    if zug_platform::skip_if_dry_run(
        "GetClipboardOwner",
        "hwnd=owner; GetWindowThreadProcessId; OpenProcess PROCESS_QUERY_LIMITED_INFORMATION; QueryFullProcessImageNameW; CloseHandle",
    ) {
        return None;
    }
    #[cfg(windows)]
    {
        clipboard_owner_app_name_win32()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn clipboard_owner_app_name_win32() -> Option<String> {
    use windows::Win32::System::DataExchange::GetClipboardOwner;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    // SAFETY: `GetClipboardOwner` takes no arguments and returns a
    // borrowed window handle (null when no app owns the clipboard).
    let owner = unsafe { GetClipboardOwner() }.ok()?;
    if owner.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `owner` is a live window handle and `pid` is valid output
    // storage for the call's duration.
    unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    process_image_stem(pid)
}

/// Executable stem of `pid` (`1Password` for `…\1Password.exe`).
#[cfg(windows)]
fn process_image_stem(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: Win32 validates the process id; the returned handle is owned
    // and closed exactly once below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 512];
    let mut size: u32 = buffer.len() as u32;
    // SAFETY: `handle` is a valid process handle and `buffer` is writable
    // storage for `size` wide chars.
    let result = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
    };
    // SAFETY: `handle` came from OpenProcess and is closed once.
    unsafe {
        let _ = CloseHandle(handle);
    }
    result.ok()?;
    let path = String::from_utf16_lossy(&buffer[..size as usize]);
    normalize_source_app(&path)
}

/// Waits up to `budget` for `thread` to finish and joins it when it did.
///
/// Returns `false` when the thread was still running at the deadline (the
/// caller detaches it: shutdown must never hang on a stuck hook).
pub(crate) fn join_with_deadline(thread: std::thread::JoinHandle<()>, budget: Duration) -> bool {
    let deadline = std::time::Instant::now() + budget;
    while !thread.is_finished() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    if thread.is_finished() {
        let _ = thread.join();
        true
    } else {
        false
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
    self_writes: &SelfWriteGuard,
    read: impl FnOnce() -> Result<Vec<FormatBlob>, ClipError>,
    store: &Mutex<ClipboardStore>,
) -> Option<CaptureOutcome> {
    // A change Zug made itself (a paste's item write or its clipboard
    // restore) is never a copy: skip it before reading anything, so the
    // restored clipboard is not re-attributed to the paste target.
    let fresh = tracker.observe(sequence);
    if !fresh || self_writes.contains(sequence) {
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
pub(crate) fn clipboard_sequence_number() -> Option<u32> {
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
    fn hook_wake_token_is_shared_and_tap_chords_bring_their_own() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();

        let mut hooks = DesktopHooks::start(true);
        // P1: clones of the token are one counted signal, so the copy the app
        // loop awaits is woken by whatever hook thread signals it.
        let loop_copy = hooks.notify();
        assert!(!loop_copy.is_signalled());
        hooks.notify().signal();
        assert!(loop_copy.is_signalled(), "clones share one token");
        // Win+V and the hold/double-tap pump signal that shared token, so a
        // lab controller (which registers no chord) needs no extra wake entry.
        assert!(hooks.tap_hotkey_notifiers().is_empty());
        hooks.set_command_hotkeys(vec![CommandHotkey::tap(
            "toggle-hdr",
            zug_platform::hotkey::HotkeyDef::launcher_default(),
        )]);
        assert!(
            hooks.tap_hotkey_notifiers().is_empty(),
            "lab registers no handle, so no tap chord has a notifier"
        );
        hooks.close();
        restore_dry_run(prior_flag);
    }

    #[test]
    fn disabled_history_starts_without_a_store_or_capture_thread() {
        let hooks = DesktopHooks::start(false);
        assert!(hooks.clipboard_store().is_none());
        assert!(hooks.capture_thread.is_none());
        assert!(hooks.clipboard_listener.is_none());
    }

    #[test]
    fn lab_start_installs_nothing_and_toggles_stay_off() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();

        let mut hooks = DesktopHooks::start(true);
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
    fn a_paste_restore_write_is_never_captured_as_a_copy() {
        // The capture session is running, and the paste path's restore
        // writes the previous clipboard back (sequence 42). That write must
        // not be stored, nor read, nor re-attributed to the paste target.
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let store = Mutex::new(ClipboardStore::in_memory().expect("store"));
        let filter = PrivacyFilter::with_defaults().expect("filter");
        let self_writes = SelfWriteGuard::new();
        let mut tracker = SequenceTracker::default();
        let reads = std::cell::Cell::new(0usize);
        let read = || {
            reads.set(reads.get() + 1);
            Ok(vec![text_blob("previous clipboard text")])
        };

        // The restore is run through the same policy the paste worker uses,
        // so the guard records the sequence that write produced.
        let restore_result = crate::desktop_exec::finish_paste(
            || Ok(()),
            || {},
            || {
                self_writes.record(42);
                Ok(())
            },
        );
        assert_eq!(restore_result, Ok("Pasted".to_owned()));

        assert_eq!(
            capture_sequence(
                &mut tracker,
                42,
                "Notepad",
                Some(&filter),
                &self_writes,
                read,
                &store,
            ),
            None,
            "our own restore write is skipped"
        );
        assert_eq!(reads.get(), 0, "the restored bytes are never read");
        assert_eq!(
            store.lock().expect("store").count().expect("count"),
            0,
            "nothing is stored for a self-write"
        );

        // A real copy that follows (sequence 43) is still captured.
        let captured = capture_sequence(
            &mut tracker,
            43,
            "Notepad",
            Some(&filter),
            &self_writes,
            || Ok(vec![text_blob("a real copy")]),
            &store,
        );
        assert!(captured.is_some(), "a genuine copy is not suppressed");
        restore_dry_run(prior_flag);
    }

    #[test]
    fn duplicate_chords_are_resolved_before_registration_across_modes() {
        let launcher = zug_platform::hotkey::HotkeyDef::launcher_default();
        let ctrl_c = HotkeyDef {
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
            vk: VK_C,
            no_repeat: false,
        };
        let bindings = vec![
            CommandHotkey::tap("first-tap", ctrl_c),
            CommandHotkey::tap("second-tap-same-chord", ctrl_c),
            CommandHotkey::hold("hold-same-chord", ctrl_c, 300),
            CommandHotkey::tap("steals-launcher", launcher),
            CommandHotkey::double_tap("double-tap-shift", 0x10, 300),
            CommandHotkey::double_tap("double-tap-shift-again", 0x10, 300),
        ];

        let (kept, conflicts) = resolve_command_hotkey_conflicts(&bindings, &[launcher]);
        let kept_ids: Vec<&str> = kept.iter().map(|b| b.command_id.as_str()).collect();
        assert_eq!(kept_ids, ["first-tap", "double-tap-shift"]);
        assert_eq!(
            conflicts,
            vec![
                HotkeyConflict {
                    command_id: "second-tap-same-chord".to_owned(),
                    claimed_by: "first-tap".to_owned(),
                },
                HotkeyConflict {
                    command_id: "hold-same-chord".to_owned(),
                    claimed_by: "first-tap".to_owned(),
                },
                HotkeyConflict {
                    command_id: "steals-launcher".to_owned(),
                    claimed_by: "launcher".to_owned(),
                },
                HotkeyConflict {
                    command_id: "double-tap-shift-again".to_owned(),
                    claimed_by: "double-tap-shift".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn apply_reports_conflicts_in_status_and_registers_none_in_lab() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let mut hooks = DesktopHooks::start(true);
        let ctrl_c = HotkeyDef {
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
            vk: VK_C,
            no_repeat: false,
        };
        hooks.set_command_hotkeys(vec![
            CommandHotkey::tap("a", ctrl_c),
            CommandHotkey::tap("b", ctrl_c),
        ]);
        assert_eq!(hooks.status().command_hotkey_conflicts, 1);
        assert_eq!(hooks.command_hotkey_count(), 0, "lab registers nothing");
        restore_dry_run(prior_flag);
    }

    #[test]
    fn join_with_deadline_returns_for_a_finished_thread_and_gives_up_on_a_stuck_one() {
        let done = std::thread::spawn(|| {});
        assert!(join_with_deadline(done, Duration::from_millis(500)));

        // A thread parked until its sender is dropped never finishes in
        // the budget: the join gives up instead of hanging.
        let (release, parked) = std::sync::mpsc::channel::<()>();
        let stuck = std::thread::spawn(move || {
            let _ = parked.recv();
        });
        let started = std::time::Instant::now();
        assert!(!join_with_deadline(stuck, Duration::from_millis(50)));
        assert!(started.elapsed() < Duration::from_millis(1000));
        // Release the detached thread so it exits.
        drop(release);
    }

    #[test]
    fn stopping_clipboard_capture_is_clipboard_only_and_idempotent_in_dry_run() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        // Review finding 2: turning `clipboard_history_enabled` off on a
        // config reload must stop recording without tearing down the
        // other hooks. Dry-run `start` opens no real store/thread, so
        // simulate the live capture plumbing with inert stand-ins.
        let mut hooks = DesktopHooks::start(true);
        hooks.clipboard_store = Some(Arc::new(Mutex::new(
            ClipboardStore::in_memory().expect("store"),
        )));
        let shutdown = Arc::new(AtomicBool::new(false));
        hooks.capture_shutdown = Some(Arc::clone(&shutdown));
        hooks.capture_signal = Some(CaptureSignal::new());
        hooks.capture_thread = Some(std::thread::spawn(|| {}));
        // Sentinel for non-clipboard state that only `close()` clears.
        hooks.hotkey_bindings = vec![CommandHotkey::tap(
            "toggle-hdr",
            HotkeyDef::launcher_default(),
        )];
        assert!(hooks.status().clipboard_active);

        hooks.stop_clipboard_capture();

        assert!(shutdown.load(Ordering::Relaxed), "capture thread signalled");
        assert!(hooks.clipboard_store().is_none());
        assert!(hooks.capture_thread.is_none());
        assert!(hooks.capture_shutdown.is_none());
        assert!(hooks.capture_signal.is_none());
        assert!(!hooks.status().clipboard_active);
        assert_eq!(
            hooks.hotkey_bindings.len(),
            1,
            "clipboard-only teardown leaves the other hooks' state alone"
        );

        // A repeated reload while still disabled is a no-op, and full
        // `close()` still clears what the clipboard-only stop left.
        hooks.stop_clipboard_capture();
        assert_eq!(hooks.hotkey_bindings.len(), 1);
        hooks.close();
        assert!(hooks.hotkey_bindings.is_empty());
        restore_dry_run(prior_flag);
    }

    #[test]
    fn close_is_bounded_when_the_capture_thread_is_stuck() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();

        let mut hooks = DesktopHooks::start(true);
        let (release, parked) = std::sync::mpsc::channel::<()>();
        hooks.capture_thread = Some(std::thread::spawn(move || {
            let _ = parked.recv();
        }));

        let started = std::time::Instant::now();
        hooks.close();
        let elapsed = started.elapsed();
        // It waits the bounded budget for the thread, then detaches it:
        // never zero, never unbounded.
        assert!(
            elapsed >= Duration::from_millis(SHUTDOWN_JOIN_MS),
            "close returned before the join budget: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(SHUTDOWN_JOIN_MS + 1000),
            "close hung past the bound: {elapsed:?}"
        );
        assert!(hooks.capture_thread.is_none());
        drop(release);
        restore_dry_run(prior_flag);
    }

    #[test]
    fn status_summary_reports_all_fields() {
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let hooks = DesktopHooks::start(true);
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
                &SelfWriteGuard::new(),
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
    fn owner_wins_over_foreground_so_a_denied_copy_is_still_filtered() {
        // Regression for the polling fallback: when the clipboard owner
        // is a denylisted password manager but the foreground window
        // already moved to an allowed app, attribution must keep the
        // owner, so the privacy filter still drops the copy. Both
        // capture paths share this rule via `capture_source_app`.
        assert_eq!(
            attribute_clipboard_source(
                Some(r"C:\Program Files\1Password\1Password.exe"),
                Some("Notepad")
            ),
            "1Password"
        );
        // No owner named: the foreground app is the fallback.
        assert_eq!(attribute_clipboard_source(None, Some("Notepad")), "Notepad");
        assert_eq!(attribute_clipboard_source(None, None), "Zug");

        // End to end: the owner-resolved source is filtered, while the
        // old foreground-only source would have laundered the same copy.
        let _guard = crate::lab::lab_test_guard();
        let prior_flag = force_dry_run();
        let filter = PrivacyFilter::with_defaults().expect("filter");
        let owner_source = attribute_clipboard_source(Some("1Password"), Some("Notepad"));
        let store = Mutex::new(ClipboardStore::in_memory().expect("store"));
        let mut tracker = SequenceTracker::default();
        let filtered = capture_sequence(
            &mut tracker,
            100,
            &owner_source,
            Some(&filter),
            &SelfWriteGuard::new(),
            || Ok(vec![text_blob("hunter2")]),
            &store,
        );
        assert_eq!(filtered, Some(CaptureOutcome::Filtered));
        assert_eq!(store.lock().expect("store").count().expect("count"), 0);
        // Sanity: the same bytes under the foreground-only attribution
        // really would have been stored, proving the owner matters.
        let mut tracker = SequenceTracker::default();
        let foreground_only = attribute_clipboard_source(None, Some("Notepad"));
        let captured = capture_sequence(
            &mut tracker,
            101,
            &foreground_only,
            Some(&filter),
            &SelfWriteGuard::new(),
            || Ok(vec![text_blob("hunter2")]),
            &store,
        );
        assert_eq!(captured, Some(CaptureOutcome::Captured));
        // Dry-run resolver never touches the host.
        assert_eq!(capture_source_app(), "Zug");
        restore_dry_run(prior_flag);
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

    /// A hook with no Win32 pump: the channel is fed directly by the test.
    fn queue_only_hook() -> (CommandHotkeyHook, mpsc::Sender<CommandHotkeyTrigger>) {
        let (tx, receiver) = mpsc::channel();
        let hook = CommandHotkeyHook {
            bindings: Vec::new(),
            receiver,
            pending: Mutex::new(CommandHotkeyPending::default()),
            shutdown: Arc::new(AtomicBool::new(false)),
            thread_id: Arc::new(AtomicU32::new(0)),
            thread: None,
        };
        (hook, tx)
    }

    /// One poll tick, mirroring `main.rs`: a `Show` dispatches its command
    /// and shows the launcher; a `Hide` hides a visible launcher (it never
    /// dispatches).
    fn hold_tick(hook: &CommandHotkeyHook, dispatched: &mut Vec<String>, visible: &mut bool) {
        match hook.poll() {
            Some(CommandHotkeyTrigger::Show(command_id)) => {
                dispatched.push(command_id);
                *visible = true;
            }
            Some(CommandHotkeyTrigger::Hide(_)) => *visible = false,
            None => {}
        }
    }

    #[test]
    fn hold_show_and_release_queued_behind_another_trigger_end_hidden_without_redispatch() {
        let (hook, tx) = queue_only_hook();
        // All three arrive before the first poll of the tick: another
        // command's show is in front of the hold's show and release.
        tx.send(CommandHotkeyTrigger::Show("other".into())).unwrap();
        tx.send(CommandHotkeyTrigger::Show("hold".into())).unwrap();
        tx.send(CommandHotkeyTrigger::Hide("hold".into())).unwrap();

        let mut dispatched = Vec::new();
        let mut visible = false;
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert_eq!(dispatched, vec!["other".to_owned()]);
        assert!(visible);

        // The release cancels the still-pending show of "hold", and the
        // release itself hides the launcher that "other" showed.
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert!(!visible);
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert_eq!(dispatched, vec!["other".to_owned()]);
        assert!(!visible);
        assert!(hook.poll().is_none());
    }

    #[test]
    fn hold_release_after_its_own_show_hides_once_and_never_redispatches() {
        let (hook, tx) = queue_only_hook();
        tx.send(CommandHotkeyTrigger::Show("hold".into())).unwrap();

        let mut dispatched = Vec::new();
        let mut visible = false;
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert_eq!(dispatched, vec!["hold".to_owned()]);
        assert!(visible);

        tx.send(CommandHotkeyTrigger::Hide("hold".into())).unwrap();
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert!(!visible);
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert_eq!(dispatched, vec!["hold".to_owned()]);
    }

    #[test]
    fn release_of_one_hold_does_not_cancel_another_commands_show() {
        let (hook, tx) = queue_only_hook();
        tx.send(CommandHotkeyTrigger::Show("hold-a".into()))
            .unwrap();
        tx.send(CommandHotkeyTrigger::Show("hold-b".into()))
            .unwrap();
        tx.send(CommandHotkeyTrigger::Hide("hold-a".into()))
            .unwrap();

        let mut dispatched = Vec::new();
        let mut visible = false;
        hold_tick(&hook, &mut dispatched, &mut visible);
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert_eq!(dispatched, vec!["hold-b".to_owned()]);
        hold_tick(&hook, &mut dispatched, &mut visible);
        assert_eq!(dispatched, vec!["hold-b".to_owned()]);
        assert!(!visible);
    }

    // ── Retention pruning (CLIP-03 / CLIP-08) ──

    fn text_item(text: &str, captured_at_ms: i64) -> zug_clip::item::ClipboardItem {
        zug_clip::item::build_item(
            vec![zug_clip::item::FormatBlob::new(
                zug_clip::item::FORMAT_UNICODE_TEXT,
                text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            )],
            "Arc",
            captured_at_ms,
        )
        .expect("item")
    }

    #[test]
    fn retention_prune_drops_expired_items_and_keeps_pinned_ones() {
        let day_ms: i64 = 86_400_000;
        let now_ms: i64 = 1_700_000_000_000;
        let mut store = ClipboardStore::in_memory().expect("store");
        let stale = text_item("stale", now_ms - 91 * day_ms);
        let fresh = text_item("fresh", now_ms - day_ms);
        let pinned = text_item("pinned", now_ms - 200 * day_ms);
        store.insert(&stale).expect("stale");
        store.insert(&fresh).expect("fresh");
        store.insert(&pinned).expect("pinned");
        assert!(store.set_pinned(&pinned.id, true).expect("pin"));

        assert_eq!(prune_clipboard_store(&mut store, now_ms), 1);
        assert_eq!(store.count(), Ok(2));
        assert!(store.get(&stale.id).expect("get stale").is_none());
        assert!(store.get(&fresh.id).expect("get fresh").is_some());
        assert!(store.get(&pinned.id).expect("get pinned").is_some());

        // A second pass has nothing left to do.
        assert_eq!(prune_clipboard_store(&mut store, now_ms), 0);
    }

    #[test]
    fn prune_schedule_runs_hourly_not_on_every_wakeup() {
        let mut schedule = PruneSchedule::new();
        assert!(!schedule.due(), "a fresh schedule is not due immediately");
        // Rewind the deadline to simulate an hour passing.
        schedule.next = Instant::now() - Duration::from_millis(1);
        assert!(schedule.due());
        assert!(!schedule.due(), "the deadline advances after a prune");
    }
}
