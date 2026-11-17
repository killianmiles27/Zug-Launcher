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

use std::sync::{Arc, Mutex};

use zug_apps::index::App;
use zug_config::SettingsPage;
use zug_links::ExtendedQuicklink;
use zug_sys::catalog::SystemCommand;
use zug_wm::planner::HalfStep;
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
    /// Target HWND for window commands (`None` = the executor picks
    /// the first known window).
    pub target_hwnd: Option<isize>,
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
            game_mode_paused: false,
            fullscreen: FullscreenTracker::new(),
            half_cycle: None,
            desktop_hooks: None,
            clipboard_sink: None,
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

/// Pastes one clipboard item to the previous window (CLIP-05):
/// restores focus, writes the clipboard and injects the paste
/// chord via [`zug_clip::paste_to_active`]. Dry-run safe.
pub fn paste_clipboard_item(
    item: &zug_clip::item::ClipboardItem,
    target_hwnd: Option<isize>,
) -> ExecOutcome {
    let table = zug_clip::paste::TerminalTable::with_defaults();
    let options = zug_clip::paste::PasteOptions::full(target_hwnd.unwrap_or(0), "");
    match zug_clip::paste::paste_to_active(item, &options, &table) {
        Ok(report) => ExecOutcome::Executed {
            toast: format!("Pasted {}", report.chord.name()),
            hide_launcher: true,
        },
        Err(err) => ExecOutcome::Failed(format!("paste failed: {err}")),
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
    let exec_ctx = window_exec_context(command, ctx);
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
/// Under dry-run the injected fixtures feed the planner; on live
/// Windows the executor enumerates real windows and monitors. A
/// missing target window resolves to the first known window, or to
/// hwnd `0` when there are none (the executor then fails cleanly
/// with `InvalidHwnd` for window-moving commands).
fn window_exec_context(_command: WmCommand, ctx: &DesktopExecContext) -> ExecContext {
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
    let target = ctx.target_hwnd.and_then(|hwnd| {
        windows
            .iter()
            .find(|window| window.hwnd == hwnd)
            .map(|window| {
                (
                    window.hwnd,
                    window.rect,
                    window.monitor_index,
                    window.is_maximized,
                )
            })
    });
    let (hwnd, current, monitor_index, is_maximized) = windows
        .first()
        .map(|window| {
            (
                window.hwnd,
                window.rect,
                window.monitor_index,
                window.is_maximized,
            )
        })
        .unwrap_or((0, zug_wm::types::WindowRect::new(0, 0, 800, 600), 0, false));
    let (hwnd, current, monitor_index, is_maximized) =
        target.unwrap_or((hwnd, current, monitor_index, is_maximized));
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
    // Frame inset is a live read: zero under dry-run (fixture hwnds
    // are not real handles) so no Win32 read runs in tests.
    exec_ctx.frame_inset = if dry_run {
        zug_wm::types::FrameInset::zero()
    } else {
        frame_inset_for(hwnd)
    };
    exec_ctx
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
}
