//! Desktop action execution for non-lab standalone mode (DESK-01).
//!
//! [`execute_desktop_row`] maps a selected row id to its side
//! effect: calculator copy, system command, window command, app
//! launch, quicklink launch, or a shell built-in (Settings,
//! Game Mode, update check, info rows, quit). Every branch is
//! dry-run safe: under `ZUG_DRY_RUN=1` / lab the platform records
//! the intended calls and nothing touches the host clipboard,
//! processes, windows or power state. The unit tests below prove
//! each branch through the dry-run log and a clipboard sink.
//!
//! Design decisions (documented per AGENTS.md §9.2):
//!
//! * System commands hide the launcher except volume/media/
//!   brightness commands, which stay open so the user can repeat
//!   the adjustment. The launcher stays open for calculator
//!   copies and info rows (toasts the user must read) and hides
//!   after window/app/quicklink launches.
//! * Window commands build their [`zug_wm::ExecContext`] from
//!   fixture windows/monitors under dry-run and from live
//!   enumeration (`enumerate_windows`, `all_monitors`) otherwise.
//! * `check-updates` runs the [`crate::update`] state machine on a worker
//!   thread: the `releases/latest` check and the asset download are network
//!   I/O (20 s / up to 600 s), so they never run on the GPUI thread. One press
//!   advances the [`Updater`] by one step — check, download + SHA-256 verify,
//!   then start the hidden swap helper and quit — and every step reports what
//!   happened instead of blocking. A finished step also lands on the shell's
//!   async toast channel, so a long download can announce itself without a
//!   key press. Dry-run/lab does no I/O, so it runs the same steps inline
//!   (deterministic, no threads); `clipboard-history` / `quick-ai` /
//!   `search-files` report status toasts instead of silently succeeding.
//! * Clipboard pastes ([`paste_clipboard_item`],
//!   [`paste_clipboard_plain_text`]) never type blindly: a paste needs a
//!   real, currently-foreground target window, and the whole Win32
//!   sequence (focus restore, clipboard write, `Ctrl+V`, 500 ms clipboard
//!   restore) runs on a worker thread so the GPUI key-down handler never
//!   blocks. Without a target the item is only copied to the clipboard.
//! * Action Panel verbs ([`AppAction`], [`execute_file_action`]) call the
//!   engines that already exist (`zug_apps::{launch, quit, uninstall,
//!   file_location}`, `zug_index::actions`) instead of toasting "not
//!   available"; clipboard management goes through the live
//!   [`ClipboardStore`] ([`toggle_pin_clipboard_item`],
//!   [`delete_clipboard_item`], [`clear_clipboard_history`]).
//! * `Switch Windows` (WIN-17) is a view, not a window move: its row is
//!   recognised with [`is_window_switcher_row`] and rendered from
//!   [`WindowSwitcherView`] (live window list, MRU order, fuzzy search and
//!   the focus/minimize/close/fullscreen actions). It deliberately never
//!   reaches [`execute_window`], which is why the row does not toast a
//!   fake "Dry run".

use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use zug_apps::index::App;
use zug_clip::ClipboardStore;
use zug_config::SettingsPage;
use zug_index::entry::{EntryKind, FileEntry};
use zug_links::ExtendedQuicklink;
use zug_sys::catalog::SystemCommand;
use zug_wm::planner::HalfStep;
use zug_wm::switcher::{ScoredWindow, SwitcherAction, SwitcherContext};
use zug_wm::types::{DesktopWindow, FrameInset, MonitorWorkArea};
use zug_wm::{ExecContext, FullscreenTracker, RestoreStack, WmCommand};

use crate::clipboard_self_write::SelfWriteGuard;
use crate::desktop_catalog::DesktopCatalog;
use crate::desktop_hooks::{join_with_deadline, DesktopHooks};
use crate::desktop_shell::ActiveSubView;

/// What one `Enter` on a desktop row did (or would do).
///
/// `Eq` is deliberately absent: [`ExecOutcome::OpenExtension`] carries an
/// [`ExtensionViewState`](crate::ext_runtime::ExtensionViewState), whose
/// declarative rows hold floats. [`PartialEq`] is what the tests compare.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecOutcome {
    /// The action ran; show `toast` in the footer and hide the
    /// launcher when `hide_launcher` is set.
    Executed { toast: String, hide_launcher: bool },
    /// A destructive system command armed its Enter-to-confirm
    /// guard: show `toast`, keep the launcher open, dispatch nothing.
    NeedsConfirm { toast: String },
    /// The Settings window should cover the shell, optionally on
    /// one page.
    OpenSettings(Option<SettingsPage>),
    /// Quit Zug (the shell's exit path).
    Quit,
    /// Open the inline Clipboard History sub-view (CLIP-04/05).
    OpenClipboardHistory,
    /// Open the inline File Search sub-view (FILE-01..10).
    OpenFileSearch,
    /// Open the inline Quick AI view (AI-01).
    OpenQuickAi,
    /// Open the inline Emoji & Symbols picker (WINT-09).
    OpenEmojiPicker,
    /// Open the inline Notes sub-view (WINT-13).
    OpenNotes,
    /// Open the inline Snippets sub-view (SNIP-03).
    OpenSnippets,
    /// Open one of the newer inline sub-views (AI Chat, AI Commands,
    /// Translate, Calendar, Focus Session, Dictation, Browser, Games,
    /// Screenshots). The shell owns each view's state and paints it, exactly
    /// like `OpenClipboardHistory` above.
    OpenSubView(ActiveSubView),
    /// Open the inline Switch Windows sub-view (WIN-17). The shell owns its
    /// state ([`crate::desktop_shell::WindowSwitcherState`]) and paints it, so
    /// the listed `Switch Windows` command lands on a mounted view instead of
    /// an error.
    OpenWindowSwitcher,
    /// Paint an extension view that the host just produced for an
    /// `ext:…` / `script:…` row (EXT-01). Boxed because the state holds the
    /// declarative view plus its cached match rows, and the outcome is
    /// cloned on the key path.
    OpenExtension(Box<crate::ext_runtime::ExtensionViewState>),
    /// The row could not run; `0` shows why in the footer.
    Failed(String),
}

/// State every desktop dispatch needs.
pub struct DesktopExecContext {
    /// The catalog the row id came from.
    pub catalog: Arc<DesktopCatalog>,
    /// Enter-to-confirm guard for destructive system commands.
    pub confirm: zug_sys::confirm::ConfirmationState,
    /// Multi-level window undo stack (WIN-07).
    pub restore_stack: RestoreStack,
    /// Target HWND for window commands. In a live run this must name a
    /// window that is still open (see [`build_wm_context`]); under
    /// dry-run a missing target falls back to the fixture window.
    pub target_hwnd: Option<isize>,
    /// Zug's own launcher window, so a window command can never resize
    /// the launcher itself.
    pub own_hwnd: Option<isize>,
    /// Game Mode manual pause (toggled by `toggle-game-mode`).
    pub game_mode_paused: bool,
    /// Fullscreen toggle memory (WIN-07).
    pub fullscreen: FullscreenTracker,
    /// Half-step cycle state for repeated `window-*-half` commands.
    pub half_cycle: Option<HalfStep>,
    /// Live desktop hooks (DESK-04B): Start Menu / Win+V / Hyper /
    /// snippets toggles dispatch through it. `None` in tests and lab,
    /// where toggles report a dry-run toast instead of installing.
    pub desktop_hooks: Option<Arc<Mutex<DesktopHooks>>>,
    /// Test sink for calculator copies: when `Some`, copies land
    /// here instead of the host clipboard (the dry-run intent is
    /// still recorded).
    pub clipboard_sink: Option<Arc<Mutex<Vec<String>>>>,
    /// Completed asynchronous paste operations, consumed by the view.
    pub paste_results: Arc<Mutex<Vec<Result<String, String>>>>,
    /// Clipboard writes Zug makes itself (paste item, restore), shared
    /// with the capture session so they are never recorded as copies.
    pub self_writes: Arc<SelfWriteGuard>,
    /// Paste worker threads, joined with a bounded wait on shutdown.
    pub paste_workers: Arc<PasteWorkers>,
    /// Live extension host (EXT-01): `ext:…` / `script:…` rows run through
    /// it. `None` in tests, lab, and whenever the shell has not shared its
    /// host - those rows then report why instead of running.
    pub ext_host: Option<Arc<crate::ext_runtime::ExtensionsHost>>,
    /// Shared status of the background self-updater (see [`Updater`]): the
    /// release the last `check-updates` press found, what the worker is doing
    /// right now, and the downloaded asset waiting to be swapped in. Lives
    /// behind an `Arc` because the worker thread writes it.
    pub updater: Arc<Updater>,
}

impl DesktopExecContext {
    /// A live context over `catalog` with an idle guard, an empty
    /// restore stack and no clipboard sink.
    pub fn new(catalog: Arc<DesktopCatalog>) -> Self {
        Self {
            catalog,
            confirm: zug_sys::confirm::ConfirmationState::new(),
            restore_stack: RestoreStack::new(),
            target_hwnd: None,
            own_hwnd: None,
            game_mode_paused: false,
            fullscreen: FullscreenTracker::new(),
            half_cycle: None,
            desktop_hooks: None,
            clipboard_sink: None,
            paste_results: Arc::new(Mutex::new(Vec::new())),
            self_writes: SelfWriteGuard::shared(),
            paste_workers: Arc::new(PasteWorkers::default()),
            ext_host: None,
            updater: Arc::new(Updater::new()),
        }
    }

    /// Queues a message for the shell's per-frame toast drain.
    ///
    /// [`Self::paste_results`] is the channel the shell already drains on every
    /// render, so it also carries the results of other workers — including the
    /// self-updater, whose download can take minutes and therefore cannot wait
    /// for a key press to report. Never called while holding the exec lock from
    /// a thread that also renders.
    pub fn notify(&self, result: Result<String, String>) {
        self.paste_results
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .push(result);
    }

    /// Shares an extension host so `ext:…` / `script:…` rows can run from the
    /// executor (the shell's own
    /// [`DesktopShell::open_extension`](crate::desktop_shell::DesktopShell::open_extension)
    /// is the same path without an exec context).
    pub fn with_extensions(mut self, host: Arc<crate::ext_runtime::ExtensionsHost>) -> Self {
        self.ext_host = Some(host);
        self
    }

    /// The shared state one paste needs, cloned out so the paste can run
    /// after the context lock is released.
    pub fn paste_deps(&self) -> PasteDeps {
        PasteDeps {
            results: Arc::clone(&self.paste_results),
            self_writes: Arc::clone(&self.self_writes),
            workers: Arc::clone(&self.paste_workers),
        }
    }

    /// Joins every paste worker still running, waiting at most
    /// [`PASTE_SHUTDOWN_JOIN_MS`] in total. Returns how many were still
    /// running at the deadline (detached). Called on quit so a paste in
    /// its settle/restore window finishes its clipboard restore first.
    pub fn shutdown_pastes(&self) -> usize {
        self.paste_workers
            .join_all(Duration::from_millis(PASTE_SHUTDOWN_JOIN_MS))
    }

    /// Test context: like [`Self::new`] but calculator copies
    /// capture into `sink` instead of the host clipboard.
    pub fn with_clipboard_sink(mut self, sink: Arc<Mutex<Vec<String>>>) -> Self {
        self.clipboard_sink = Some(sink);
        self
    }
}

/// Executes the desktop row `id` for the current `query`.
///
/// Dispatch order: calculator (`__zug_calculator`) → shell
/// built-ins (`open-settings`, `toggle-game-mode`, `check-updates`,
/// `clipboard-history`, `quick-ai`, `search-files`, `quit-zug`) →
/// Settings deep links (`settings:<page>[/<entry>]`) → system →
/// window → app → quicklink → unknown (`Failed`).
///
/// A successful launch also records a pick in the persistent search store
/// ([`crate::desktop_catalog::record_desktop_pick`]), so the learned
/// frecency ranks the item higher next time.
pub fn execute_desktop_row(id: &str, query: &str, ctx: &mut DesktopExecContext) -> ExecOutcome {
    let outcome = dispatch_desktop_row(id, query, ctx);
    // The calculator row is synthesized per query, not a catalog item, so
    // it has nothing to teach the ranker.
    if id != "__zug_calculator" && matches!(outcome, ExecOutcome::Executed { .. }) {
        crate::desktop_catalog::record_desktop_pick(query, id);
    }
    outcome
}

fn dispatch_desktop_row(id: &str, query: &str, ctx: &mut DesktopExecContext) -> ExecOutcome {
    match id {
        "__zug_calculator" => execute_calculator(query, ctx),
        "open-settings" => ExecOutcome::OpenSettings(None),
        "toggle-game-mode" => {
            ctx.game_mode_paused = !ctx.game_mode_paused;
            let toast = if ctx.game_mode_paused {
                "Game Mode on — hotkeys paused".to_owned()
            } else {
                "Game Mode off".to_owned()
            };
            ExecOutcome::Executed {
                toast,
                hide_launcher: false,
            }
        }
        "check-updates" => execute_check_updates(ctx),
        "clipboard-history" => ExecOutcome::OpenClipboardHistory,
        "quick-ai" => ExecOutcome::OpenQuickAi,
        "search-files" => ExecOutcome::OpenFileSearch,
        "emoji-picker" => ExecOutcome::OpenEmojiPicker,
        "notes" => ExecOutcome::OpenNotes,
        "snippets" => ExecOutcome::OpenSnippets,
        // EXT-01 / AI-02 / AI-03 / WINT: the newer inline sub-views. Like
        // Clipboard History above, the executor only names the view - the
        // shell owns its state and paints it.
        "ai-chat" => ExecOutcome::OpenSubView(ActiveSubView::AiChat),
        "ai-commands" => ExecOutcome::OpenSubView(ActiveSubView::AiCommands),
        "translator" => ExecOutcome::OpenSubView(ActiveSubView::Translator),
        "calendar" => ExecOutcome::OpenSubView(ActiveSubView::Calendar),
        "focus-session" => ExecOutcome::OpenSubView(ActiveSubView::FocusSession),
        "dictation" => ExecOutcome::OpenSubView(ActiveSubView::Dictation),
        "browser-search" => ExecOutcome::OpenSubView(ActiveSubView::Browser),
        "games-launcher" => ExecOutcome::OpenSubView(ActiveSubView::Games),
        "screenshots-search" => ExecOutcome::OpenSubView(ActiveSubView::Screenshots),
        "toggle-start-menu" => {
            execute_hook_toggle(ctx, "Replace Start Menu", |hooks| hooks.toggle_start_menu())
        }
        "toggle-winv" => execute_hook_toggle(ctx, "Replace Win+V", |hooks| hooks.toggle_winv()),
        "toggle-hyper-key" => execute_hook_toggle(ctx, "Hyper Key", |hooks| hooks.toggle_hyper()),
        "toggle-snippets" => {
            execute_hook_toggle(ctx, "Snippet Expansion", |hooks| hooks.toggle_snippets())
        }
        "quit-zug" => ExecOutcome::Quit,
        // WIN-17: `Switch Windows` mounts the switcher view; it is not a
        // window move. It must never reach `execute_window`, which would
        // toast a dry-run record and hide the launcher
        // (EVALUATION_VS_RAYCAST.md §2.3).
        SWITCH_WINDOWS_ROW_ID => ExecOutcome::OpenWindowSwitcher,
        _ => {
            if let Some(rest) = id.strip_prefix("settings:") {
                let page_id = rest.split('/').next().unwrap_or("");
                return match SettingsPage::from_id(page_id) {
                    Some(page) => ExecOutcome::OpenSettings(Some(page)),
                    None => ExecOutcome::Failed(format!("unknown settings page: {id:?}")),
                };
            }
            if let Some(slug) = id.strip_prefix("win-setting:") {
                return execute_win_setting(slug);
            }
            // EXT-01: installed extension commands and Script Commands are
            // discovered rows, not catalog lookups, so they dispatch before
            // the app/system/window/quicklink maps (their ids cannot collide
            // with those prefixes, but the order documents the intent).
            if id.starts_with(crate::ext_runtime::EXTENSION_ID_PREFIX)
                || id.starts_with(crate::ext_runtime::SCRIPT_ID_PREFIX)
            {
                return execute_extension_row(id, query, ctx);
            }
            if let Some(command) = ctx.catalog.system_command_by_id(id) {
                execute_system(command, ctx)
            } else if let Some(command) = ctx.catalog.wm_command_by_id(id) {
                execute_window(command, ctx)
            } else if let Some(app) = ctx.catalog.app_by_id(id).cloned() {
                execute_app(&app)
            } else if let Some(quicklink) = ctx.catalog.quicklink_by_id(id).cloned() {
                execute_quicklink(&quicklink, query)
            } else {
                ExecOutcome::Failed(format!("unknown row id: {id:?}"))
            }
        }
    }
}

/// Runs one `ext:…` / `script:…` row through the mounted
/// [`ExtensionsHost`](crate::ext_runtime::ExtensionsHost) (EXT-01).
///
/// A view outcome returns [`ExecOutcome::OpenExtension`] so the shell paints
/// it; a toast outcome (silent/compact script, failure) returns
/// [`ExecOutcome::Executed`] and stays in root search. A context without a
/// mounted host reports why instead of failing silently - the shell's own
/// [`crate::desktop_shell::DesktopShell::open_extension`] is the in-shell
/// path for the same rows.
pub fn execute_extension_row(id: &str, query: &str, ctx: &DesktopExecContext) -> ExecOutcome {
    let Some(host) = ctx.ext_host.as_deref() else {
        return ExecOutcome::Failed(format!(
            "extensions are not mounted in {} mode: {id:?}",
            mode_label()
        ));
    };
    match crate::ext_runtime::execute_extension_or_script(id, query, host) {
        Some(crate::ext_runtime::ExtensionCommandOutcome::OpenView(state)) => {
            ExecOutcome::OpenExtension(Box::new(state))
        }
        Some(crate::ext_runtime::ExtensionCommandOutcome::Toast(toast)) => ExecOutcome::Executed {
            toast,
            hide_launcher: false,
        },
        None => ExecOutcome::Failed(format!("unknown extension row: {id:?}")),
    }
}

/// Toggles one desktop hook through the live [`DesktopHooks`]
/// controller and toasts the new state. Without a controller
/// (tests/lab) the toggle reports a dry-run toast and installs
/// nothing.
fn execute_hook_toggle(
    ctx: &mut DesktopExecContext,
    label: &str,
    toggle: impl FnOnce(&mut DesktopHooks) -> bool,
) -> ExecOutcome {
    match ctx.desktop_hooks.clone() {
        Some(hooks) => {
            let on = {
                // A toggle that panicked mid-swap must not poison every later
                // toggle: recover the guard instead of unwrapping.
                let mut guard = hooks.lock().unwrap_or_else(|err| err.into_inner());
                toggle(&mut guard)
            };
            ExecOutcome::Executed {
                toast: format!("{} {}", label, if on { "on" } else { "off" }),
                hide_launcher: false,
            }
        }
        None => ExecOutcome::Executed {
            toast: format!("{label}: hooks unavailable in {} mode", mode_label()),
            hide_launcher: false,
        },
    }
}

/// Copies `text` to the host clipboard (or test sink) in a dry-run safe way,
/// recording a self-write so clipboard capture ignores it.
pub fn copy_text_to_clipboard(text: &str, label: &str, ctx: &DesktopExecContext) -> ExecOutcome {
    if let Some(sink) = &ctx.clipboard_sink {
        sink.lock()
            .unwrap_or_else(|err| err.into_inner())
            .push(text.to_owned());
    }
    // The label can be clipboard content, a note title or an extension
    // title: the evidence log gets only the text length (the toast
    // still shows the label to the user who just copied it).
    if zug_platform::skip_if_dry_run("SetClipboardText", format!("copy chars={}", text.len())) {
        return ExecOutcome::Executed {
            toast: format!("Copied {label}"),
            hide_launcher: true,
        };
    }
    #[cfg(windows)]
    {
        match clipboard_win::set_clipboard_string(text) {
            Ok(()) => {
                // SAFETY: `GetClipboardSequenceNumber` is a stateless Win32 query.
                let seq =
                    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
                ctx.self_writes.record(seq);
                ExecOutcome::Executed {
                    toast: format!("Copied {label}"),
                    hide_launcher: true,
                }
            }
            Err(err) => ExecOutcome::Failed(format!("clipboard copy failed: {err}")),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = ctx;
        ExecOutcome::Executed {
            toast: format!("Copied {label}"),
            hide_launcher: true,
        }
    }
}

/// Opens one file hit (FILE-08 `open`): launches it with the
/// default app. Dry-run safe — the intent lands in the dry-run log.
pub fn open_file(entry: &zug_index::entry::FileEntry) -> ExecOutcome {
    match zug_index::actions::run_action(zug_index::actions::ACTION_OPEN, entry) {
        Ok(Some(_)) => ExecOutcome::Executed {
            toast: format!("Opened {}", entry.file_name()),
            hide_launcher: true,
        },
        Ok(None) => ExecOutcome::Failed(format!("open is not available for {}", entry.file_name())),
        Err(err) => ExecOutcome::Failed(format!("open failed: {err}")),
    }
}

/// Delay before the paste worker touches focus.
///
/// The `main.rs` poll loop turns `hide_requested` into `ShowWindow` +
/// focus restore within ~5 ms; settling first means the worker restores
/// focus *after* the launcher is gone instead of fighting it.
const PASTE_SETTLE_MS: u64 = 40;
/// How long the paste worker keeps checking that the target really has
/// focus before it settles for a copy-only paste.
const PASTE_FOCUS_VERIFY_MS: u64 = 400;
/// Poll interval inside [`PASTE_FOCUS_VERIFY_MS`].
const PASTE_FOCUS_POLL_MS: u64 = 10;
/// Wait after the chord so the target reads the item before the previous
/// clipboard is restored.
const PASTE_RESTORE_DELAY_MS: u64 = 500;
/// Bounded wait for in-flight paste workers on shutdown. A worst-case paste
/// needs about `PASTE_SETTLE_MS + PASTE_FOCUS_VERIFY_MS +
/// PASTE_RESTORE_DELAY_MS` (≈ 940 ms) to finish its clipboard restore, so
/// the budget covers that with headroom while still bounding quit.
const PASTE_SHUTDOWN_JOIN_MS: u64 = 1_500;
/// How many times the clipboard is opened for a write before giving up
/// (matches the capture-side reader), and the pause between attempts.
const CLIPBOARD_OPEN_ATTEMPTS: u32 = 5;
const CLIPBOARD_OPEN_RETRY_MS: u64 = 30;

/// Serializes whole paste sequences. Two pastes interleaving would let the
/// second one capture the first's pasted item as its "previous" clipboard
/// and leave that item as the final clipboard.
static PASTE_SERIAL: Mutex<()> = Mutex::new(());

/// Runs `body` while holding the process-wide paste lock.
fn with_paste_lock<T>(body: impl FnOnce() -> T) -> T {
    let _guard: MutexGuard<'_, ()> = PASTE_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    body()
}

/// Paste worker threads still owned by the launcher, so shutdown can join
/// them instead of abandoning a clipboard restore.
#[derive(Default)]
pub struct PasteWorkers {
    handles: Mutex<Vec<JoinHandle<()>>>,
}

impl PasteWorkers {
    /// Keeps `handle`, dropping handles of workers that already finished.
    fn track(&self, handle: JoinHandle<()>) {
        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        handles.retain(|running| !running.is_finished());
        handles.push(handle);
    }

    /// Joins every tracked worker within `budget` in total. Returns how
    /// many were still running at the deadline and were detached.
    pub fn join_all(&self, budget: Duration) -> usize {
        let handles: Vec<JoinHandle<()>> = {
            let mut guard = self.handles.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain(..).collect()
        };
        let deadline = std::time::Instant::now() + budget;
        let mut detached = 0;
        for handle in handles {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if !join_with_deadline(handle, remaining) {
                detached += 1;
            }
        }
        detached
    }

    /// Number of tracked workers that have not finished yet.
    pub fn running(&self) -> usize {
        self.handles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|handle| !handle.is_finished())
            .count()
    }
}

/// Everything one paste needs beyond the item and the target: all cheap
/// `Arc` clones taken from the [`DesktopExecContext`].
#[derive(Clone)]
pub struct PasteDeps {
    /// Where the finished paste result is pushed for the view.
    pub results: Arc<Mutex<Vec<Result<String, String>>>>,
    /// Self-write suppression shared with the capture session.
    pub self_writes: Arc<SelfWriteGuard>,
    /// Tracks the worker so shutdown can join it.
    pub workers: Arc<PasteWorkers>,
}

impl PasteDeps {
    /// Fresh, unshared dependencies (tests).
    pub fn new() -> Self {
        Self {
            results: Arc::new(Mutex::new(Vec::new())),
            self_writes: Arc::new(SelfWriteGuard::new()),
            workers: Arc::new(PasteWorkers::default()),
        }
    }
}

impl Default for PasteDeps {
    fn default() -> Self {
        Self::new()
    }
}

/// What a clipboard paste is allowed to do, decided before any Win32
/// call runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PastePlan {
    /// Write the item back to the clipboard only: there is no valid
    /// target window, so injecting `Ctrl+V` would type into whatever
    /// happens to be in front.
    CopyOnly,
    /// Restore `hwnd` and paste into it.
    PasteInto(isize),
}

/// Plans one clipboard paste for `target_hwnd`.
///
/// Only a positive handle can receive a paste: `None`, `0` and any other
/// non-window value mean "no target", which is a copy-only paste. Pure,
/// so the rule is unit-testable. See [`PastePlan`].
pub fn plan_clipboard_paste(target_hwnd: Option<isize>) -> PastePlan {
    match target_hwnd {
        Some(hwnd) if hwnd > 0 => PastePlan::PasteInto(hwnd),
        _ => PastePlan::CopyOnly,
    }
}

/// Whether the paste worker may inject the paste chord.
///
/// The target must be a real window handle **and** the live foreground
/// window: the item is only typed into the window that actually has
/// focus, never into whatever happens to be in front. Pure, so tests can
/// prove the "never inject blindly" rule without Win32.
pub fn paste_target_focused(target_hwnd: isize, foreground: Option<isize>) -> bool {
    target_hwnd > 0 && foreground == Some(target_hwnd)
}

/// Pastes one clipboard item to the previous window (CLIP-05).
///
/// With a valid `target_hwnd` the Win32 sequence runs on a worker thread
/// ([`run_background_paste`]) and reports its result asynchronously; without one
/// the item is only copied to the clipboard (`Copied (no target
/// window)`) and nothing is injected. Dry-run safe: every call is
/// recorded, and a copy-only paste records `copy_only=true`.
pub fn paste_clipboard_item(
    item: &zug_clip::item::ClipboardItem,
    target_hwnd: Option<isize>,
    deps: PasteDeps,
) -> ExecOutcome {
    paste_clipboard_item_with(item, target_hwnd, deps, false)
}

/// Pastes one clipboard item as **plain text** (`CF_UNICODETEXT` only) to
/// the previous window (CLIP-05/06): the target receives no HTML/RTF
/// payload, so formatting is stripped. Same focus rules, worker thread and
/// dry-run gating as [`paste_clipboard_item`]; an item without text fails
/// instead of injecting nothing.
pub fn paste_clipboard_plain_text(
    item: &zug_clip::item::ClipboardItem,
    target_hwnd: Option<isize>,
    deps: PasteDeps,
) -> ExecOutcome {
    if zug_clip::paste::paste_formats(item, true).is_empty() {
        return ExecOutcome::Failed("this item has no text to paste".to_owned());
    }
    paste_clipboard_item_with(item, target_hwnd, deps, true)
}

/// [`paste_clipboard_item`] with the plain-text switch threaded through.
fn paste_clipboard_item_with(
    item: &zug_clip::item::ClipboardItem,
    target_hwnd: Option<isize>,
    deps: PasteDeps,
    plain_text: bool,
) -> ExecOutcome {
    match plan_clipboard_paste(target_hwnd) {
        PastePlan::CopyOnly => match copy_item_to_clipboard(item, &deps.self_writes, plain_text) {
            Ok(_) => ExecOutcome::Executed {
                toast: if plain_text {
                    "Copied as plain text (no target window)".to_owned()
                } else {
                    "Copied (no target window)".to_owned()
                },
                hide_launcher: true,
            },
            Err(err) => ExecOutcome::Failed(format!("copy failed: {err}")),
        },
        PastePlan::PasteInto(hwnd) => {
            let item = item.clone();
            let workers = Arc::clone(&deps.workers);
            let thread_name = if plain_text {
                "zug-clip-paste-plain"
            } else {
                "zug-clip-paste"
            };
            let spawned = std::thread::Builder::new()
                .name(thread_name.to_owned())
                .spawn(move || {
                    let result = with_paste_lock(|| {
                        run_background_paste(&item, hwnd, &deps.self_writes, plain_text)
                    });
                    deps.results
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(result);
                });
            match spawned {
                Ok(handle) => {
                    workers.track(handle);
                    ExecOutcome::Executed {
                        toast: String::new(),
                        hide_launcher: true,
                    }
                }
                Err(err) => ExecOutcome::Failed(format!("paste worker failed: {err}")),
            }
        }
    }
}

/// The off-thread paste: settle, restore focus, verify it, paste.
///
/// Runs entirely off the GPUI thread, so the 500 ms clipboard restore
/// delay never blocks a keystroke. Callers hold the paste lock
/// ([`with_paste_lock`]), so the previous clipboard read below is always
/// the real pre-paste clipboard, never another paste's item.
/// If focus cannot be confirmed the item is copied to the clipboard and
/// **no** input is injected.
fn run_background_paste(
    item: &zug_clip::item::ClipboardItem,
    target_hwnd: isize,
    self_writes: &SelfWriteGuard,
    plain_text: bool,
) -> Result<String, String> {
    let previous = if zug_platform::dry_run_enabled() {
        None
    } else {
        zug_clip::capture::read_clipboard_formats().ok()
    };
    std::thread::sleep(std::time::Duration::from_millis(PASTE_SETTLE_MS));
    let restore = zug_platform::restore_focus::restore_previous_foreground(target_hwnd);
    let confirmed = if zug_platform::dry_run_enabled() {
        // Dry-run applies nothing, so there is no live foreground window
        // to compare against; `paste_to_active` records every intended
        // call and never touches the host.
        restore.restored
    } else {
        restore.restored && wait_for_focus(target_hwnd)
    };
    let previous_formats = previous.as_deref();
    if !confirmed {
        write_item_or_restore(item, previous_formats, self_writes, plain_text)?;
        return Ok(if plain_text {
            "Copied as plain text (no target window)".to_owned()
        } else {
            "Copied (no target window)".to_owned()
        });
    }
    // Sequence number captured while our write still held the clipboard:
    // the restore below only runs while the clipboard holds exactly this
    // copy, so a user/other-app copy in the meantime is never overwritten.
    let written_sequence = write_item_or_restore(item, previous_formats, self_writes, plain_text)?;
    // Re-check focus after the clipboard write and before the chord: if
    // the target lost focus in between, the item stays copied and no
    // input is injected.
    if pre_inject_gate(
        zug_platform::dry_run_enabled(),
        target_hwnd,
        foreground_hwnd,
    ) == InjectGate::FocusShifted
    {
        return Ok(FOCUS_SHIFTED_TOAST.to_owned());
    }
    let target_app = window_process_name(target_hwnd);
    let inputs: Vec<_> = paste_chord_for(target_app.as_deref())
        .key_inputs()
        .into_iter()
        .map(|key| zug_platform::KeyInput {
            virtual_key: key.virtual_key,
            key_up: key.key_up,
        })
        .collect();
    finish_paste(
        || zug_platform::inject_input(&inputs).map_err(|err| err.to_string()),
        || std::thread::sleep(std::time::Duration::from_millis(PASTE_RESTORE_DELAY_MS)),
        || restore_clipboard_if_ours(previous.as_deref(), self_writes, written_sequence),
    )
    .map(|toast| {
        if plain_text {
            format!("{toast} as plain text")
        } else {
            toast
        }
    })
}

/// Writes the pasted `item` to the clipboard. If that write fails after
/// the previous clipboard was saved, best-effort puts the saved formats
/// back before the error is returned (see [`restore_after_failed_write`]).
fn write_item_or_restore(
    item: &zug_clip::item::ClipboardItem,
    previous: Option<&[zug_clip::item::FormatBlob]>,
    self_writes: &SelfWriteGuard,
    plain_text: bool,
) -> Result<Option<u32>, String> {
    restore_after_failed_write(
        || copy_item_to_clipboard(item, self_writes, plain_text),
        || match previous {
            Some(formats) => write_clipboard_formats(formats, self_writes).map(|_sequence| ()),
            None => Ok(()),
        },
    )
}

/// Runs `write`; if it fails, runs `restore` best-effort and returns the
/// write's error (a failed restore is logged, never masks the original
/// error). `write` may have emptied the clipboard before failing, which is
/// why the saved clipboard must go back. The side effects are injected so
/// the policy is unit-testable.
pub(crate) fn restore_after_failed_write<T>(
    write: impl FnOnce() -> Result<T, String>,
    restore: impl FnOnce() -> Result<(), String>,
) -> Result<T, String> {
    match write() {
        Ok(value) => Ok(value),
        Err(err) => {
            if let Err(restore_err) = restore() {
                tracing::warn!(
                    "clipboard restore after a failed paste write also failed: {restore_err}"
                );
            }
            Err(err)
        }
    }
}

/// Verdict on restoring the user's clipboard after a paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClipboardRestoreGate {
    /// The clipboard still holds this paste's temporary payload.
    Restore,
    /// Something newer was copied meanwhile: never overwrite it.
    KeepCurrent,
}

/// Whether the paste may put the previous clipboard snapshot back.
///
/// The worker records `GetClipboardSequenceNumber` while its own write
/// still holds the clipboard open (so no other app can have changed it
/// yet); before restoring it compares the live number. A mismatch means
/// the user (or another app) copied something new in the meantime, and
/// overwriting that would silently destroy their clipboard. Dry-run never
/// touches the host, so it always restores (the call is recorded, not
/// made). A missing sequence number on either side authorises no live
/// overwrite.
pub(crate) fn clipboard_restore_gate(
    dry_run: bool,
    written: Option<u32>,
    current: Option<u32>,
) -> ClipboardRestoreGate {
    if dry_run {
        return ClipboardRestoreGate::Restore;
    }
    match (written, current) {
        (Some(written), Some(current)) if written == current => ClipboardRestoreGate::Restore,
        _ => ClipboardRestoreGate::KeepCurrent,
    }
}

/// Restores the saved clipboard snapshot only while the clipboard is
/// still this paste's temporary payload (see [`clipboard_restore_gate`]).
fn restore_clipboard_if_ours(
    previous: Option<&[zug_clip::item::FormatBlob]>,
    self_writes: &SelfWriteGuard,
    written_sequence: Option<u32>,
) -> Result<(), String> {
    let Some(formats) = previous else {
        return Ok(());
    };
    let current = crate::desktop_hooks::clipboard_sequence_number();
    match clipboard_restore_gate(zug_platform::dry_run_enabled(), written_sequence, current) {
        ClipboardRestoreGate::Restore => {
            write_clipboard_formats(formats, self_writes).map(|_sequence| ())
        }
        ClipboardRestoreGate::KeepCurrent => {
            tracing::info!(
                "clipboard changed during the paste; keeping the newer contents instead of restoring"
            );
            Ok(())
        }
    }
}

/// The paste chord for a resolved target executable (`None` = unknown).
fn paste_chord_for(app: Option<&str>) -> zug_clip::paste::PasteChord {
    zug_clip::paste::TerminalTable::with_defaults().chord_for(app.unwrap_or(""))
}

/// Executable file name of the process that owns `target_hwnd`.
///
/// The terminal paste table matches on the app name, so a paste into
/// Windows Terminal needs the real `WindowsTerminal.exe` instead of an
/// empty string. Dry-run records the intended `get process image name`
/// calls and returns `None` (the default `Ctrl+V` chord).
fn window_process_name(target_hwnd: isize) -> Option<String> {
    if zug_platform::skip_if_dry_run(
        "GetWindowThreadProcessId",
        format!(
            "hwnd={target_hwnd}; OpenProcess PROCESS_QUERY_LIMITED_INFORMATION; QueryFullProcessImageNameW; CloseHandle"
        ),
    ) {
        return None;
    }
    #[cfg(windows)]
    {
        window_process_name_win32(target_hwnd)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn window_process_name_win32(target_hwnd: isize) -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let hwnd = windows::Win32::Foundation::HWND(target_hwnd as *mut std::ffi::c_void);
    let mut pid = 0u32;
    // SAFETY: `hwnd` is a borrowed window handle from the caller's target
    // and `pid` is valid output storage for the call's duration.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    process_image_name(pid)
}

/// Executable file name of `pid` (`WindowsTerminal.exe`), if readable.
#[cfg(windows)]
fn process_image_name(pid: u32) -> Option<String> {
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
    let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Toast for a paste whose target lost focus after the clipboard write.
const FOCUS_SHIFTED_TOAST: &str = "Copied (focus shifted before paste)";

/// Verdict of the last check before the paste chord is injected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InjectGate {
    /// Focus is confirmed (or dry-run): the chord may be injected.
    Inject,
    /// Focus moved after the clipboard write: inject nothing.
    FocusShifted,
}

/// Decides whether the paste chord may be injected.
///
/// Dry-run records intent and never queries the host, so `foreground`
/// is only called live. Otherwise the target must be the foreground
/// window ([`paste_target_focused`]). Pure given `foreground`, so the
/// rule is unit-testable.
pub(crate) fn pre_inject_gate(
    dry_run: bool,
    target_hwnd: isize,
    foreground: impl FnOnce() -> Option<isize>,
) -> InjectGate {
    if dry_run || paste_target_focused(target_hwnd, foreground()) {
        InjectGate::Inject
    } else {
        InjectGate::FocusShifted
    }
}

/// Injects the paste chord, then restores the previous clipboard.
///
/// On success it waits (`settle`) so the target reads the item before the
/// old clipboard returns, then restores. On an injection error (for
/// example UIPI blocking the input) it restores at once and returns the
/// error, so the user's clipboard is never left holding the pasted item.
/// The side effects are injected so this policy is unit-testable.
pub(crate) fn finish_paste(
    inject: impl FnOnce() -> Result<(), String>,
    settle: impl FnOnce(),
    restore: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    if let Err(err) = inject() {
        let _ = restore();
        return Err(format!("paste injection failed: {err}"));
    }
    settle();
    restore()?;
    Ok("Pasted".to_owned())
}

/// Waits (bounded) for `target_hwnd` to become the foreground window.
fn wait_for_focus(target_hwnd: isize) -> bool {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(PASTE_FOCUS_VERIFY_MS);
    loop {
        if paste_target_focused(target_hwnd, foreground_hwnd()) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(PASTE_FOCUS_POLL_MS));
    }
}

/// Live foreground window handle, or `None` under dry-run (the call is
/// recorded, never made).
fn foreground_hwnd() -> Option<isize> {
    if zug_platform::skip_if_dry_run("GetForegroundWindow", "hwnd_foreground") {
        return None;
    }
    #[cfg(windows)]
    {
        // SAFETY: `GetForegroundWindow` takes no arguments and returns a
        // borrowed top-level HWND (null when nothing is focused); the
        // handle is only compared as an integer, never dereferenced.
        let hwnd = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        (!hwnd.0.is_null()).then_some(hwnd.0 as isize)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Writes `item` back to the clipboard without injecting anything
/// (copy-only paste).
///
/// Dry-run first: the intent is recorded and the host clipboard is left
/// untouched, so tests and lab never overwrite the user's clipboard.
fn copy_item_to_clipboard(
    item: &zug_clip::item::ClipboardItem,
    self_writes: &SelfWriteGuard,
    plain_text: bool,
) -> Result<Option<u32>, String> {
    let formats = zug_clip::paste::paste_formats(item, plain_text);
    let names: Vec<&str> = formats.iter().map(|blob| blob.format.as_str()).collect();
    if zug_platform::skip_if_dry_run(
        "SetClipboardData",
        format!(
            "copy_only=true plain_text={plain_text} formats=[{}] count={}",
            names.join(", "),
            formats.len()
        ),
    ) {
        return Ok(None);
    }
    write_clipboard_formats(&formats, self_writes)
}

/// Real clipboard write of already-collected formats (no dry-run gate:
/// the caller gated it).
///
/// Every write is tagged `ExcludeClipboardContentFromMonitorProcessing`
/// so other clipboard monitors skip it, and its resulting sequence number
/// is recorded in `self_writes` so Zug's own capture session ignores it.
/// The sequence number is also returned, captured while the clipboard is
/// still open (no other app can change it in that window), so the paste
/// restore can prove the clipboard still holds our payload.
/// The open is retried briefly, since another app may hold the clipboard.
#[cfg(windows)]
fn write_clipboard_formats(
    formats: &[zug_clip::item::FormatBlob],
    self_writes: &SelfWriteGuard,
) -> Result<Option<u32>, String> {
    use clipboard_win::raw;

    let mut open_error = String::new();
    let mut opened = false;
    for attempt in 0..CLIPBOARD_OPEN_ATTEMPTS {
        match raw::open() {
            Ok(()) => {
                opened = true;
                break;
            }
            Err(err) => {
                open_error = format!("OpenClipboard failed: {err}");
                if attempt + 1 < CLIPBOARD_OPEN_ATTEMPTS {
                    std::thread::sleep(Duration::from_millis(CLIPBOARD_OPEN_RETRY_MS));
                }
            }
        }
    }
    if !opened {
        return Err(open_error);
    }
    let outcome = (|| {
        raw::empty().map_err(|err| format!("EmptyClipboard failed: {err}"))?;
        for (index, blob) in formats.iter().enumerate() {
            let format = clipboard_format_id(&blob.format)
                .ok_or_else(|| format!("RegisterClipboardFormatW({}) returned 0", blob.format))?;
            // `set` clears the clipboard, so only the first format uses
            // it; the rest join the same copy.
            let written = if index == 0 {
                raw::set(format, &blob.data)
            } else {
                raw::set_without_clear(format, &blob.data)
            };
            written.map_err(|err| format!("SetClipboardData({}) failed: {err}", blob.format))?;
        }
        if !formats
            .iter()
            .any(|blob| blob.format == zug_clip::privacy::FORMAT_EXCLUDE_MONITOR)
        {
            let marker = clipboard_format_id(zug_clip::privacy::FORMAT_EXCLUDE_MONITOR)
                .ok_or_else(|| "RegisterClipboardFormatW(exclude-monitor) returned 0".to_owned())?;
            // The marker's payload is ignored by monitors; one zero byte
            // keeps the allocation non-empty.
            raw::set_without_clear(marker, &[0u8])
                .map_err(|err| format!("SetClipboardData(exclude-monitor) failed: {err}"))?;
        }
        Ok(())
    })();
    // The clipboard is still open, so no other app can change it: this is
    // exactly the sequence number our writes produced. Recorded even when
    // the write failed, because EmptyClipboard may already have changed it.
    let sequence = crate::desktop_hooks::clipboard_sequence_number();
    if let Some(sequence) = sequence {
        self_writes.record(sequence);
    }
    let _ = raw::close();
    outcome.map(|()| sequence)
}

#[cfg(not(windows))]
fn write_clipboard_formats(
    _formats: &[zug_clip::item::FormatBlob],
    _self_writes: &SelfWriteGuard,
) -> Result<Option<u32>, String> {
    Err("clipboard write is Windows only".to_owned())
}

/// Clipboard format id for a stored format name: standard ids map
/// directly, named formats (`HTML Format`, `PNG`, …) register on demand.
/// Mirrors `zug_clip::paste`'s private mapping so a copy-only paste
/// writes the same formats the full paste would.
#[cfg(windows)]
fn clipboard_format_id(name: &str) -> Option<u32> {
    match name {
        zug_clip::item::FORMAT_UNICODE_TEXT => Some(13),
        zug_clip::item::FORMAT_HDROP => Some(15),
        zug_clip::item::FORMAT_DIBV5 => Some(17),
        _ => clipboard_win::raw::register_format(name).map(|id| id.get()),
    }
}

fn mode_label() -> &'static str {
    if zug_platform::dry_run_enabled() {
        "dry run"
    } else {
        "live"
    }
}

fn execute_calculator(query: &str, ctx: &mut DesktopExecContext) -> ExecOutcome {
    if query.trim().is_empty() {
        return ExecOutcome::Failed("empty calculator query".to_owned());
    }
    let mut calculator = zug_calc::Calculator::new();
    match calculator.evaluate(query) {
        Err(err) => ExecOutcome::Failed(format!("calculator error: {err}")),
        Ok(result) => {
            let answer = if !result.copy_text.is_empty() {
                result.copy_text.clone()
            } else {
                result.display.clone()
            };
            if let Some(sink) = ctx.clipboard_sink.clone() {
                // Poisoned by an earlier panicking test/handler is not a reason
                // to drop the copy: recover the guard.
                sink.lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .push(answer.clone());
                // Record the same intent the dry-run log would carry,
                // so lab asserts see the copy in dry-run too.
                let _ = zug_platform::skip_if_dry_run(
                    "clipboard-write",
                    format!("chars={}", answer.len()),
                );
            } else if !zug_platform::skip_if_dry_run(
                "clipboard-write",
                format!("chars={}", answer.len()),
            ) {
                // Live path only: skip_if_dry_run recorded the intent
                // and returned true in dry-run, so reaching here means
                // the host clipboard is safe to touch.
                #[cfg(windows)]
                {
                    if let Err(err) = clipboard_win::set_clipboard_string(&answer) {
                        return ExecOutcome::Failed(format!("clipboard write failed: {err:?}"));
                    }
                }
                #[cfg(not(windows))]
                {
                    return ExecOutcome::Failed("clipboard write is Windows only".to_owned());
                }
            }
            ExecOutcome::Executed {
                toast: format!("Copied: {answer}"),
                hide_launcher: false,
            }
        }
    }
}

fn execute_system(command: SystemCommand, ctx: &mut DesktopExecContext) -> ExecOutcome {
    let outcome = zug_sys::exec::execute(command, &mut ctx.confirm);
    if outcome.armed {
        return ExecOutcome::NeedsConfirm {
            toast: outcome.toast.unwrap_or_else(|| {
                format!("Press Enter again to {} · Esc to cancel", command.title())
            }),
        };
    }
    if let Some(err) = outcome.error {
        return ExecOutcome::Failed(err);
    }
    let toast = if outcome.dry_run {
        format!("Dry run: {}", command.title())
    } else {
        command.title().to_owned()
    };
    ExecOutcome::Executed {
        toast,
        hide_launcher: system_hides_launcher(command),
    }
}

/// Whether a system command hides the launcher after running.
///
/// Volume, media transport and brightness stay open so repeat
/// adjustments do not need re-opening; everything else hides.
fn system_hides_launcher(command: SystemCommand) -> bool {
    use zug_sys::catalog::SystemCommand as Cmd;
    !(command.is_audio_system()
        || matches!(
            command,
            Cmd::PlayOrPauseMedia
                | Cmd::NextTrack
                | Cmd::PreviousTrack
                | Cmd::SeekForward
                | Cmd::SeekBackward
                | Cmd::BrightnessUp
                | Cmd::BrightnessDown
                | Cmd::SetBrightness0
                | Cmd::SetBrightness25
                | Cmd::SetBrightness50
                | Cmd::SetBrightness75
                | Cmd::SetBrightness100
        ))
}

fn execute_window(command: WmCommand, ctx: &mut DesktopExecContext) -> ExecOutcome {
    let mut exec_ctx = match build_wm_context(command, ctx) {
        Ok(exec_ctx) => exec_ctx,
        Err(err) => return ExecOutcome::Failed(err),
    };
    // `execute_session` refreshes the live virtual-desktop model before a
    // desktop command and advances it afterwards, so switching desktops
    // acts on the current desktop list/count instead of the defaults
    // (WIN-18, EVALUATION_VS_RAYCAST.md §5). Dry-run refreshes a fixture
    // model, so tests stay deterministic.
    match zug_wm::commands::execute_session(
        &command,
        &mut exec_ctx,
        &mut ctx.restore_stack,
        &mut ctx.fullscreen,
        ctx.half_cycle,
    ) {
        Ok(outcome) => {
            let toast = if outcome.dry_run {
                format!("Dry run: {}", command.title)
            } else {
                command.title.to_owned()
            };
            ExecOutcome::Executed {
                toast,
                hide_launcher: true,
            }
        }
        Err(err) => ExecOutcome::Failed(format!("window command failed: {err}")),
    }
}

/// Builds the live [`ExecContext`] for a window command.
///
/// Under dry-run the injected fixtures feed the planner. On live Windows
/// the executor enumerates real windows and monitors and resolves the
/// target through [`resolve_target_window`] — a window command without a
/// live target fails with `no active target window` instead of resizing
/// an arbitrary window.
fn build_wm_context(_command: WmCommand, ctx: &DesktopExecContext) -> Result<ExecContext, String> {
    use zug_wm::win32::frame_inset_for;
    let dry_run = zug_platform::dry_run_enabled();
    let (windows, monitors) = live_windows_and_monitors();
    compose_wm_context(
        ctx.target_hwnd,
        windows,
        monitors,
        dry_run,
        ctx.own_hwnd,
        |hwnd| {
            // Live DWM read; zero under dry-run (fixture HWNDs are not
            // real handles) so no Win32 read runs in tests.
            if dry_run {
                FrameInset::zero()
            } else {
                frame_inset_for(hwnd)
            }
        },
    )
}

/// The windows and monitors a window/switcher action runs against:
/// fixtures under dry-run, live `EnumWindows` + `all_monitors` otherwise
/// (with the fixture monitors as the fallback when the host reports none).
fn live_windows_and_monitors() -> (Vec<DesktopWindow>, Vec<MonitorWorkArea>) {
    use zug_wm::win32::{enumerate_windows, fixture_monitors, fixture_windows};
    if zug_platform::dry_run_enabled() {
        return (fixture_windows(), fixture_monitors());
    }
    let windows = enumerate_windows();
    let live: Vec<MonitorWorkArea> = zug_platform::monitor::all_monitors()
        .iter()
        .map(MonitorWorkArea::from)
        .collect();
    let monitors = if live.is_empty() {
        fixture_monitors()
    } else {
        live
    };
    (windows, monitors)
}

/// Index of the window a window command may move.
///
/// Live mode refuses to guess: `target_hwnd` must be positive, must not
/// be Zug's own launcher window, and must still be in `windows` (the
/// enumeration taken now). A window that closed between capture and
/// dispatch therefore fails the command instead of resizing somebody
/// else's window. Only under dry-run does a missing target fall back to
/// the first fixture window, which keeps the planner tests deterministic.
pub(crate) fn resolve_target_window(
    target_hwnd: Option<isize>,
    windows: &[zug_wm::types::DesktopWindow],
    dry_run: bool,
    own_hwnd: Option<isize>,
) -> Option<usize> {
    if let Some(hwnd) = target_hwnd.filter(|hwnd| *hwnd > 0) {
        // Never move the launcher itself.
        if Some(hwnd) == own_hwnd {
            return None;
        }
        if let Some(index) = windows.iter().position(|window| window.hwnd == hwnd) {
            return Some(index);
        }
        // The target disappeared: a live run must not substitute another
        // window, and a dry run falls through to the fixture.
        if !dry_run {
            return None;
        }
    } else if !dry_run {
        return None;
    }
    (!windows.is_empty()).then_some(0)
}

/// Builds the [`ExecContext`] from an already-enumerated window list.
///
/// Split out from [`build_wm_context`] so the missing/stale-target rule,
/// the monitor clamping and the supporting `windows` list are unit-tested
/// with fixtures in both modes; `frame_inset` is injected so a test never
/// reads DWM.
fn compose_wm_context(
    target_hwnd: Option<isize>,
    windows: Vec<zug_wm::types::DesktopWindow>,
    monitors: Vec<zug_wm::types::MonitorWorkArea>,
    dry_run: bool,
    own_hwnd: Option<isize>,
    frame_inset: impl FnOnce(isize) -> FrameInset,
) -> Result<ExecContext, String> {
    let index = resolve_target_window(target_hwnd, &windows, dry_run, own_hwnd)
        .ok_or_else(|| "no active target window".to_owned())?;
    let (hwnd, current, monitor_index, is_maximized) = {
        let window = &windows[index];
        (
            window.hwnd,
            window.rect,
            window.monitor_index,
            window.is_maximized,
        )
    };
    let mut monitor_index = monitor_index;
    if monitor_index >= monitors.len() {
        monitor_index = monitors.len().saturating_sub(1);
    }
    let monitor = monitors
        .get(monitor_index)
        .copied()
        .unwrap_or(zug_wm::types::MonitorWorkArea::new(0, 0, 1920, 1040));
    let mut exec_ctx = ExecContext::new(hwnd, current, monitor, monitors, monitor_index);
    exec_ctx.windows = windows;
    exec_ctx.is_maximized = is_maximized;
    exec_ctx.frame_inset = frame_inset(hwnd);
    Ok(exec_ctx)
}

fn execute_app(app: &App) -> ExecOutcome {
    let outcome = zug_apps::launch::launch_enter(app, &zug_apps::launch::running_windows());
    describe_launch(outcome, app, "Launched")
}

// ── Switch Windows (WIN-17) ─────────────────────────────────────────

/// The WIN-17 `Switch Windows` row id (`zug_wm::all_wm_commands`).
pub const SWITCH_WINDOWS_ROW_ID: &str = "switch-windows";

/// Footer text the WIN-17 row used to fail with before the switcher was
/// mounted. Kept as the negative evidence in the executor's tests: a listed
/// catalog command must never come back as this string.
pub const SWITCH_WINDOWS_UNWIRED: &str = "Switch Windows: switcher view not mounted yet";

/// Whether `id` is the `Switch Windows` row, which opens a view instead
/// of moving the target window.
pub fn is_window_switcher_row(id: &str) -> bool {
    id == SWITCH_WINDOWS_ROW_ID
}

/// The WIN-17 Switch Windows model: the windows the sub-view lists (MRU
/// first), the fuzzy search over them and the per-window actions.
///
/// [`Self::prepare`] is the one call the sub-view needs: it enumerates
/// live windows outside dry-run and the fixtures inside it, so lab
/// scenarios render a deterministic list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowSwitcherView {
    windows: Vec<DesktopWindow>,
    monitors: Vec<MonitorWorkArea>,
}

impl WindowSwitcherView {
    /// Enumerates and orders the switchable windows.
    pub fn prepare() -> Self {
        let (windows, monitors) = live_windows_and_monitors();
        let history: Vec<isize> = foreground_hwnd().into_iter().collect();
        Self::from_parts(windows, monitors, &history)
    }

    /// Builds the view from an already-enumerated list; `history` holds
    /// the focus trail, most recent first
    /// ([`zug_wm::switcher::mru_order`]).
    pub fn from_parts(
        windows: Vec<DesktopWindow>,
        monitors: Vec<MonitorWorkArea>,
        history: &[isize],
    ) -> Self {
        Self {
            windows: zug_wm::switcher::mru_order(&windows, history),
            monitors,
        }
    }

    /// The listed windows, most recently used first.
    pub fn windows(&self) -> &[DesktopWindow] {
        &self.windows
    }

    /// Number of listed windows.
    pub fn len(&self) -> usize {
        self.windows.len()
    }

    /// Whether there is nothing to switch to.
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// Fuzzy window search (title + app); an empty query keeps MRU order.
    pub fn search(&self, query: &str) -> Vec<ScoredWindow> {
        zug_wm::switcher::search_windows(query, &self.windows)
    }

    /// Applies one switcher action (`focus` / `minimize` / `close` /
    /// `fullscreen` / `minimize-to-tray`) to the window `hwnd`, dry-run
    /// aware (`zug_wm::switcher::apply_switcher_action`).
    pub fn apply(
        &self,
        action: SwitcherAction,
        hwnd: isize,
    ) -> Result<zug_wm::ApplyOutcome, zug_wm::WmError> {
        let window = self
            .windows
            .iter()
            .find(|window| window.hwnd == hwnd)
            .ok_or(zug_wm::WmError::InvalidHwnd)?;
        let monitor = self
            .monitors
            .get(window.monitor_index)
            .or_else(|| self.monitors.first())
            .copied();
        zug_wm::switcher::apply_switcher_action(
            action,
            window,
            &SwitcherContext::from_window(window),
            monitor,
        )
    }
}

// ── App-row Action Panel verbs (SRCH-10) ────────────────────────────

/// One app-row verb from the Action Panel
/// (EVALUATION_VS_RAYCAST.md §2.4: the 13 dead-end actions).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppAction {
    /// `Ctrl+Enter`: launch a second instance even when one is running.
    OpenNewWindow,
    /// Run elevated (`ShellExecuteExW runas`); never raises UAC in dry-run.
    RunAsAdmin,
    /// Close every window of the app (`WM_CLOSE`).
    Quit,
    /// Uninstall (Enter-to-confirm, like a destructive system command).
    Uninstall,
    /// Show the app's `.exe` in Explorer.
    Reveal,
    /// Open the `.exe` properties sheet.
    Properties,
}

impl AppAction {
    /// Every app verb, in Action Panel order.
    pub const ALL: [Self; 6] = [
        Self::OpenNewWindow,
        Self::RunAsAdmin,
        Self::Quit,
        Self::Uninstall,
        Self::Reveal,
        Self::Properties,
    ];

    /// The Action Panel / `zug-search` dispatch id.
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenNewWindow => "open-new-window",
            Self::RunAsAdmin => "run-as-admin",
            Self::Quit => "quit",
            Self::Uninstall => "uninstall",
            Self::Reveal => "reveal",
            Self::Properties => "properties",
        }
    }

    /// The verb behind an Action Panel id.
    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|action| action.id() == id.as_str())
    }

    /// Human-readable verb for toasts.
    pub fn title(self) -> &'static str {
        match self {
            Self::OpenNewWindow => "Open in New Window",
            Self::RunAsAdmin => "Run as Administrator",
            Self::Quit => "Quit App",
            Self::Uninstall => "Uninstall",
            Self::Reveal => "Show in File Explorer",
            Self::Properties => "Properties",
        }
    }
}

/// Runs one [`AppAction`] against `app`.
///
/// `confirmed` only matters for [`AppAction::Uninstall`]: `false` arms the
/// Enter-to-confirm guard and returns [`ExecOutcome::NeedsConfirm`],
/// `true` runs it. Every engine is dry-run safe, so lab and tests only
/// record intents.
pub fn execute_app_action(action: AppAction, app: &App, confirmed: bool) -> ExecOutcome {
    match action {
        AppAction::OpenNewWindow => execute_open_new_window(app),
        AppAction::RunAsAdmin => execute_run_as_admin(app),
        AppAction::Quit => execute_quit_app(app),
        AppAction::Uninstall => execute_uninstall_app(app, confirmed),
        AppAction::Reveal => execute_reveal_in_explorer(app),
        AppAction::Properties => execute_app_properties(app),
    }
}

/// Resolves the catalog app behind `row_id` and runs `action` on it.
///
/// This is the Action Panel entry point: the panel knows the row id, not
/// the [`App`]. A row that is not an app fails with a clear toast instead
/// of silently doing nothing.
pub fn execute_app_row_action(
    action: AppAction,
    row_id: &str,
    ctx: &DesktopExecContext,
    confirmed: bool,
) -> ExecOutcome {
    match ctx.catalog.app_by_id(row_id) {
        Some(app) => execute_app_action(action, app, confirmed),
        None => ExecOutcome::Failed(format!(
            "{} needs an app row (row {row_id:?} is not an app)",
            action.title()
        )),
    }
}

/// `Ctrl+Enter` on an app: always a new instance, never a focus steal
/// (`zug_apps::launch::launch_new_instance`).
pub fn execute_open_new_window(app: &App) -> ExecOutcome {
    let running = zug_apps::launch::running_windows();
    describe_launch(
        zug_apps::launch::launch_new_instance(app, &running),
        app,
        "Opened in a new window",
    )
}

/// `Ctrl+Shift+Enter` on an app: run it elevated
/// (`zug_apps::launch::run_as_admin`). Dry-run records the `runas` intent
/// and never raises UAC.
pub fn execute_run_as_admin(app: &App) -> ExecOutcome {
    describe_launch(
        zug_apps::launch::run_as_admin(app),
        app,
        "Launching as admin",
    )
}

/// Quits every window of `app` (`zug_apps::quit`, hung-first ordering).
pub fn execute_quit_app(app: &App) -> ExecOutcome {
    use zug_apps::quit::{quit_with, QuitAction, QuitWindow};
    let running = zug_apps::launch::running_windows();
    let targets: Vec<QuitWindow> = running
        .into_iter()
        .filter(|window| {
            // The crate's own app↔window rule (exe stem + AUMID tokens),
            // applied per window so only this app's windows are closed.
            zug_apps::launch::find_running_window(app, std::slice::from_ref(window)).is_some()
        })
        .map(QuitWindow::from)
        .collect();
    if targets.is_empty() {
        return ExecOutcome::Failed(format!("{} is not running", app.title));
    }
    let count = targets.len();
    let outcome = quit_with(&targets, None, QuitAction::QuitAll);
    let verb = if count == 1 {
        format!("Quit {}", app.title)
    } else {
        format!("Quit {} ({count} windows)", app.title)
    };
    let toast = if outcome.dry_run {
        format!("Dry run: {verb}")
    } else {
        verb
    };
    ExecOutcome::Executed {
        toast,
        hide_launcher: true,
    }
}

/// Uninstalls `app` (`zug_apps::uninstall`). `confirmed = false` arms the
/// Enter-to-confirm guard, exactly like a destructive system command.
pub fn execute_uninstall_app(app: &App, confirmed: bool) -> ExecOutcome {
    use zug_apps::uninstall::{uninstall_app, UninstallAction};
    let outcome = uninstall_app(app, confirmed);
    match outcome.action {
        UninstallAction::NeedsConfirm { display_name } => ExecOutcome::NeedsConfirm {
            toast: format!("Press Enter again to uninstall {display_name} · Esc to cancel"),
        },
        UninstallAction::Unavailable => {
            ExecOutcome::Failed(format!("no uninstaller found for {}", app.title))
        }
        action => {
            let toast = if outcome.dry_run {
                format!("Dry run: Uninstalling {}", app.title)
            } else {
                format!(
                    "Uninstalling {} ({})",
                    app.title,
                    match action {
                        UninstallAction::RemoveMsixPackage { .. } => "package",
                        _ => "uninstaller",
                    }
                )
            };
            ExecOutcome::Executed {
                toast,
                hide_launcher: true,
            }
        }
    }
}

/// Reveals the app's resolved `.exe` in Explorer
/// (`zug_apps::file_location::reveal_in_explorer`).
pub fn execute_reveal_in_explorer(app: &App) -> ExecOutcome {
    describe_file_location(
        zug_apps::file_location::reveal_in_explorer(app),
        app,
        "Revealed",
    )
}

/// Opens the app's `.exe` properties sheet
/// (`zug_apps::file_location::open_properties`).
fn execute_app_properties(app: &App) -> ExecOutcome {
    describe_file_location(
        zug_apps::file_location::open_properties(app),
        app,
        "Opened properties for",
    )
}

/// Shared launch toast mapping for [`execute_app`] and the app verbs.
fn describe_launch(
    outcome: zug_apps::launch::LaunchOutcome,
    app: &App,
    fallback_verb: &str,
) -> ExecOutcome {
    use zug_apps::launch::LaunchAction;
    let verb = match &outcome.action {
        LaunchAction::Focus { .. } => "Focused",
        LaunchAction::Activate { .. } | LaunchAction::Open { .. } => "Launched",
        LaunchAction::RunAs { .. } => "Launching as admin",
        LaunchAction::Unavailable => fallback_verb,
    };
    if matches!(outcome.action, LaunchAction::Unavailable) {
        return ExecOutcome::Failed(format!("no launch target for {:?}", app.title));
    }
    let toast = if outcome.dry_run {
        format!("Dry run: {verb} {}", app.title)
    } else {
        format!("{verb} {}", app.title)
    };
    ExecOutcome::Executed {
        toast,
        hide_launcher: true,
    }
}

/// Shared file-location toast mapping for the reveal / properties verbs.
fn describe_file_location(
    outcome: zug_apps::file_location::FileLocationOutcome,
    app: &App,
    verb: &str,
) -> ExecOutcome {
    use zug_apps::file_location::FileLocationAction;
    match outcome.action {
        FileLocationAction::Unavailable => ExecOutcome::Failed(format!(
            "{} has no .exe to show (Store app or unresolved shortcut)",
            app.title
        )),
        _ => {
            let toast = if outcome.dry_run {
                format!("Dry run: {verb} {}", app.title)
            } else {
                format!("{verb} {}", app.title)
            };
            ExecOutcome::Executed {
                toast,
                hide_launcher: true,
            }
        }
    }
}

// ── File-row Action Panel verbs (SRCH-10) ───────────────────────────

/// What one file-row Action Panel verb maps onto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileActionTarget {
    /// A `zug_index::actions` action id (`ACTION_REVEAL`, …).
    Engine(&'static str),
    /// Open the file with a named program (`open-with-notepad`).
    Program(&'static str),
    /// Rename: the new name comes from the inline editor
    /// ([`rename_file`]).
    NeedsName,
}

/// Maps an Action Panel file id (`reveal`, `move-to-bin`, `open-with-*`,
/// `copy-path`, `compress`, …) onto the engine action that performs it.
///
/// Pure, so the mapping is unit-testable and cannot drift from the ids
/// `zug_search::actions` publishes.
pub fn file_action_target(action_id: &str) -> Option<FileActionTarget> {
    use zug_index::actions::{
        ACTION_COMPRESS, ACTION_COPY_PATH, ACTION_OPEN, ACTION_OPEN_WITH, ACTION_PROPERTIES,
        ACTION_RECYCLE, ACTION_REVEAL, ACTION_TERMINAL, ACTION_VSCODE,
    };
    let target = match action_id.trim().to_ascii_lowercase().as_str() {
        "open" | "open-file" => FileActionTarget::Engine(ACTION_OPEN),
        "reveal" | "reveal-in-explorer" => FileActionTarget::Engine(ACTION_REVEAL),
        "move-to-bin" | "recycle-bin" | "delete" | "trash" => {
            FileActionTarget::Engine(ACTION_RECYCLE)
        }
        "rename" => FileActionTarget::NeedsName,
        "open-with" => FileActionTarget::Engine(ACTION_OPEN_WITH),
        "open-with-notepad" => FileActionTarget::Program("notepad.exe"),
        "open-with-vscode" => FileActionTarget::Engine(ACTION_VSCODE),
        "open-with-terminal" => FileActionTarget::Engine(ACTION_TERMINAL),
        "open-with-explorer" => FileActionTarget::Engine(ACTION_REVEAL),
        "copy-path" | "copy-path-forward" | "copy-path-wsl" => {
            FileActionTarget::Engine(ACTION_COPY_PATH)
        }
        "open-vscode" | "open-in-vscode" | "open-with-code" => {
            FileActionTarget::Engine(ACTION_VSCODE)
        }
        "open-terminal" | "open-in-terminal" => FileActionTarget::Engine(ACTION_TERMINAL),
        "compress" | "compress-to-zip" | "zip" => FileActionTarget::Engine(ACTION_COMPRESS),
        "properties" => FileActionTarget::Engine(ACTION_PROPERTIES),
        _ => return None,
    };
    Some(target)
}

/// Runs one Action Panel file verb on `path` through `zug_index::actions`.
///
/// Rename needs a name, so it reports that instead of guessing one — the
/// shell calls [`rename_file`] with the inline editor's text.
pub fn execute_file_action(action_id: &str, path: &str) -> ExecOutcome {
    let Some(target) = file_action_target(action_id) else {
        return ExecOutcome::Failed(format!("unknown file action: {action_id:?}"));
    };
    let entry = file_entry_for(path);
    match target {
        FileActionTarget::NeedsName => ExecOutcome::Failed(format!(
            "Rename {}: type a new name first",
            entry.file_name()
        )),
        FileActionTarget::Program(program) => open_file_with(path, program),
        FileActionTarget::Engine(engine_id) => {
            match zug_index::actions::run_action(engine_id, &entry) {
                Ok(Some(plan)) => {
                    let verb = file_action_toast(engine_id, &entry);
                    ExecOutcome::Executed {
                        toast: if plan.dry_run() {
                            format!("Dry run: {verb}")
                        } else {
                            verb
                        },
                        hide_launcher: true,
                    }
                }
                Ok(None) => ExecOutcome::Failed(format!(
                    "{} is not available for {}",
                    action_id,
                    entry.file_name()
                )),
                Err(err) => ExecOutcome::Failed(format!("{} failed: {err}", action_id)),
            }
        }
    }
}

/// Renames `path` to `new_name` (`zug_index::actions::rename_entry`, which
/// never clobbers an existing destination).
pub fn rename_file(path: &str, new_name: &str) -> ExecOutcome {
    let entry = file_entry_for(path);
    match zug_index::actions::rename_entry(&entry, new_name) {
        Ok(plan) => ExecOutcome::Executed {
            toast: if plan.dry_run() {
                format!("Dry run: Renamed {} to {new_name}", entry.file_name())
            } else {
                format!("Renamed {} to {new_name}", entry.file_name())
            },
            hide_launcher: true,
        },
        Err(err) => ExecOutcome::Failed(format!("rename failed: {err}")),
    }
}

/// Opens `path` with a specific program through `ShellExecuteW`, dry-run gated.
///
/// `ShellExecuteW` (instead of `CreateProcess` on the program) is what keeps a
/// console program from flashing a console window, and it honours the
/// association's show state. [`zug_platform::run_system_command`] is the only
/// place that touches the API, and it records the intent under dry-run like
/// every other side effect.
pub fn open_file_with(path: &str, program: &str) -> ExecOutcome {
    let entry = file_entry_for(path);
    let name = entry.file_name();
    let dry_run = zug_platform::dry_run_enabled();
    // The path is one quoted parameter, so a space in a folder name can never be
    // read as a second argument.
    let parameters = format!("\"{path}\"");
    match zug_platform::run_system_command(program, &parameters) {
        Ok(()) => ExecOutcome::Executed {
            toast: if dry_run {
                format!("Dry run: Opened {name} with {program}")
            } else {
                format!("Opened {name} with {program}")
            },
            hide_launcher: true,
        },
        Err(err) => ExecOutcome::Failed(format!("open with {program} failed: {err}")),
    }
}

/// The toast one executed file action reports.
fn file_action_toast(engine_id: &str, entry: &FileEntry) -> String {
    use zug_index::actions::{
        ACTION_COMPRESS, ACTION_COPY_PATH, ACTION_OPEN, ACTION_OPEN_WITH, ACTION_PROPERTIES,
        ACTION_RECYCLE, ACTION_RENAME, ACTION_REVEAL, ACTION_TERMINAL, ACTION_VSCODE,
    };
    let name = entry.file_name();
    match engine_id {
        ACTION_REVEAL => format!("Revealed {name}"),
        ACTION_RECYCLE => format!("Moved {name} to the Recycle Bin"),
        ACTION_RENAME => format!("Renamed {name}"),
        ACTION_OPEN_WITH => format!("Choose an app for {name}"),
        ACTION_COPY_PATH => "Copied path".to_owned(),
        ACTION_VSCODE => format!("Opened {name} in VS Code"),
        ACTION_TERMINAL => format!("Opened a terminal in {}", entry.parent_dir()),
        ACTION_COMPRESS => format!("Compressed {name}"),
        ACTION_PROPERTIES => format!("Opened properties for {name}"),
        ACTION_OPEN => format!("Opened {name}"),
        other => format!("Ran {other}"),
    }
}

/// A [`FileEntry`] for `path`; the kind and size come from the filesystem
/// when the path still exists, and fall back to "file" for stale rows.
pub(crate) fn file_entry_for(path: &str) -> FileEntry {
    let metadata = std::fs::metadata(path).ok();
    let kind = match &metadata {
        Some(meta) if meta.is_dir() => EntryKind::Folder,
        _ => EntryKind::File,
    };
    let size = metadata.map(|meta| meta.len()).unwrap_or(0);
    FileEntry::new(path, kind, size)
}

// ── Clipboard management (CLIP-04/05/08) ────────────────────────────

/// The live clipboard store behind `ctx` (the capture thread's DB), or
/// `None` when capture is not running (lab, tests, dry-run).
pub fn clipboard_store(ctx: &DesktopExecContext) -> Option<Arc<Mutex<ClipboardStore>>> {
    let hooks = ctx.desktop_hooks.as_ref()?;
    let guard = hooks.lock().unwrap_or_else(|err| err.into_inner());
    guard.clipboard_store()
}

/// Toast for every clipboard verb when history is not running.
fn clipboard_unavailable() -> ExecOutcome {
    ExecOutcome::Failed("clipboard history is not running".to_owned())
}

/// Pins (or unpins) one clipboard item so it floats above the rest and
/// survives retention pruning and Clear History (CLIP-08).
pub fn toggle_pin_clipboard_item(item_id: &str, ctx: &DesktopExecContext) -> ExecOutcome {
    let Some(store) = clipboard_store(ctx) else {
        return clipboard_unavailable();
    };
    let mut guard = store.lock().unwrap_or_else(|err| err.into_inner());
    let item = match guard.get(item_id) {
        Ok(Some(item)) => item,
        Ok(None) => return ExecOutcome::Failed(format!("clipboard item {item_id:?} is gone")),
        Err(err) => return ExecOutcome::Failed(format!("clipboard read failed: {err}")),
    };
    let pinned = !item.pinned;
    match guard.set_pinned(item_id, pinned) {
        Ok(true) => ExecOutcome::Executed {
            toast: if pinned {
                "Pinned to the top".to_owned()
            } else {
                "Unpinned".to_owned()
            },
            hide_launcher: false,
        },
        Ok(false) => ExecOutcome::Failed(format!("clipboard item {item_id:?} is gone")),
        Err(err) => ExecOutcome::Failed(format!("pin failed: {err}")),
    }
}

/// Deletes one clipboard item (CLIP-08); its format blobs cascade.
pub fn delete_clipboard_item(item_id: &str, ctx: &DesktopExecContext) -> ExecOutcome {
    let Some(store) = clipboard_store(ctx) else {
        return clipboard_unavailable();
    };
    let mut guard = store.lock().unwrap_or_else(|err| err.into_inner());
    match guard.delete_item(item_id) {
        Ok(true) => ExecOutcome::Executed {
            toast: "Deleted from history".to_owned(),
            hide_launcher: false,
        },
        Ok(false) => ExecOutcome::Failed(format!("clipboard item {item_id:?} is gone")),
        Err(err) => ExecOutcome::Failed(format!("delete failed: {err}")),
    }
}

/// Clears the clipboard history, keeping pinned items (CLIP-08).
pub fn clear_clipboard_history(ctx: &DesktopExecContext) -> ExecOutcome {
    let Some(store) = clipboard_store(ctx) else {
        return clipboard_unavailable();
    };
    let mut guard = store.lock().unwrap_or_else(|err| err.into_inner());
    match guard.clear_unpinned() {
        Ok(0) => ExecOutcome::Executed {
            toast: "Clipboard history is already empty".to_owned(),
            hide_launcher: false,
        },
        Ok(deleted) => ExecOutcome::Executed {
            toast: format!("Cleared {deleted} clipboard items (pinned kept)"),
            hide_launcher: false,
        },
        Err(err) => ExecOutcome::Failed(format!("clear failed: {err}")),
    }
}

// ── Cloud Sync (DATA-02) ────────────────────────────────────────────

/// One Cloud Sync pass: `zug_config::sync::sync_dirs` between the config
/// dir and the folder Settings › Cloud Sync names.
///
/// Reads the live config (the toggle and folder live there), refuses when
/// sync is off or the folder is empty, and never writes under dry-run —
/// the intent is recorded instead.
pub fn trigger_cloud_sync() -> ExecOutcome {
    trigger_cloud_sync_with(&zug_config::ConfigStore::from_env())
}

/// [`trigger_cloud_sync`] against an explicit store, so tests and the lab
/// never read the user's real config directory.
pub fn trigger_cloud_sync_with(store: &zug_config::ConfigStore) -> ExecOutcome {
    let app = store.snapshot().app;
    if !app.cloud_sync_enabled {
        return ExecOutcome::Failed("Cloud Sync is off (Settings › Cloud Sync)".to_owned());
    }
    let folder = app.sync_folder.trim();
    if folder.is_empty() {
        return ExecOutcome::Failed("Set a sync folder first (Settings › Cloud Sync)".to_owned());
    }
    let sync_dir = std::path::PathBuf::from(folder);
    // Neither directory is logged: `local` names the Windows account
    // and `sync` is a folder the user picked. The file count is the
    // evidence a lab assert needs (the toast still names the folder).
    if zug_platform::skip_if_dry_run(
        "sync_dirs",
        format!("files={}", zug_config::ConfigFile::all().len()),
    ) {
        return ExecOutcome::Executed {
            toast: format!("Dry run: Synced config to {folder}"),
            hide_launcher: false,
        };
    }
    match zug_config::sync::sync_dirs(store.dir(), &sync_dir) {
        Ok(report) => {
            let copies = report.copies();
            let conflicts = report.has_conflicts();
            let toast = match (copies, conflicts) {
                (0, _) => "Config already in sync".to_owned(),
                (n, false) => format!("Synced {n} config files to {folder}"),
                (n, true) => format!("Synced {n} config files to {folder} (conflicts backed up)"),
            };
            ExecOutcome::Executed {
                toast,
                hide_launcher: false,
            }
        }
        Err(err) => ExecOutcome::Failed(format!("cloud sync failed: {err}")),
    }
}

/// The text the user typed after the quicklink's name.
///
/// A quicklink is launched from its own row, so the query usually starts
/// with the quicklink title/alias it matched: typing "GitHub search: rust"
/// and pressing Enter must render `{query}` as "rust", not repeat the
/// title inside the URL. The name is matched case-insensitively at the
/// start of the trimmed query, optionally followed by a separator
/// (whitespace, `:`, `-`, `–`, `—`, `,` or `|`). Anything else keeps the
/// whole query, and a title-only query yields an empty argument.
pub(crate) fn quicklink_query_argument<'a>(
    quicklink: &ExtendedQuicklink,
    query: &'a str,
) -> &'a str {
    let trimmed = query.trim();
    let name = quicklink.name.trim();
    if name.is_empty() || trimmed.len() < name.len() || !trimmed.is_char_boundary(name.len()) {
        return trimmed;
    }
    let (head, tail) = trimmed.split_at(name.len());
    if !head.eq_ignore_ascii_case(name) {
        return trimmed;
    }
    let tail = tail.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, ':' | '-' | '\u{2013}' | '\u{2014}' | ',' | '|')
    });
    tail.trim()
}

fn execute_quicklink(quicklink: &ExtendedQuicklink, query: &str) -> ExecOutcome {
    // Real wall-clock instant so `{date}`/`{time}` templates launch with
    // today's date, not the epoch.
    let now_ms = crate::desktop_catalog::now_unix_millis();
    let context = zug_links::DeterministicContext::new(None, now_ms, "zug-launcher");
    let argument = quicklink_query_argument(quicklink, query);
    let rendered = match quicklink.render(&[argument], &[], &context) {
        Ok(url) => url,
        Err(err) => return ExecOutcome::Failed(format!("quicklink render failed: {err}")),
    };
    match zug_links::launch_url(&zug_links::PlatformRunner, &rendered, &quicklink.target()) {
        Ok(zug_links::LaunchOutcome::DryRun) => ExecOutcome::Executed {
            toast: format!("Dry run: Opened {}", quicklink.name),
            hide_launcher: true,
        },
        Ok(zug_links::LaunchOutcome::Started) => ExecOutcome::Executed {
            toast: format!("Opened {}", quicklink.name),
            hide_launcher: true,
        },
        Err(err) => ExecOutcome::Failed(format!("quicklink launch failed: {err}")),
    }
}

fn execute_win_setting(slug: &str) -> ExecOutcome {
    let Some(entry) = zug_win::settings::entry_by_id(slug) else {
        return ExecOutcome::Failed(format!("unknown Windows setting: {slug:?}"));
    };
    match zug_win::settings::open_entry(entry) {
        Ok(()) => ExecOutcome::Executed {
            toast: format!("Opened {}", entry.title),
            hide_launcher: true,
        },
        Err(err) => ExecOutcome::Failed(format!("open {} failed: {err}", entry.title)),
    }
}

// ── Self-updater (Check for Updates) ────────────────────────────────

/// What the background self-updater is doing, as the UI thread sees it.
///
/// The expensive half of a self-update is network I/O: one `releases/latest`
/// request (up to 20 s) and one asset download (up to 600 s). Both run on a
/// [`UPDATE_WORKER_NAME`] thread, so a `Check for Updates` press can never
/// freeze the launcher; the press only reads or advances this phase.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdatePhase {
    /// Nothing in flight: the next press starts a check.
    #[default]
    Idle,
    /// A worker is querying the GitHub Releases API.
    Checking,
    /// A newer, installable release is staged: the next press downloads it.
    Checked(Box<crate::update::GithubUpdateInfo>),
    /// A worker is downloading and SHA-256-verifying the staged asset.
    Downloading(Box<crate::update::GithubUpdateInfo>),
    /// The asset is downloaded and verified: the next press starts the swap
    /// helper and quits so it can replace `zug.exe` and relaunch Zug.
    Ready {
        info: Box<crate::update::GithubUpdateInfo>,
        prepared: crate::update::PreparedUpdate,
    },
    /// Informational result with nothing for the updater to install ("You're
    /// up to date", or only the velopack installer feed knows a newer build);
    /// the message is the toast to report.
    Notice(String),
    /// The last attempt failed; the message is the toast to report.
    Failed(String),
}

impl UpdatePhase {
    /// Whether a worker thread is currently running for this phase.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading(_))
    }

    /// The staged or in-flight release, if any.
    pub fn info(&self) -> Option<&crate::update::GithubUpdateInfo> {
        match self {
            Self::Checked(info) | Self::Downloading(info) => Some(info.as_ref()),
            Self::Ready { info, .. } => Some(info.as_ref()),
            Self::Idle | Self::Checking | Self::Notice(_) | Self::Failed(_) => None,
        }
    }

    /// The message a finished worker queues for the user, if any.
    fn notification(&self) -> Option<Result<String, String>> {
        match self {
            Self::Checked(info) => Some(Ok(format!(
                "Zug {} is ready — run Check for Updates again to download it",
                info.latest_version
            ))),
            Self::Ready { info, .. } => Some(Ok(format!(
                "Zug {} downloaded and verified — run Check for Updates again to restart into it",
                info.latest_version
            ))),
            Self::Notice(message) => Some(Ok(message.clone())),
            Self::Failed(error) => Some(Err(format!("update failed: {error}"))),
            Self::Idle | Self::Checking | Self::Downloading(_) => None,
        }
    }
}

/// Shared, lock-guarded status of the background self-updater.
///
/// One instance lives on the [`DesktopExecContext`], so a worker can publish
/// progress while the GPUI thread reads it. Every lock recovers from poisoning
/// (`.unwrap_or_else(|err| err.into_inner())`): a worker that panicked while
/// holding it must not take the launcher's update path down with it.
#[derive(Debug, Default)]
pub struct Updater {
    phase: Mutex<UpdatePhase>,
}

impl Updater {
    /// An idle updater (nothing checked, nothing staged).
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, UpdatePhase> {
        self.phase.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// The current phase (cloned: it carries at most a release and a path).
    pub fn phase(&self) -> UpdatePhase {
        self.lock().clone()
    }

    /// Publishes `phase` for the UI thread and any reader.
    pub fn set(&self, phase: UpdatePhase) {
        *self.lock() = phase;
    }

    /// Back to idle, so the next press starts a fresh check.
    pub fn clear(&self) {
        self.set(UpdatePhase::Idle);
    }

    /// Stages `info` as the release to download.
    pub fn stage(&self, info: crate::update::GithubUpdateInfo) {
        self.set(UpdatePhase::Checked(Box::new(info)));
    }

    /// The staged / in-flight release, if any.
    pub fn pending(&self) -> Option<crate::update::GithubUpdateInfo> {
        self.phase().info().cloned()
    }

    /// A one-line description of the current phase (footer / diagnostics).
    pub fn status_line(&self) -> String {
        match self.phase() {
            UpdatePhase::Idle => "updates: idle".to_owned(),
            UpdatePhase::Checking => "updates: checking".to_owned(),
            UpdatePhase::Checked(info) => format!("updates: {} ready", info.latest_version),
            UpdatePhase::Downloading(info) => {
                format!("updates: downloading {}", info.latest_version)
            }
            UpdatePhase::Ready { info, .. } => {
                format!("updates: {} ready to restart", info.latest_version)
            }
            UpdatePhase::Notice(message) => format!("updates: {message}"),
            UpdatePhase::Failed(error) => format!("updates: {error}"),
        }
    }

    /// Claims the check slot: the release is `Checking` for this caller, or
    /// `false` when another worker already owns it.
    fn begin_check(&self) -> bool {
        let mut phase = self.lock();
        if matches!(*phase, UpdatePhase::Idle) {
            *phase = UpdatePhase::Checking;
            true
        } else {
            false
        }
    }

    /// Claims the download slot for the staged release.
    fn begin_download(&self) -> Option<crate::update::GithubUpdateInfo> {
        let mut phase = self.lock();
        match &*phase {
            UpdatePhase::Checked(info) => {
                let info = info.clone();
                *phase = UpdatePhase::Downloading(info.clone());
                Some(*info)
            }
            _ => None,
        }
    }
}

/// Thread name of the worker that runs the network half of an update.
const UPDATE_WORKER_NAME: &str = "zug-update";

/// Queues a worker-thread result on the channel the shell drains every frame.
fn publish_update_notice(
    notifications: &Mutex<Vec<Result<String, String>>>,
    result: Result<String, String>,
) {
    notifications
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .push(result);
}

/// Runs `work` on a [`UPDATE_WORKER_NAME`] thread and publishes the phase it
/// produced.
///
/// A thread that cannot be spawned leaves `Failed`, so the next press reports
/// why instead of the row sitting in `Checking` forever.
fn spawn_update_worker<F>(
    updater: Arc<Updater>,
    notifications: Arc<Mutex<Vec<Result<String, String>>>>,
    work: F,
) -> bool
where
    F: FnOnce() -> UpdatePhase + Send + 'static,
{
    let spawned = std::thread::Builder::new()
        .name(UPDATE_WORKER_NAME.to_owned())
        .spawn({
            let updater = Arc::clone(&updater);
            move || {
                let phase = work();
                if let Some(result) = phase.notification() {
                    publish_update_notice(&notifications, result);
                }
                updater.set(phase);
            }
        });
    match spawned {
        Ok(_handle) => true,
        Err(err) => {
            updater.set(UpdatePhase::Failed(format!(
                "update worker failed to start: {err}"
            )));
            false
        }
    }
}

/// The check half of the updater (worker thread, or inline in dry-run).
fn update_check_phase() -> UpdatePhase {
    match crate::update::check_github_release() {
        Ok(info) if info.installable() => UpdatePhase::Checked(Box::new(info)),
        Ok(_) => UpdatePhase::Notice("You're up to date".to_owned()),
        Err(error) => update_velopack_fallback(error),
    }
}

/// The pre-async fallback, kept: when the GitHub API is unreachable (offline,
/// rate limited, no release published yet) the velopack installer feed is still
/// asked, so an install published only to that feed reports something useful.
fn update_velopack_fallback(github_error: String) -> UpdatePhase {
    use crate::update::{UpdateManager, UpdatePolicy, UpdateState, VelopackTransport};

    // The slug comes from `crate::update` (one source of truth); the explicit
    // override only exists for a fork with a differently named feed repo.
    let repo_url = std::env::var("ZUG_UPDATE_REPO_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(crate::update::repo_url);
    let mut manager = UpdateManager::default();
    // Every live velopack call stays dry-run gated inside the transport, so
    // lab/tests never touch the network from here.
    let mut transport = VelopackTransport::new(repo_url, UpdatePolicy::default());
    manager.check(&mut transport);
    if matches!(manager.state, UpdateState::Available) {
        UpdatePhase::Notice("Update available — Restart to update".to_owned())
    } else {
        UpdatePhase::Failed(github_error)
    }
}

/// A status toast that keeps the launcher open: the user is watching the
/// update progress, so hiding the window would hide the answer.
fn update_toast(message: impl Into<String>) -> ExecOutcome {
    ExecOutcome::Executed {
        toast: message.into(),
        hide_launcher: false,
    }
}

/// The "nothing staged" answer for an apply press before any check.
fn no_pending_update() -> ExecOutcome {
    update_toast("No update staged — run Check for Updates first")
}

/// `Check for Updates`: advance the async updater by one step.
///
/// 1. idle → start the release check (background in a live run);
/// 2. a staged release → download it and verify its SHA-256 (background);
/// 3. a verified asset → start the hidden swap helper and quit so it can
///    replace `zug.exe` and relaunch Zug;
/// 4. anything else → report the phase, so a press always answers.
///
/// Dry-run/lab performs no I/O, so the same steps run inline and a press
/// reports its final answer immediately (deterministic for lab and tests).
fn execute_check_updates(ctx: &mut DesktopExecContext) -> ExecOutcome {
    let updater = Arc::clone(&ctx.updater);
    let inline = zug_platform::dry_run_enabled();
    match updater.phase() {
        UpdatePhase::Idle => {
            if inline {
                let phase = update_check_phase();
                updater.set(phase.clone());
                return report_check_phase(ctx, phase);
            }
            if !updater.begin_check() {
                return update_toast("Checking for updates…");
            }
            spawn_update_worker(
                Arc::clone(&updater),
                Arc::clone(&ctx.paste_results),
                update_check_phase,
            );
            update_toast("Checking for updates…")
        }
        UpdatePhase::Checking => update_toast("Checking for updates…"),
        UpdatePhase::Checked(_) => start_update_download(ctx, DownloadFailure::Forget),
        UpdatePhase::Downloading(info) => {
            update_toast(format!("Downloading Zug {}…", info.latest_version))
        }
        UpdatePhase::Ready { info, prepared } => install_prepared_update(ctx, &info, &prepared),
        UpdatePhase::Notice(message) => {
            updater.clear();
            update_toast(message)
        }
        UpdatePhase::Failed(error) => {
            updater.clear();
            ExecOutcome::Failed(format!("update failed: {error}"))
        }
    }
}

/// Reports the phase a release check produced.
fn report_check_phase(ctx: &mut DesktopExecContext, phase: UpdatePhase) -> ExecOutcome {
    match phase {
        UpdatePhase::Checked(info) => {
            // Stays staged: the download is the next press (a silent 600 s
            // download behind one key press is not something to hide).
            ctx.updater.set(UpdatePhase::Checked(info.clone()));
            update_toast(format!(
                "Zug {} is ready — press Check for Updates again to download it",
                info.latest_version
            ))
        }
        UpdatePhase::Ready { info, prepared } => install_prepared_update(ctx, &info, &prepared),
        UpdatePhase::Notice(message) => {
            ctx.updater.clear();
            update_toast(message)
        }
        UpdatePhase::Failed(error) => {
            ctx.updater.clear();
            ExecOutcome::Failed(format!("update failed: {error}"))
        }
        UpdatePhase::Idle | UpdatePhase::Checking | UpdatePhase::Downloading(_) => {
            update_toast("Checking for updates…")
        }
    }
}

/// How a failed download is reported.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DownloadFailure {
    /// A `check-updates` press: report the failure and forget the stage, so the
    /// next press re-checks (the release may have been replaced).
    Forget,
    /// An apply press: keep the release staged so a retry does not need
    /// another check.
    KeepStaged,
}

/// Starts (or, inline, performs) the download + SHA-256 verification of the
/// staged release.
fn start_update_download(ctx: &mut DesktopExecContext, on_failure: DownloadFailure) -> ExecOutcome {
    let updater = Arc::clone(&ctx.updater);
    let Some(info) = updater.begin_download() else {
        return no_pending_update();
    };
    if !zug_platform::dry_run_enabled() {
        let version = info.latest_version.clone();
        spawn_update_worker(
            Arc::clone(&updater),
            Arc::clone(&ctx.paste_results),
            move || match crate::update::prepare_update(&info) {
                Ok(prepared) => UpdatePhase::Ready {
                    info: Box::new(info),
                    prepared,
                },
                Err(error) => UpdatePhase::Failed(error),
            },
        );
        return update_toast(format!("Downloading Zug {version}…"));
    }
    // Dry-run/lab: nothing is downloaded, so finish the step in this press.
    match crate::update::prepare_update(&info) {
        Ok(prepared) => install_prepared_update(ctx, &info, &prepared),
        Err(error) => {
            match on_failure {
                DownloadFailure::Forget => ctx.updater.clear(),
                DownloadFailure::KeepStaged => ctx.updater.stage(info),
            }
            ExecOutcome::Failed(format!("update install failed: {error}"))
        }
    }
}

/// Installs a downloaded, verified asset: starts the hidden swap helper and
/// quits so it can replace `zug.exe` and relaunch Zug.
///
/// A helper that cannot start keeps the verified asset staged, so a retry does
/// not download it again.
fn install_prepared_update(
    ctx: &mut DesktopExecContext,
    info: &crate::update::GithubUpdateInfo,
    prepared: &crate::update::PreparedUpdate,
) -> ExecOutcome {
    match crate::update::launch_update_helper(prepared) {
        Ok(()) => {
            tracing::info!(
                "zug: update {} verified (checksum_verified={}); swap helper started, quitting",
                info.latest_version,
                prepared.checksum_verified
            );
            ctx.updater.clear();
            ExecOutcome::Quit
        }
        Err(error) => {
            ctx.updater.set(UpdatePhase::Ready {
                info: Box::new(info.clone()),
                prepared: prepared.clone(),
            });
            ExecOutcome::Failed(format!("update install failed: {error}"))
        }
    }
}

/// Installs the release the last `check-updates` staged ("press Enter to
/// install").
///
/// On success the helper process owns the in-place swap, so the outcome is
/// [`ExecOutcome::Quit`]: Zug exits cleanly and the helper replaces `zug.exe`
/// and relaunches it. The download itself still runs on a worker thread in a
/// live run, so this entry point never blocks the key handler either.
pub fn execute_apply_pending_update(ctx: &mut DesktopExecContext) -> ExecOutcome {
    match ctx.updater.phase() {
        UpdatePhase::Ready { info, prepared } => install_prepared_update(ctx, &info, &prepared),
        UpdatePhase::Checked(_) => start_update_download(ctx, DownloadFailure::KeepStaged),
        UpdatePhase::Downloading(info) => {
            update_toast(format!("Downloading Zug {}…", info.latest_version))
        }
        UpdatePhase::Idle
        | UpdatePhase::Checking
        | UpdatePhase::Notice(_)
        | UpdatePhase::Failed(_) => no_pending_update(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_catalog::{builtin_items, DesktopCatalog};

    fn test_catalog() -> Arc<DesktopCatalog> {
        let app = App {
            title: "Notepad".to_owned(),
            target: Some(r"C:\Windows\notepad.exe".to_owned()),
            aumid: None,
            launch_args: Vec::new(),
        };
        let github = zug_links::preset_quicklinks()
            .into_iter()
            .find(|q| q.name == "GitHub search")
            .expect("GitHub preset");
        Arc::new(DesktopCatalog::assemble(
            vec![app],
            vec![
                SystemCommand::VolumeUp,
                SystemCommand::Restart,
                SystemCommand::LockScreen,
            ],
            zug_wm::all_wm_commands()
                .into_iter()
                .filter(|cmd| cmd.id == "window-left-half")
                .collect(),
            vec![github],
            builtin_items(),
            vec![],
        ))
    }

    fn test_ctx(catalog: Arc<DesktopCatalog>) -> DesktopExecContext {
        DesktopExecContext::new(catalog).with_clipboard_sink(Arc::new(Mutex::new(Vec::new())))
    }

    /// AI-02/AI-03/WINT: every newer built-in routes to its sub-view, and
    /// the id is a real catalog row so `Enter` can reach it.
    #[test]
    fn feature_builtins_open_their_sub_views() {
        let mut ctx = test_ctx(test_catalog());
        for (id, view) in [
            ("ai-chat", ActiveSubView::AiChat),
            ("ai-commands", ActiveSubView::AiCommands),
            ("translator", ActiveSubView::Translator),
            ("calendar", ActiveSubView::Calendar),
            ("focus-session", ActiveSubView::FocusSession),
            ("dictation", ActiveSubView::Dictation),
            ("browser-search", ActiveSubView::Browser),
            ("games-launcher", ActiveSubView::Games),
            ("screenshots-search", ActiveSubView::Screenshots),
        ] {
            assert!(
                ctx.catalog.items().iter().any(|item| item.id == id),
                "{id} must be a catalog row"
            );
            assert_eq!(
                execute_desktop_row(id, "", &mut ctx),
                ExecOutcome::OpenSubView(view),
                "{id} must open its sub-view"
            );
        }
    }

    /// EXT-01: `ext:` / `script:` ids route through the extension host; an
    /// unmounted host reports why instead of dead-ending.
    #[test]
    fn extension_rows_route_through_the_host() {
        let mut ctx = test_ctx(test_catalog());
        assert_eq!(
            execute_desktop_row("ext:gh-prs:open-issues", "", &mut ctx),
            ExecOutcome::Failed(format!(
                "extensions are not mounted in {} mode: \"ext:gh-prs:open-issues\"",
                mode_label()
            ))
        );
        // An empty host knows no such row, so the mounted host says so.
        let host =
            crate::ext_runtime::ExtensionsHost::new(crate::ext_runtime::ExtensionsCatalog::empty());
        let mut ctx = test_ctx(test_catalog()).with_extensions(Arc::new(host));
        assert_eq!(
            execute_desktop_row("script:no-such-script", "", &mut ctx),
            ExecOutcome::Failed("unknown extension row: \"script:no-such-script\"".to_owned())
        );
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

    fn dry_run_log() -> Vec<zug_platform::SideEffect> {
        zug_platform::log().entries()
    }

    #[test]
    fn copy_evidence_never_carries_text_or_label() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let ctx = test_ctx(test_catalog());
        // The label is user content too (a note title, a snippet name,
        // or the clipboard glyph itself): none of it may reach the log.
        let outcome = copy_text_to_clipboard("canary clipboard secret", "canary label", &ctx);
        assert!(
            matches!(outcome, ExecOutcome::Executed { .. }),
            "{outcome:?}"
        );
        let entries = dry_run_log();
        let write = entries
            .iter()
            .find(|entry| entry.api == "SetClipboardText")
            .expect("copy intent recorded");
        assert!(write.detail.contains("chars=23"), "{}", write.detail);
        assert!(!write.detail.contains("canary"), "{}", write.detail);
        restore_dry_run(prior);
    }

    #[test]
    fn calculator_copies_to_sink_and_records_dry_run_intent() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        let outcome = execute_desktop_row("__zug_calculator", "2+2", &mut ctx);
        assert_eq!(
            outcome,
            ExecOutcome::Executed {
                toast: "Copied: 4".to_owned(),
                hide_launcher: false,
            }
        );
        let sink = ctx
            .clipboard_sink
            .as_ref()
            .expect("sink")
            .lock()
            .expect("sink");
        assert_eq!(*sink, vec!["4".to_owned()]);
        assert!(dry_run_log()
            .iter()
            .any(|e| e.api == "clipboard-write" && e.detail.contains("chars=1")));
        assert!(
            dry_run_log()
                .iter()
                .filter(|e| e.api == "clipboard-write")
                .all(|e| !e.detail.contains("text=")),
            "copied text must never reach the evidence log: {:?}",
            dry_run_log()
        );
        restore_dry_run(prior);
    }

    #[test]
    fn calculator_empty_and_unknown_queries_fail_cleanly() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        assert!(matches!(
            execute_desktop_row("__zug_calculator", "   ", &mut ctx),
            ExecOutcome::Failed(_)
        ));
        assert!(matches!(
            execute_desktop_row("no-such-row", "x", &mut ctx),
            ExecOutcome::Failed(msg) if msg.contains("no-such-row")
        ));
        assert!(matches!(
            execute_desktop_row("settings:no-such-page", "", &mut ctx),
            ExecOutcome::Failed(_)
        ));
        restore_dry_run(prior);
    }

    #[test]
    fn system_immediate_runs_and_armed_needs_second_enter() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        // Volume stays open for repeat adjustments.
        let volume = execute_desktop_row("volume-up", "", &mut ctx);
        assert_eq!(
            volume,
            ExecOutcome::Executed {
                toast: "Dry run: Raise Volume".to_owned(),
                hide_launcher: false,
            }
        );
        assert!(dry_run_log().iter().any(|e| e.api == "IAudioEndpointVolume"
            || e.api == "SetWindowPos"
            || !e.api.is_empty()));
        // Restart arms first (no dispatch), then executes on second Enter.
        let armed = execute_desktop_row("restart", "", &mut ctx);
        assert_eq!(
            armed,
            ExecOutcome::NeedsConfirm {
                toast: "Press Enter again to Restart · Esc to cancel".to_owned(),
            }
        );
        let fired = execute_desktop_row("restart", "", &mut ctx);
        assert_eq!(
            fired,
            ExecOutcome::Executed {
                toast: "Dry run: Restart".to_owned(),
                hide_launcher: true,
            }
        );
        restore_dry_run(prior);
    }

    #[test]
    fn window_command_applies_over_fixtures_in_dry_run() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        let outcome = execute_desktop_row("window-left-half", "", &mut ctx);
        assert_eq!(
            outcome,
            ExecOutcome::Executed {
                toast: "Dry run: Move Window to Left Half".to_owned(),
                hide_launcher: true,
            }
        );
        assert!(dry_run_log().iter().any(|e| e.api == "SetWindowPos"));
        restore_dry_run(prior);
    }

    #[test]
    fn app_launch_records_intent_without_launching() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let catalog = test_catalog();
        let app_id = catalog
            .app_by_id(r"C:\Windows\notepad.exe")
            .map(|_| r"C:\Windows\notepad.exe".to_owned())
            .expect("app id");
        let mut ctx = test_ctx(catalog);
        let outcome = execute_desktop_row(&app_id, "", &mut ctx);
        match outcome {
            ExecOutcome::Executed {
                toast,
                hide_launcher: true,
            } => {
                assert!(toast.contains("Notepad"), "{toast}");
            }
            other => panic!("expected Executed, got {other:?}"),
        }
        assert!(dry_run_log()
            .iter()
            .any(|e| e.api == "ShellExecuteExW" && e.detail.contains("notepad.exe")));
        restore_dry_run(prior);
    }

    #[test]
    fn quicklink_renders_the_query_and_records_launch() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        let outcome = execute_desktop_row("quicklink:github-search", "zugeben launcher", &mut ctx);
        assert_eq!(
            outcome,
            ExecOutcome::Executed {
                toast: "Dry run: Opened GitHub search".to_owned(),
                hide_launcher: true,
            }
        );
        let entries = dry_run_log();
        let entry = entries
            .iter()
            .find(|e| e.api == "ShellExecuteW")
            .expect("launch intent");
        assert!(
            entry
                .detail
                .contains("https://github.com/search?q=zugeben%20launcher"),
            "{}",
            entry.detail
        );
        restore_dry_run(prior);
    }

    #[test]
    fn shell_built_ins_route_to_settings_game_mode_updates_and_quit() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        assert_eq!(
            execute_desktop_row("open-settings", "", &mut ctx),
            ExecOutcome::OpenSettings(None)
        );
        assert_eq!(
            execute_desktop_row("settings:general", "", &mut ctx),
            ExecOutcome::OpenSettings(Some(SettingsPage::General))
        );
        assert_eq!(
            execute_desktop_row("settings:about", "", &mut ctx),
            ExecOutcome::OpenSettings(Some(SettingsPage::About))
        );
        assert!(!ctx.game_mode_paused);
        let on = execute_desktop_row("toggle-game-mode", "", &mut ctx);
        assert!(ctx.game_mode_paused);
        assert_eq!(
            on,
            ExecOutcome::Executed {
                toast: "Game Mode on — hotkeys paused".to_owned(),
                hide_launcher: false,
            }
        );
        let off = execute_desktop_row("toggle-game-mode", "", &mut ctx);
        assert!(!ctx.game_mode_paused);
        assert_eq!(
            off,
            ExecOutcome::Executed {
                toast: "Game Mode off".to_owned(),
                hide_launcher: false,
            }
        );
        assert_eq!(
            execute_desktop_row("check-updates", "", &mut ctx),
            ExecOutcome::Executed {
                toast: "You're up to date".to_owned(),
                hide_launcher: false,
            }
        );
        assert_eq!(
            execute_desktop_row("quit-zug", "", &mut ctx),
            ExecOutcome::Quit
        );
        // DESK-04B: clipboard-history / search-files open sub-views;
        // quick-ai keeps its info toast (no selection to send).
        assert_eq!(
            execute_desktop_row("clipboard-history", "", &mut ctx),
            ExecOutcome::OpenClipboardHistory
        );
        assert_eq!(
            execute_desktop_row("search-files", "", &mut ctx),
            ExecOutcome::OpenFileSearch
        );
        assert_eq!(
            execute_desktop_row("quick-ai", "", &mut ctx),
            ExecOutcome::OpenQuickAi
        );
        // DESK-04B: hook toggles without a controller report dry-run
        // toasts and install nothing.
        for id in [
            "toggle-start-menu",
            "toggle-winv",
            "toggle-hyper-key",
            "toggle-snippets",
        ] {
            match execute_desktop_row(id, "", &mut ctx) {
                ExecOutcome::Executed {
                    hide_launcher: false,
                    toast,
                } => assert!(toast.contains("dry run"), "{id}: {toast}"),
                other => panic!("{id}: expected dry-run toggle toast, got {other:?}"),
            }
        }
        assert!(
            zug_platform::log()
                .entries()
                .iter()
                .all(|entry| entry.api != "SetWindowsHookExW"),
            "toggles without a controller must not install a hook"
        );
        restore_dry_run(prior);
    }

    #[test]
    fn unknown_ids_never_touch_the_host() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        assert!(matches!(
            execute_desktop_row("definitely-unknown", "hdr", &mut ctx),
            ExecOutcome::Failed(_)
        ));
        assert!(zug_platform::log().entries().is_empty());
        restore_dry_run(prior);
    }

    /// A staged GitHub release, the way `check-updates` would store one.
    fn staged_github_update() -> crate::update::GithubUpdateInfo {
        crate::update::GithubUpdateInfo {
            download_url: Some(
                "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/Zug-Setup-v0.2.0-win64.exe"
                    .to_owned(),
            ),
            asset_name: Some("Zug-Setup-v0.2.0-win64.exe".to_owned()),
            latest_version: "v0.2.0".to_owned(),
            update_available: true,
            ..crate::update::GithubUpdateInfo::dry_run_current()
        }
    }

    #[test]
    fn check_updates_checks_then_installs_the_staged_release_and_quits() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());

        // First press: the GitHub check runs dry (no request), nothing staged.
        assert_eq!(
            execute_desktop_row("check-updates", "", &mut ctx),
            ExecOutcome::Executed {
                toast: "You're up to date".to_owned(),
                hide_launcher: false,
            }
        );
        assert!(ctx.updater.pending().is_none());
        assert_eq!(
            ctx.updater.phase(),
            UpdatePhase::Idle,
            "a notice is not a stage"
        );
        assert!(dry_run_log().iter().any(|entry| entry.api == "HttpGet"));

        // Second press with a staged release: download (dry) and quit for the swap.
        ctx.updater.stage(staged_github_update());
        assert_eq!(
            execute_desktop_row("check-updates", "", &mut ctx),
            ExecOutcome::Quit
        );
        assert!(
            ctx.updater.pending().is_none(),
            "applied update must be cleared"
        );
        let downloads: Vec<String> = dry_run_log()
            .iter()
            .filter(|entry| entry.api == "HttpDownload")
            .map(|entry| entry.detail.clone())
            .collect();
        assert_eq!(downloads.len(), 1, "{downloads:?}");
        assert!(downloads[0].contains("Zug-Setup-v0.2.0-win64.exe"));
        assert!(downloads[0].contains("dry-run: nothing downloaded"));

        // Nothing staged: the apply entry point reports it instead of quitting.
        match execute_apply_pending_update(&mut ctx) {
            ExecOutcome::Executed {
                toast,
                hide_launcher: false,
            } => assert!(toast.contains("No update staged"), "{toast}"),
            other => panic!("expected staged-update hint, got {other:?}"),
        }

        // A failed install keeps the release staged for a retry.
        ctx.updater.stage(crate::update::GithubUpdateInfo {
            asset_name: Some("../../evil.exe".to_owned()),
            ..staged_github_update()
        });
        match execute_apply_pending_update(&mut ctx) {
            ExecOutcome::Failed(err) => {
                assert!(err.contains("install failed"), "{err}");
                assert!(err.contains("invalid update asset name"), "{err}");
            }
            other => panic!("expected a failed install, got {other:?}"),
        }
        assert!(
            ctx.updater.pending().is_some(),
            "retry must not require a re-check"
        );
        restore_dry_run(prior);
    }

    /// Every press answers, an in-flight worker is never doubled, and a
    /// finished phase reports itself instead of silently doing nothing.
    #[test]
    fn update_presses_never_block_and_always_report_the_phase() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());

        // A check already running on its worker: report it, start nothing.
        ctx.updater.set(UpdatePhase::Checking);
        assert_eq!(
            execute_desktop_row("check-updates", "", &mut ctx),
            ExecOutcome::Executed {
                toast: "Checking for updates…".to_owned(),
                hide_launcher: false,
            }
        );
        assert_eq!(ctx.updater.phase(), UpdatePhase::Checking);
        assert!(
            dry_run_log().is_empty(),
            "an in-flight check must not start another request"
        );

        // A download already running: report the version, start nothing.
        ctx.updater.stage(staged_github_update());
        assert!(ctx.updater.begin_download().is_some());
        assert_eq!(
            execute_desktop_row("check-updates", "", &mut ctx),
            ExecOutcome::Executed {
                toast: "Downloading Zug v0.2.0…".to_owned(),
                hide_launcher: false,
            }
        );
        assert!(
            dry_run_log().is_empty(),
            "an in-flight download must not start another one"
        );
        assert!(ctx.updater.phase().is_busy());

        // A failure is reported once and clears the stage so the next press
        // can retry from scratch.
        ctx.updater
            .set(UpdatePhase::Failed("network unreachable".to_owned()));
        match execute_desktop_row("check-updates", "", &mut ctx) {
            ExecOutcome::Failed(message) => {
                assert!(message.contains("network unreachable"), "{message}")
            }
            other => panic!("expected a failed check, got {other:?}"),
        }
        assert_eq!(ctx.updater.phase(), UpdatePhase::Idle);

        // A soft result (up to date / velopack-only) toasts and clears.
        ctx.updater
            .set(UpdatePhase::Notice("You're up to date".to_owned()));
        assert_eq!(
            execute_desktop_row("check-updates", "", &mut ctx),
            ExecOutcome::Executed {
                toast: "You're up to date".to_owned(),
                hide_launcher: false,
            }
        );
        assert_eq!(ctx.updater.phase(), UpdatePhase::Idle);
        assert_eq!(ctx.updater.status_line(), "updates: idle");
        restore_dry_run(prior);
    }

    /// A verified asset installs without downloading it a second time, and the
    /// press that starts the swap helper quits so it can replace `zug.exe`.
    #[test]
    fn update_ready_press_installs_without_downloading_again() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        let staged = staged_github_update();
        // What a finished download worker stages (dry-run: no file written).
        let prepared = crate::update::prepare_update(&staged).expect("prepared asset");
        ctx.updater.set(UpdatePhase::Ready {
            info: Box::new(staged),
            prepared,
        });
        zug_platform::log().clear();

        assert_eq!(
            execute_desktop_row("check-updates", "", &mut ctx),
            ExecOutcome::Quit
        );
        let log = dry_run_log();
        assert!(
            !log.iter().any(|entry| entry.api == "HttpDownload"),
            "a verified asset must not be downloaded again: {log:?}"
        );
        assert_eq!(
            log.iter()
                .filter(|entry| entry.api == "UpdateInstall")
                .count(),
            1,
            "{log:?}"
        );
        assert_eq!(ctx.updater.phase(), UpdatePhase::Idle);
        restore_dry_run(prior);
    }

    /// A finished worker's phase is what the user reads in the toast channel.
    #[test]
    fn update_phase_notifications_are_user_facing() {
        let staged = staged_github_update();
        let checked = UpdatePhase::Checked(Box::new(staged.clone()));
        match checked.notification() {
            Some(Ok(message)) => {
                assert!(message.contains("v0.2.0"), "{message}");
                assert!(message.contains("Check for Updates"), "{message}");
            }
            other => panic!("expected a staged notification, got {other:?}"),
        }
        let prepared = crate::update::PreparedUpdate {
            path: std::path::PathBuf::from(r"C:\Temp\zug-updates\Zug-Setup-v0.2.0-win64.exe"),
            kind: crate::update::WindowsAssetKind::Installer,
            sha256: Some("a".repeat(64)),
            checksum_verified: true,
            dry_run: true,
        };
        let ready = UpdatePhase::Ready {
            info: Box::new(staged),
            prepared,
        };
        match ready.notification() {
            Some(Ok(message)) => {
                assert!(message.contains("verified"), "{message}");
                assert!(message.contains("restart"), "{message}");
            }
            other => panic!("expected a ready notification, got {other:?}"),
        }
        match UpdatePhase::Failed("boom".to_owned()).notification() {
            Some(Err(message)) => assert!(message.contains("boom"), "{message}"),
            other => panic!("expected a failure notification, got {other:?}"),
        }
        assert!(UpdatePhase::Idle.notification().is_none());
        assert!(UpdatePhase::Checking.notification().is_none());
        assert!(UpdatePhase::Downloading(Box::new(staged_github_update()))
            .notification()
            .is_none());
        assert!(!UpdatePhase::Idle.is_busy());
        assert!(UpdatePhase::Checking.is_busy());
    }

    /// A worker that panicked while holding a lock must not take the launcher's
    /// update path (or the async toast channel) down with it.
    #[test]
    fn poisoned_exec_locks_are_recovered() {
        let ctx = test_ctx(test_catalog());
        let updater = Arc::clone(&ctx.updater);
        let _ = std::thread::spawn(move || {
            let _guard = updater.lock();
            panic!("worker blew up while holding the update lock");
        })
        .join();
        assert_eq!(
            ctx.updater.phase(),
            UpdatePhase::Idle,
            "a poisoned update lock must still be readable"
        );
        ctx.updater.stage(staged_github_update());
        assert!(ctx.updater.pending().is_some());
        assert!(ctx.updater.status_line().contains("v0.2.0"));

        let channel = Arc::clone(&ctx.paste_results);
        let _ = std::thread::spawn(move || {
            let _guard = channel.lock().expect("channel lock");
            panic!("worker blew up while holding the toast channel");
        })
        .join();
        ctx.notify(Ok("Zug v0.2.0 downloaded".to_owned()));
        let queued = ctx
            .paste_results
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        assert_eq!(queued.len(), 1, "{queued:?}");
    }

    /// `Open with Notepad` goes through `ShellExecuteW` (no console window) and
    /// passes the path as one quoted parameter.
    #[test]
    fn open_file_with_uses_shell_execute_and_quotes_the_path() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let path = r"C:\Users\dev\My Documents\invoice.pdf";
        assert_eq!(
            open_file_with(path, "notepad.exe"),
            ExecOutcome::Executed {
                toast: "Dry run: Opened invoice.pdf with notepad.exe".to_owned(),
                hide_launcher: true,
            }
        );
        let entries = dry_run_log();
        let launches: Vec<&zug_platform::SideEffect> = entries
            .iter()
            .filter(|entry| entry.api == "ShellExecuteW")
            .collect();
        assert_eq!(launches.len(), 1, "one launch, one intent: {entries:?}");
        // `ShellExecuteW(NULL, "open", <program>, "\"<path>\"", NULL, SW_SHOWNORMAL)`:
        // going through the platform wrapper (not `CreateProcess` on the program)
        // is what keeps a console program from flashing a window, and the path
        // stays one quoted parameter so a space in a folder name is preserved.
        assert_eq!(
            launches[0].detail,
            format!(
                "hwnd=NULL operation=open file={:?} parameters={:?} directory=NULL show=SW_SHOWNORMAL",
                "notepad.exe",
                format!("\"{path}\"")
            )
        );
        restore_dry_run(prior);
    }

    fn text_item(text: &str) -> zug_clip::item::ClipboardItem {
        let blob = zug_clip::item::FormatBlob::new(
            zug_clip::item::FORMAT_UNICODE_TEXT,
            text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        );
        zug_clip::item::build_item(vec![blob], "Notepad", 1_000).expect("item")
    }

    #[test]
    fn paste_plan_requires_a_real_target_window() {
        assert_eq!(plan_clipboard_paste(None), PastePlan::CopyOnly);
        assert_eq!(plan_clipboard_paste(Some(0)), PastePlan::CopyOnly);
        assert_eq!(plan_clipboard_paste(Some(-1)), PastePlan::CopyOnly);
        assert_eq!(
            plan_clipboard_paste(Some(0x1234)),
            PastePlan::PasteInto(0x1234)
        );
        // The chord is injected only into the window that actually has
        // focus.
        assert!(!paste_target_focused(0, Some(0)));
        assert!(!paste_target_focused(0x1234, None));
        assert!(!paste_target_focused(0x1234, Some(0x999)));
        assert!(paste_target_focused(0x1234, Some(0x1234)));
    }

    #[test]
    fn clipboard_paste_without_a_target_copies_and_never_injects_input() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let item = text_item("hdr calibration notes");
        for target in [None, Some(0), Some(-1)] {
            assert_eq!(
                paste_clipboard_item(&item, target, PasteDeps::new()),
                ExecOutcome::Executed {
                    toast: "Copied (no target window)".to_owned(),
                    hide_launcher: true,
                },
                "target {target:?}"
            );
        }
        let entries = dry_run_log();
        assert!(
            entries
                .iter()
                .any(|entry| entry.api == "SetClipboardData"
                    && entry.detail.contains("copy_only=true")),
            "the item is copied instead: {entries:?}"
        );
        assert!(
            entries.iter().all(|entry| entry.api != "SendInput"),
            "no blind Ctrl+V without a target: {entries:?}"
        );
        assert!(
            entries
                .iter()
                .all(|entry| entry.api != "SetForegroundWindow"),
            "nothing to focus for a copy-only paste: {entries:?}"
        );
        restore_dry_run(prior);
    }

    #[test]
    fn focus_shift_after_the_clipboard_write_skips_the_injection() {
        // Live: the target lost focus between the write and the chord.
        assert_eq!(
            pre_inject_gate(false, 0x1234, || Some(0x999)),
            InjectGate::FocusShifted
        );
        assert_eq!(
            pre_inject_gate(false, 0x1234, || None),
            InjectGate::FocusShifted
        );
        // Still focused: the chord goes in.
        assert_eq!(
            pre_inject_gate(false, 0x1234, || Some(0x1234)),
            InjectGate::Inject
        );
        // Dry-run never probes the foreground window and always records
        // the intent.
        let mut probed = false;
        assert_eq!(
            pre_inject_gate(true, 0x1234, || {
                probed = true;
                Some(0x999)
            }),
            InjectGate::Inject
        );
        assert!(!probed, "dry-run must not query the host foreground");
        assert_eq!(FOCUS_SHIFTED_TOAST, "Copied (focus shifted before paste)");
    }

    #[test]
    fn injection_error_restores_the_clipboard_and_reports_the_error() {
        use std::cell::Cell;
        let restored = Cell::new(false);
        let settled = Cell::new(false);
        let result = finish_paste(
            || Err("access denied (UIPI)".to_owned()),
            || settled.set(true),
            || {
                restored.set(true);
                Ok(())
            },
        );
        assert_eq!(
            result,
            Err("paste injection failed: access denied (UIPI)".to_owned())
        );
        assert!(restored.get(), "the previous clipboard comes back");
        assert!(!settled.get(), "nothing was injected, so no settle wait");

        // A failed restore must not mask the injection error.
        let result = finish_paste(
            || Err("blocked".to_owned()),
            || {},
            || Err("restore failed".to_owned()),
        );
        assert_eq!(result, Err("paste injection failed: blocked".to_owned()));
    }

    #[test]
    fn a_newer_clipboard_is_never_overwritten_by_the_paste_restore() {
        // Dry-run never touches the host: the restore intent is recorded.
        assert_eq!(
            clipboard_restore_gate(true, Some(7), Some(9)),
            ClipboardRestoreGate::Restore
        );
        // The clipboard is still this paste's temporary payload.
        assert_eq!(
            clipboard_restore_gate(false, Some(7), Some(7)),
            ClipboardRestoreGate::Restore
        );
        // The user (or another app) copied something new meanwhile: keep it.
        assert_eq!(
            clipboard_restore_gate(false, Some(7), Some(8)),
            ClipboardRestoreGate::KeepCurrent
        );
        // Without a sequence number no live overwrite is authorised.
        assert_eq!(
            clipboard_restore_gate(false, None, Some(8)),
            ClipboardRestoreGate::KeepCurrent
        );
        assert_eq!(
            clipboard_restore_gate(false, Some(8), None),
            ClipboardRestoreGate::KeepCurrent
        );
    }

    #[test]
    fn terminal_targets_get_their_own_paste_chord() {
        use zug_clip::paste::PasteChord;
        // Resolved from the target window's process, not an empty name.
        assert_eq!(
            paste_chord_for(Some("WindowsTerminal.exe")),
            PasteChord::CtrlShiftV
        );
        assert_eq!(paste_chord_for(Some("cmd.exe")), PasteChord::ShiftInsert);
        assert_eq!(
            paste_chord_for(Some(r"C:\Program Files\WezTerm\wezterm-gui.exe")),
            PasteChord::ShiftInsert
        );
        // Ordinary apps and an unresolved target keep the default chord.
        assert_eq!(paste_chord_for(Some("notepad.exe")), PasteChord::CtrlV);
        assert_eq!(paste_chord_for(None), PasteChord::CtrlV);
    }

    #[test]
    fn quicklink_arguments_drop_the_matched_title_prefix() {
        let quicklink =
            ExtendedQuicklink::new("GitHub search", "https://github.com/search?q={query}");
        assert_eq!(
            quicklink_query_argument(&quicklink, "GitHub search rust"),
            "rust"
        );
        assert_eq!(
            quicklink_query_argument(&quicklink, "github search: async rust"),
            "async rust"
        );
        assert_eq!(
            quicklink_query_argument(&quicklink, "  GitHub Search - rust  "),
            "rust"
        );
        // No title prefix: the whole query is the argument.
        assert_eq!(
            quicklink_query_argument(&quicklink, "offline docs"),
            "offline docs"
        );
        // Title only: nothing is repeated inside the URL.
        assert_eq!(quicklink_query_argument(&quicklink, "GitHub search"), "");
    }

    #[test]
    fn quicklinks_render_with_a_real_timestamp() {
        // `{date}`/`{time}` templates must not launch with 1970-01-01.
        assert!(crate::desktop_catalog::now_unix_millis() > 0);
        let quicklink = ExtendedQuicklink::new("Today", "https://example.com/?d={date}");
        let argument = quicklink_query_argument(&quicklink, "Today");
        let context = zug_links::DeterministicContext::new(
            None,
            crate::desktop_catalog::now_unix_millis(),
            "zug-launcher",
        );
        let rendered = quicklink
            .render(&[argument], &[], &context)
            .expect("date template renders");
        assert!(!rendered.contains("1970"), "rendered {rendered}");
    }

    #[test]
    fn successful_injection_settles_then_restores_and_reports_pasted() {
        use std::cell::Cell;
        let order = std::cell::RefCell::new(Vec::new());
        let result = finish_paste(
            || {
                order.borrow_mut().push("inject");
                Ok(())
            },
            || order.borrow_mut().push("settle"),
            || {
                order.borrow_mut().push("restore");
                Ok(())
            },
        );
        assert_eq!(result, Ok("Pasted".to_owned()));
        assert_eq!(order.borrow().as_slice(), ["inject", "settle", "restore"]);

        // A restore failure after a good paste is reported.
        let restored = Cell::new(false);
        let result = finish_paste(
            || Ok(()),
            || {},
            || {
                restored.set(true);
                Err("clipboard busy".to_owned())
            },
        );
        assert!(restored.get());
        assert_eq!(result, Err("clipboard busy".to_owned()));
    }

    #[test]
    fn failed_item_write_restores_the_saved_clipboard_and_returns_the_error() {
        use std::cell::{Cell, RefCell};
        // The item write fails after the previous clipboard was saved: the
        // restore runs and the original error is what the caller sees.
        let restored = Cell::new(false);
        let result = restore_after_failed_write::<()>(
            || Err("SetClipboardData(13) failed".to_owned()),
            || {
                restored.set(true);
                Ok(())
            },
        );
        assert_eq!(result, Err("SetClipboardData(13) failed".to_owned()));
        assert!(restored.get(), "the previous clipboard comes back");

        // A failed restore is best-effort: it never masks the write error.
        let result = restore_after_failed_write::<()>(
            || Err("EmptyClipboard failed".to_owned()),
            || Err("OpenClipboard failed".to_owned()),
        );
        assert_eq!(result, Err("EmptyClipboard failed".to_owned()));

        // A successful write restores nothing.
        let calls = RefCell::new(0usize);
        let result = restore_after_failed_write::<()>(
            || Ok(()),
            || {
                *calls.borrow_mut() += 1;
                Ok(())
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(*calls.borrow(), 0, "no restore after a good write");
    }

    #[test]
    fn paste_sequences_never_overlap_under_the_paste_lock() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let inside = Arc::new(AtomicUsize::new(0));
        let max_inside = Arc::new(AtomicUsize::new(0));
        let runs: Vec<_> = (0..4)
            .map(|_| {
                let inside = Arc::clone(&inside);
                let max_inside = Arc::clone(&max_inside);
                std::thread::spawn(move || {
                    with_paste_lock(|| {
                        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        max_inside.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(15));
                        inside.fetch_sub(1, Ordering::SeqCst);
                    })
                })
            })
            .collect();
        for run in runs {
            run.join().expect("paste section");
        }
        assert_eq!(
            max_inside.load(Ordering::SeqCst),
            1,
            "two paste sequences were inside the lock at once"
        );
    }

    #[test]
    fn shutdown_joins_finished_paste_workers_and_detaches_stuck_ones() {
        let workers = PasteWorkers::default();
        workers.track(std::thread::spawn(|| {}));
        assert_eq!(
            workers.join_all(Duration::from_millis(500)),
            0,
            "a finished worker is joined, not detached"
        );

        workers.track(std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(2))
        }));
        assert_eq!(workers.running(), 1);
        let started = std::time::Instant::now();
        assert_eq!(
            workers.join_all(Duration::from_millis(50)),
            1,
            "a stuck worker is detached at the budget"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "shutdown stayed within its bounded wait"
        );
    }

    #[test]
    fn two_clipboard_pastes_both_finish_and_shutdown_waits_for_them() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let item = text_item("first");
        let deps = PasteDeps::new();
        let second = text_item("second");
        for item in [&item, &second] {
            assert_eq!(
                paste_clipboard_item(item, Some(0x1234), deps.clone()),
                ExecOutcome::Executed {
                    toast: String::new(),
                    hide_launcher: true,
                }
            );
        }
        // Shutdown waits for both serialized sequences to finish.
        assert_eq!(
            deps.workers
                .join_all(Duration::from_millis(PASTE_SHUTDOWN_JOIN_MS)),
            0
        );
        let results = deps.results.lock().expect("results").clone();
        assert_eq!(results.len(), 2, "both pastes reported: {results:?}");
        restore_dry_run(prior);
    }

    #[test]
    fn live_window_commands_refuse_a_missing_stale_or_own_target() {
        use zug_wm::win32::{fixture_monitors, fixture_windows};

        let windows = fixture_windows();
        let monitors = fixture_monitors();
        let fixture_hwnd = windows[0].hwnd;
        let compose = |target: Option<isize>, dry_run: bool, own: Option<isize>| {
            compose_wm_context(
                target,
                windows.clone(),
                monitors.clone(),
                dry_run,
                own,
                |_| FrameInset::zero(),
            )
        };

        // Live mode: no target, hwnd 0, a window that closed since the
        // capture, and Zug's own window all fail instead of resizing
        // `windows.first()`.
        for target in [None, Some(0), Some(0xDEAD_BEEF)] {
            let err = compose(target, false, None).err().expect("must refuse");
            assert_eq!(err, "no active target window", "live target {target:?}");
        }
        let err = compose(Some(fixture_hwnd), false, Some(fixture_hwnd))
            .err()
            .expect("own window");
        assert_eq!(err, "no active target window");

        // A live target that is still enumerated is used, never the first
        // window by accident.
        let second = windows[1].hwnd;
        let ctx = compose(Some(second), false, Some(fixture_hwnd)).expect("live target");
        assert_eq!(ctx.hwnd, second);
        assert_eq!(ctx.windows.len(), windows.len());

        // Dry-run keeps the fixture fallback for the planner tests.
        let ctx = compose(None, true, None).expect("fixture fallback");
        assert_eq!(ctx.hwnd, fixture_hwnd);
        // ...including a target that does not exist in the fixtures.
        let ctx = compose(Some(0xDEAD_BEEF), true, None).expect("fixture fallback");
        assert_eq!(ctx.hwnd, fixture_hwnd);
    }

    #[test]
    fn window_command_without_a_live_target_fails_cleanly() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let mut ctx = test_ctx(test_catalog());
        // Dry-run: the fixture supplies the target, so the command runs.
        assert!(matches!(
            execute_desktop_row("window-left-half", "", &mut ctx),
            ExecOutcome::Executed { .. }
        ));
        // The resolver itself refuses a live target that is not the
        // launcher's own window and is not in the enumeration.
        let windows = zug_wm::win32::fixture_windows();
        assert_eq!(
            resolve_target_window(Some(0x7777), &windows, false, None),
            None
        );
        assert_eq!(
            resolve_target_window(Some(windows[0].hwnd), &windows, false, None),
            Some(0)
        );
        restore_dry_run(prior);
    }

    // ── Action Panel verbs (EVALUATION_VS_RAYCAST.md §2.4) ──

    #[test]
    fn app_action_ids_round_trip() {
        for action in AppAction::ALL {
            assert_eq!(AppAction::from_id(action.id()), Some(action));
            assert!(!action.title().is_empty());
        }
        assert_eq!(
            AppAction::from_id("run-as-admin"),
            Some(AppAction::RunAsAdmin)
        );
        assert_eq!(AppAction::from_id(" QUIT "), Some(AppAction::Quit));
        assert_eq!(AppAction::from_id("copy-name"), None);
    }

    #[test]
    fn app_verbs_record_their_intent_without_launching() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let app = App {
            title: "Notepad".to_owned(),
            target: Some(r"C:\Windows\notepad.exe".to_owned()),
            aumid: None,
            launch_args: Vec::new(),
        };
        // Ctrl+Enter: a new instance, never a focus steal.
        assert_eq!(
            execute_app_action(AppAction::OpenNewWindow, &app, false),
            ExecOutcome::Executed {
                toast: "Dry run: Launched Notepad".to_owned(),
                hide_launcher: true,
            }
        );
        assert!(dry_run_log()
            .iter()
            .any(|effect| effect.api == "ShellExecuteExW" && effect.detail.contains("verb=open")));
        // Ctrl+Shift+Enter: the runas intent is recorded, no UAC.
        assert_eq!(
            execute_app_action(AppAction::RunAsAdmin, &app, false),
            ExecOutcome::Executed {
                toast: "Dry run: Launching as admin Notepad".to_owned(),
                hide_launcher: true,
            }
        );
        assert!(dry_run_log()
            .iter()
            .any(|effect| effect.api == "ShellExecuteExW" && effect.detail.contains("verb=runas")));
        restore_dry_run(prior);
    }

    #[test]
    fn quit_reveal_and_properties_report_what_they_cannot_do() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let app = App {
            title: "Notepad".to_owned(),
            target: Some(r"C:\Windows\notepad.exe".to_owned()),
            aumid: None,
            launch_args: Vec::new(),
        };
        // Nothing is running under dry-run: quit fails instead of
        // pretending it closed something.
        assert_eq!(
            execute_app_action(AppAction::Quit, &app, false),
            ExecOutcome::Failed("Notepad is not running".to_owned())
        );
        // Reveal / properties run through zug_apps::file_location.
        assert!(matches!(
            execute_app_action(AppAction::Reveal, &app, false),
            ExecOutcome::Executed { .. }
        ));
        assert!(matches!(
            execute_app_action(AppAction::Properties, &app, false),
            ExecOutcome::Executed { .. }
        ));
        assert!(dry_run_log()
            .iter()
            .any(|effect| effect.api == "SHOpenFolderAndSelectItems"));
        // A Store row (AUMID, no .exe) has nothing revealable.
        let store_app = App {
            title: "Calculator".to_owned(),
            target: None,
            aumid: Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_owned()),
            launch_args: Vec::new(),
        };
        assert!(matches!(
            execute_app_action(AppAction::Reveal, &store_app, false),
            ExecOutcome::Failed(_)
        ));
        restore_dry_run(prior);
    }

    #[test]
    fn uninstall_arms_the_confirm_guard_before_running() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let app = App {
            title: "Notepad".to_owned(),
            target: Some(r"C:\Windows\notepad.exe".to_owned()),
            aumid: None,
            launch_args: Vec::new(),
        };
        // Dry-run enumerates no uninstall entries, so there is nothing to
        // offer: a clear failure, never a fake confirm prompt.
        match execute_app_action(AppAction::Uninstall, &app, false) {
            ExecOutcome::Failed(message) => assert!(message.contains("uninstall")),
            other => panic!("unexpected outcome: {other:?}"),
        }
        restore_dry_run(prior);
    }

    #[test]
    fn app_row_actions_resolve_the_catalog_app() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let ctx = test_ctx(test_catalog());
        let app_id = r"C:\Windows\notepad.exe";
        assert!(matches!(
            execute_app_row_action(AppAction::OpenNewWindow, app_id, &ctx, false),
            ExecOutcome::Executed { .. }
        ));
        // A command row is not an app: say so instead of doing nothing.
        assert_eq!(
            execute_app_row_action(AppAction::Quit, "volume-up", &ctx, false),
            ExecOutcome::Failed(
                "Quit App needs an app row (row \"volume-up\" is not an app)".to_owned()
            )
        );
        restore_dry_run(prior);
    }

    #[test]
    fn file_action_ids_map_onto_the_index_engine() {
        use zug_index::actions::*;
        assert_eq!(
            file_action_target("reveal"),
            Some(FileActionTarget::Engine(ACTION_REVEAL))
        );
        assert_eq!(
            file_action_target("move-to-bin"),
            Some(FileActionTarget::Engine(ACTION_RECYCLE))
        );
        assert_eq!(
            file_action_target("copy-path"),
            Some(FileActionTarget::Engine(ACTION_COPY_PATH))
        );
        assert_eq!(
            file_action_target("open-with"),
            Some(FileActionTarget::Engine(ACTION_OPEN_WITH))
        );
        assert_eq!(
            file_action_target("open-with-notepad"),
            Some(FileActionTarget::Program("notepad.exe"))
        );
        assert_eq!(
            file_action_target("open-with-vscode"),
            Some(FileActionTarget::Engine(ACTION_VSCODE))
        );
        assert_eq!(
            file_action_target("open-with-terminal"),
            Some(FileActionTarget::Engine(ACTION_TERMINAL))
        );
        assert_eq!(
            file_action_target("rename"),
            Some(FileActionTarget::NeedsName)
        );
        assert_eq!(
            file_action_target("compress"),
            Some(FileActionTarget::Engine(ACTION_COMPRESS))
        );
        assert_eq!(
            file_action_target("properties"),
            Some(FileActionTarget::Engine(ACTION_PROPERTIES))
        );
        assert_eq!(file_action_target("toggle-favorite"), None);
    }

    #[test]
    fn file_actions_run_through_the_index_engine_in_dry_run() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let path = r"C:\Users\dev\Documents\invoice.pdf";
        assert_eq!(
            execute_file_action("reveal", path),
            ExecOutcome::Executed {
                toast: "Dry run: Revealed invoice.pdf".to_owned(),
                hide_launcher: true,
            }
        );
        assert!(dry_run_log()
            .iter()
            .any(|effect| effect.api == "SHOpenFolderAndSelectItems"));
        assert_eq!(
            execute_file_action("move-to-bin", path),
            ExecOutcome::Executed {
                toast: "Dry run: Moved invoice.pdf to the Recycle Bin".to_owned(),
                hide_launcher: true,
            }
        );
        assert!(dry_run_log()
            .iter()
            .any(|effect| effect.api == "SHFileOperationW"));
        assert_eq!(
            execute_file_action("copy-path", path),
            ExecOutcome::Executed {
                toast: "Dry run: Copied path".to_owned(),
                hide_launcher: true,
            }
        );
        assert_eq!(
            execute_file_action("open-with-notepad", path),
            ExecOutcome::Executed {
                toast: "Dry run: Opened invoice.pdf with notepad.exe".to_owned(),
                hide_launcher: true,
            }
        );
        // Rename needs the inline editor's name; an unknown id says so.
        assert!(matches!(
            execute_file_action("rename", path),
            ExecOutcome::Failed(message) if message.contains("type a new name")
        ));
        assert!(matches!(
            execute_file_action("toggle-favorite", path),
            ExecOutcome::Failed(message) if message.contains("unknown file action")
        ));
        restore_dry_run(prior);
    }

    #[test]
    fn rename_file_records_the_move_intent() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let path = r"C:\Users\dev\Documents\draft.txt";
        assert_eq!(
            rename_file(path, "final.txt"),
            ExecOutcome::Executed {
                toast: "Dry run: Renamed draft.txt to final.txt".to_owned(),
                hide_launcher: true,
            }
        );
        assert!(dry_run_log()
            .iter()
            .any(|effect| effect.api == "MoveFileExW" && effect.detail.contains("final.txt")));
        assert!(matches!(
            rename_file(path, "bad/name"),
            ExecOutcome::Failed(message) if message.contains("bare file name")
        ));
        restore_dry_run(prior);
    }

    #[test]
    fn clipboard_management_needs_the_capture_thread() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let ctx = test_ctx(test_catalog());
        assert!(ctx.desktop_hooks.is_none());
        let unavailable = ExecOutcome::Failed("clipboard history is not running".to_owned());
        assert_eq!(toggle_pin_clipboard_item("clip_x", &ctx), unavailable);
        assert_eq!(delete_clipboard_item("clip_x", &ctx), unavailable);
        assert_eq!(clear_clipboard_history(&ctx), unavailable);
        restore_dry_run(prior);
    }

    #[test]
    fn plain_text_paste_refuses_items_without_text() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let image = zug_clip::item::build_item(
            vec![zug_clip::item::FormatBlob::new(
                zug_clip::item::FORMAT_PNG,
                vec![0x89, 0x50, 0x4e, 0x47],
            )],
            "Snip",
            1_700_000_000_000,
        )
        .expect("item");
        assert_eq!(
            paste_clipboard_plain_text(&image, None, PasteDeps::new()),
            ExecOutcome::Failed("this item has no text to paste".to_owned())
        );
        restore_dry_run(prior);
    }

    #[test]
    fn plain_text_paste_copies_only_the_text_format_without_a_target() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let item = zug_clip::item::build_item(
            vec![
                zug_clip::item::FormatBlob::new(
                    zug_clip::item::FORMAT_UNICODE_TEXT,
                    "styled".encode_utf16().flat_map(u16::to_le_bytes).collect(),
                ),
                zug_clip::item::FormatBlob::new("HTML Format", b"<b>styled</b>".to_vec()),
            ],
            "Arc",
            1_700_000_000_000,
        )
        .expect("item");
        assert_eq!(
            paste_clipboard_plain_text(&item, None, PasteDeps::new()),
            ExecOutcome::Executed {
                toast: "Copied as plain text (no target window)".to_owned(),
                hide_launcher: true,
            }
        );
        // The dry-run intent proves only CF_UNICODETEXT is written.
        let log = dry_run_log();
        let write = log
            .iter()
            .find(|effect| effect.api == "SetClipboardData")
            .expect("clipboard write recorded");
        assert!(write.detail.contains("plain_text=true"), "{}", write.detail);
        assert!(write.detail.contains("CF_UNICODETEXT"), "{}", write.detail);
        assert!(!write.detail.contains("HTML Format"), "{}", write.detail);
        restore_dry_run(prior);
    }

    // ── Switch Windows / virtual desktops ──

    #[test]
    fn switch_windows_row_is_a_view_not_a_window_move() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        assert!(is_window_switcher_row(SWITCH_WINDOWS_ROW_ID));
        assert!(!is_window_switcher_row("window-left-half"));
        let mut ctx = test_ctx(test_catalog());
        let outcome = execute_desktop_row(SWITCH_WINDOWS_ROW_ID, "", &mut ctx);
        // No fake "Dry run" and no hidden launcher: the row asks the shell to
        // mount the switcher view (F10 — it used to always fail).
        assert_eq!(outcome, ExecOutcome::OpenWindowSwitcher);
        assert!(
            !matches!(&outcome, ExecOutcome::Failed(err) if err == SWITCH_WINDOWS_UNWIRED),
            "a listed command must never come back as the unwired error"
        );
        assert!(!dry_run_log()
            .iter()
            .any(|effect| effect.api == "SetWindowPos"));
        restore_dry_run(prior);
    }

    #[test]
    fn window_switcher_view_orders_searches_and_acts_on_fixture_windows() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let windows = zug_wm::win32::fixture_windows();
        let monitors = zug_wm::win32::fixture_monitors();
        let foreground = windows[1].hwnd;
        let view = WindowSwitcherView::from_parts(windows, monitors, &[foreground]);
        assert!(view.len() >= 2);
        assert!(!view.is_empty());
        // The focus history orders the view most-recently-used first.
        assert_eq!(view.windows()[0].hwnd, foreground);
        // An empty query keeps MRU order; a query filters.
        assert_eq!(view.search("").len(), view.len());
        let hits = view.search("google");
        assert!(!hits.is_empty());
        assert!(hits[0].window.title.to_ascii_lowercase().contains("google"));
        // Actions run through the gated switcher executor.
        let outcome = view
            .apply(SwitcherAction::Minimize, view.windows()[0].hwnd)
            .expect("minimize is gated, not refused");
        assert!(outcome.dry_run);
        // An unknown handle is refused instead of acting on a guess.
        assert!(view.apply(SwitcherAction::Focus, 0x7777).is_err());
        restore_dry_run(prior);
    }

    #[test]
    fn virtual_desktop_command_refreshes_live_desktop_state() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let wm = zug_wm::all_wm_commands()
            .into_iter()
            .filter(|command| command.id == "pin-window-to-all-desktops")
            .collect();
        let catalog = Arc::new(DesktopCatalog::assemble(
            vec![],
            vec![],
            wm,
            vec![],
            builtin_items(),
            vec![],
        ));
        let mut ctx = test_ctx(catalog);
        assert!(matches!(
            execute_desktop_row("pin-window-to-all-desktops", "", &mut ctx),
            ExecOutcome::Executed { .. }
        ));
        let log = dry_run_log();
        // `execute_session` refreshed the desktop model first...
        assert!(
            log.iter()
                .any(|effect| effect.api == "IVirtualDesktopManagerInternal::GetDesktops"),
            "desktop snapshot must be refreshed before a desktop command: {log:?}"
        );
        // ...then the pin itself ran dry-run.
        assert!(log
            .iter()
            .any(|effect| effect.api == "IVirtualDesktopPinnedApps::PinView"));
        restore_dry_run(prior);
    }

    // ── Cloud Sync (DATA-02) ──

    #[test]
    fn cloud_sync_refuses_without_a_toggle_or_folder() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let dir = cloud_sync_scratch_dir("off");
        let store = zug_config::ConfigStore::new(&dir);
        assert_eq!(
            trigger_cloud_sync_with(&store),
            ExecOutcome::Failed("Cloud Sync is off (Settings › Cloud Sync)".to_owned())
        );
        // Enabled but no folder: still refused, with the fix in the toast.
        write_cloud_sync_config(&dir, true, "");
        store.reload().expect("reload");
        assert_eq!(
            trigger_cloud_sync_with(&store),
            ExecOutcome::Failed("Set a sync folder first (Settings › Cloud Sync)".to_owned())
        );
        restore_dry_run(prior);
    }

    #[test]
    fn cloud_sync_records_the_sync_intent_in_dry_run() {
        let _guard = crate::lab::lab_test_guard();
        let prior = force_dry_run();
        let dir = cloud_sync_scratch_dir("on");
        let sync_dir = dir.join("synced");
        write_cloud_sync_config(&dir, true, &sync_dir.to_string_lossy());
        let store = zug_config::ConfigStore::new(&dir);
        store.reload().expect("reload");
        let outcome = trigger_cloud_sync_with(&store);
        assert_eq!(
            outcome,
            ExecOutcome::Executed {
                toast: format!("Dry run: Synced config to {}", sync_dir.to_string_lossy()),
                hide_launcher: false,
            }
        );
        // Dry-run never writes: no sync folder and no manifest appear.
        assert!(!sync_dir.exists());
        assert!(dry_run_log()
            .iter()
            .any(|effect| effect.api == "sync_dirs" && effect.detail.contains("files=")));
        assert!(
            dry_run_log()
                .iter()
                .filter(|effect| effect.api == "sync_dirs")
                .all(|effect| !effect.detail.contains("synced")
                    && !effect.detail.contains(dir.to_string_lossy().as_ref())),
            "sync directories must never reach the evidence log"
        );
        restore_dry_run(prior);
    }

    /// BUG-02: Exhaustive truth table over `(dry_run, written, current)` —
    /// restoring a clipboard is strictly compare-and-swap on sequence number
    /// (including wraparound `u32::MAX` -> `0`) and never overwrites a newer copy.
    #[test]
    fn prop_restore_gate_truth_table_exhaustive() {
        let seqs = [None, Some(0u32), Some(1u32), Some(u32::MAX)];
        for dry_run in [false, true] {
            for &written in &seqs {
                for &current in &seqs {
                    let got = clipboard_restore_gate(dry_run, written, current);
                    let expected = if dry_run || (written.is_some() && written == current) {
                        ClipboardRestoreGate::Restore
                    } else {
                        ClipboardRestoreGate::KeepCurrent
                    };
                    assert_eq!(
                        got, expected,
                        "gate mismatch for dry_run={dry_run} written={written:?} current={current:?}"
                    );
                }
            }
        }
    }

    /// Immutable scratch path for the Cloud Sync tests (never the user's
    /// real config dir, and inside the repo's `target/`).
    fn cloud_sync_scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch/cloud-sync")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// Writes a `config.toml` with the Cloud Sync toggle/folder set.
    fn write_cloud_sync_config(dir: &std::path::Path, enabled: bool, folder: &str) {
        let config = zug_config::paths::templates::CONFIG
            .replace(
                "cloud_sync_enabled = false",
                &format!("cloud_sync_enabled = {enabled}"),
            )
            .replace("sync_folder = \"\"", &format!("sync_folder = '{folder}'"));
        std::fs::write(dir.join("config.toml"), config).expect("config.toml");
    }
}
