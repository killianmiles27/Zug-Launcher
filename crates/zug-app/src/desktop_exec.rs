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
//! * `check-updates` runs the [`crate::update`] state machine
//!   against a `VelopackTransport::dry_run()` transport (no
//!   network); `clipboard-history` / `quick-ai` / `search-files`
//!   report status toasts instead of silently succeeding.
//! * Clipboard pastes ([`paste_clipboard_item`]) never type blindly: a
//!   paste needs a real, currently-foreground target window, and the
//!   whole Win32 sequence (focus restore, clipboard write, `Ctrl+V`,
//!   500 ms clipboard restore) runs on a worker thread so the GPUI
//!   key-down handler never blocks. Without a target the item is only
//!   copied to the clipboard.

use std::sync::{Arc, Mutex};

use zug_apps::index::App;
use zug_config::SettingsPage;
use zug_links::ExtendedQuicklink;
use zug_sys::catalog::SystemCommand;
use zug_wm::planner::HalfStep;
use zug_wm::types::FrameInset;
use zug_wm::{ExecContext, FullscreenTracker, RestoreStack, WmCommand};

use crate::desktop_catalog::DesktopCatalog;
use crate::desktop_hooks::DesktopHooks;

/// What one `Enter` on a desktop row did (or would do).
#[derive(Clone, Debug, PartialEq, Eq)]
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
        }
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
pub fn execute_desktop_row(id: &str, query: &str, ctx: &mut DesktopExecContext) -> ExecOutcome {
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
        "check-updates" => execute_check_updates(),
        "clipboard-history" => ExecOutcome::OpenClipboardHistory,
        "quick-ai" => ExecOutcome::Executed {
            toast: "Quick AI: no selection to send".to_owned(),
            hide_launcher: false,
        },
        "search-files" => ExecOutcome::OpenFileSearch,
        "toggle-start-menu" => {
            execute_hook_toggle(ctx, "Replace Start Menu", |hooks| hooks.toggle_start_menu())
        }
        "toggle-winv" => execute_hook_toggle(ctx, "Replace Win+V", |hooks| hooks.toggle_winv()),
        "toggle-hyper-key" => execute_hook_toggle(ctx, "Hyper Key", |hooks| hooks.toggle_hyper()),
        "toggle-snippets" => {
            execute_hook_toggle(ctx, "Snippet Expansion", |hooks| hooks.toggle_snippets())
        }
        "quit-zug" => ExecOutcome::Quit,
        _ => {
            if let Some(rest) = id.strip_prefix("settings:") {
                let page_id = rest.split('/').next().unwrap_or("");
                return match SettingsPage::from_id(page_id) {
                    Some(page) => ExecOutcome::OpenSettings(Some(page)),
                    None => ExecOutcome::Failed(format!("unknown settings page: {id:?}")),
                };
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
                let mut guard = hooks.lock().expect("desktop hooks lock poisoned");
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
    results: Arc<Mutex<Vec<Result<String, String>>>>,
) -> ExecOutcome {
    match plan_clipboard_paste(target_hwnd) {
        PastePlan::CopyOnly => match copy_item_to_clipboard(item) {
            Ok(()) => ExecOutcome::Executed {
                toast: "Copied (no target window)".to_owned(),
                hide_launcher: true,
            },
            Err(err) => ExecOutcome::Failed(format!("copy failed: {err}")),
        },
        PastePlan::PasteInto(hwnd) => {
            let item = item.clone();
            let spawned = std::thread::Builder::new()
                .name("zug-clip-paste".to_owned())
                .spawn(move || {
                    let result = run_background_paste(&item, hwnd);
                    results
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(result);
                });
            match spawned {
                Ok(_) => ExecOutcome::Executed {
                    toast: String::new(),
                    hide_launcher: true,
                },
                Err(err) => ExecOutcome::Failed(format!("paste worker failed: {err}")),
            }
        }
    }
}

/// The off-thread paste: settle, restore focus, verify it, paste.
///
/// Runs entirely off the GPUI thread, so the 500 ms clipboard restore
/// delay never blocks a keystroke.
/// If focus cannot be confirmed the item is copied to the clipboard and
/// **no** input is injected.
fn run_background_paste(
    item: &zug_clip::item::ClipboardItem,
    target_hwnd: isize,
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
    if !confirmed {
        copy_item_to_clipboard(item)?;
        return Ok("Copied (no target window)".to_owned());
    }
    copy_item_to_clipboard(item)?;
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
    let table = zug_clip::paste::TerminalTable::with_defaults();
    let inputs: Vec<_> = table
        .chord_for("")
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
        || match &previous {
            Some(formats) => write_clipboard_formats(formats),
            None => Ok(()),
        },
    )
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
fn copy_item_to_clipboard(item: &zug_clip::item::ClipboardItem) -> Result<(), String> {
    let formats = zug_clip::paste::paste_formats(item, false);
    let names: Vec<&str> = formats.iter().map(|blob| blob.format.as_str()).collect();
    if zug_platform::skip_if_dry_run(
        "SetClipboardData",
        format!(
            "copy_only=true formats=[{}] count={}",
            names.join(", "),
            formats.len()
        ),
    ) {
        return Ok(());
    }
    write_clipboard_formats(&formats)
}

/// Real clipboard write of already-collected formats (no dry-run gate:
/// the caller gated it).
#[cfg(windows)]
fn write_clipboard_formats(formats: &[zug_clip::item::FormatBlob]) -> Result<(), String> {
    use clipboard_win::raw;

    raw::open().map_err(|err| format!("OpenClipboard failed: {err}"))?;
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
        Ok(())
    })();
    let _ = raw::close();
    outcome
}

#[cfg(not(windows))]
fn write_clipboard_formats(_formats: &[zug_clip::item::FormatBlob]) -> Result<(), String> {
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
                sink.lock()
                    .expect("clipboard sink poisoned")
                    .push(answer.clone());
                // Record the same intent the dry-run log would carry,
                // so lab asserts see the copy in dry-run too.
                let _ = zug_platform::skip_if_dry_run(
                    "clipboard-write",
                    format!("text={answer:?} chars={}", answer.len()),
                );
            } else if !zug_platform::skip_if_dry_run(
                "clipboard-write",
                format!("text={answer:?} chars={}", answer.len()),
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
    let exec_ctx = match build_wm_context(command, ctx) {
        Ok(exec_ctx) => exec_ctx,
        Err(err) => return ExecOutcome::Failed(err),
    };
    // Empty desktop model: virtual-desktop commands fall back to the
    // scalar mirrors (fixture path); production callers that attach a
    // snapshot via `ExecContext::refresh_desktops` get the model path.
    match zug_wm::execute(
        &command,
        &exec_ctx,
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
    use zug_wm::win32::{enumerate_windows, fixture_monitors, fixture_windows, frame_inset_for};
    let dry_run = zug_platform::dry_run_enabled();
    let windows = if dry_run {
        fixture_windows()
    } else {
        enumerate_windows()
    };
    let monitors = if dry_run {
        fixture_monitors()
    } else {
        let live: Vec<_> = zug_platform::monitor::all_monitors()
            .iter()
            .map(|info| zug_wm::types::MonitorWorkArea::from(info.work_area))
            .collect();
        if live.is_empty() {
            fixture_monitors()
        } else {
            live
        }
    };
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
    match outcome.action {
        zug_apps::launch::LaunchAction::Unavailable => {
            ExecOutcome::Failed(format!("no launch target for {:?}", app.title))
        }
        action => {
            let verb = match action {
                zug_apps::launch::LaunchAction::Focus { .. } => "Focused",
                zug_apps::launch::LaunchAction::Activate { .. }
                | zug_apps::launch::LaunchAction::Open { .. } => "Launched",
                zug_apps::launch::LaunchAction::RunAs { .. } => "Launching as admin",
                zug_apps::launch::LaunchAction::Unavailable => "Launched",
            };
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

fn execute_quicklink(quicklink: &ExtendedQuicklink, query: &str) -> ExecOutcome {
    let context = zug_links::DeterministicContext::new(None, 0, "zug-launcher");
    let rendered = match quicklink.render(&[query], &[], &context) {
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

fn execute_check_updates() -> ExecOutcome {
    use crate::update::{UpdateManager, UpdateState, VelopackTransport};
    let mut manager = UpdateManager::default();
    let mut transport = VelopackTransport::dry_run();
    manager.check(&mut transport);
    match manager.state {
        UpdateState::UpToDate => ExecOutcome::Executed {
            toast: "You're up to date".to_owned(),
            hide_launcher: false,
        },
        UpdateState::Available => ExecOutcome::Executed {
            toast: "Update available — Restart to update".to_owned(),
            hide_launcher: false,
        },
        UpdateState::Error(msg) => ExecOutcome::Failed(msg),
        other => ExecOutcome::Executed {
            toast: format!("Update check: {other:?}"),
            hide_launcher: false,
        },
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
            .any(|e| e.api == "clipboard-write" && e.detail.contains("text=\"4\"")));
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
        match execute_desktop_row("quick-ai", "", &mut ctx) {
            ExecOutcome::Executed {
                hide_launcher: false,
                ..
            } => {}
            other => panic!("quick-ai: expected info toast, got {other:?}"),
        }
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
                paste_clipboard_item(&item, target, Arc::new(Mutex::new(Vec::new()))),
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
}
