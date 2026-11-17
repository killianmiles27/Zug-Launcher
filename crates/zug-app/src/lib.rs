//! `zug-app` — the `zug.exe` launcher shell.
//!
//! The window is fixed at the token geometry (750×474) over the CORE-08
//! liquid-glass surface ([`glass::glass_root`]). On top of the glass the
//! root shell (SRCH-01) renders the token search bar, sectioned result
//! rows and footer from the live lab snapshot — or, for the real
//! window with no lab state, from the unified empty-query catalog —
//! so `zugctl state`, the layout dump and the presented pixels carry
//! the same titles, tags and selection. `hotkey` exposes the
//! Alt+Space registration API but installs nothing on its own: lab mode
//! never installs a hotkey or hook, so running `zug` during
//! development cannot fight the user's real launcher (AGENTS.md §2.2).

pub mod a11y;
pub mod animations;
pub mod app_icons;
pub mod appearance;
pub mod assets;
pub mod autostart;
pub mod capture;
pub mod deeplink;
pub mod desktop_catalog;
pub mod desktop_exec;
pub mod desktop_hooks;
pub mod desktop_shell;
pub mod diagnostics;
pub mod focus;
pub mod game_mode;
pub mod glass;
pub mod hotkey;
pub mod hud;
pub mod hyper_hook;
pub mod ime;
pub mod inactivity;
pub mod lab;
pub mod placement;
pub mod restore_focus;
pub mod scale;
pub mod search;
pub mod settings;
pub mod start_menu;
pub mod taskbar;
pub mod tray;
pub mod update;
pub mod watchdog;
pub mod window_lifecycle;
pub mod window_mode;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gpui::{
    div, img, px, size, svg, App, Bounds, Context, Div, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, Styled, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions,
};
use zug_config::ConfigStore;
use zug_config::SettingsPage;
use zug_lab::state::{Row, StateSnapshot};
use zug_lab::LabAppState;
use zug_ui::{Rgba, Tokens};

pub use desktop_shell::{map_key_down, DesktopKeyAction};

/// Window title, also used by the lab layout dump in LAB-02.
pub const WINDOW_TITLE: &str = "Zug";

/// Converts a design-token colour to the `0xRRGGBBAA` form GPUI accepts.
pub fn gpui_color(color: Rgba) -> gpui::Rgba {
    gpui::rgba(color.to_hex())
}

/// The bootstrap window: 750×474, centred, no resizing, transparent so the
/// glass tint from the token file shows through.
pub fn window_options(cx: &App) -> WindowOptions {
    let layout = &Tokens::get().layout;
    let bounds = Bounds::centered(
        None,
        size(px(layout.window_width), px(layout.window_height)),
        cx,
    );

    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(gpui::SharedString::from(WINDOW_TITLE)),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        is_resizable: false,
        is_minimizable: true,
        ..Default::default()
    }
}

/// Root view of the launcher window.
///
/// Paints the CORE-08 glass surface and applies the DWM backdrop once
/// per window: it retries only while no HWND exists yet, and latches
/// once an attempt succeeded or an HWND was present but failed, so
/// DWM/WCA calls never spin on every render frame.
///
/// On top of the glass it renders the SRCH-01 root shell. Lab windows
/// are created with [`LauncherView::with_app_state`]: the rendered
/// search bar, rows and footer follow the shared [`LabAppState`], and
/// the view re-snapshots only when the state's version moves (idle
/// frames never re-rank). A closed launcher renders as the bare glass,
/// matching the closed layout dump. The real window ([`LauncherView::new`])
/// renders the unified empty-query catalog directly.
///
/// Shell wiring on top of the snapshot (this task): the CORE-22
/// Settings window latches on `Enter` on `Open Settings` or `Ctrl+,`
/// and covers the shell until the launcher closes; `Ctrl+F` toggles
/// the selected row in the shared [`search::favorites`] manager
/// (SRCH-04); rows that matched an alias show an alias badge (SRCH-06);
/// `Ctrl+K` overlays the selected row's actions (SRCH-10); `Calculator`
/// rows render the live `CalcCard` (CALC-01..04); the footer toast is
/// the HUD [`hud::ToastManager`]'s current toast; and `compact_mode`
/// config renders the compact bar with its favorites strip
/// ([`window_mode`]).
#[derive(Debug)]
pub struct LauncherView {
    glass_applied: bool,
    glass_attempted: bool,
    app_state: Option<Arc<LabAppState>>,
    viewed_version: Option<u64>,
    viewed_snapshot: Option<StateSnapshot>,
    /// The CORE-22 Settings window, created lazily on the first
    /// `Open Settings` trigger so views that never open it pay nothing.
    settings: Option<settings::SettingsView>,
    /// Latched while the Settings window covers the root shell.
    settings_open: bool,
    /// Lab events already reacted to (settings route, `Ctrl+F` toggle).
    events_seen: usize,
    /// Snapshot toasts already mirrored into `toast_manager`.
    toasts_mirrored: usize,
    /// Last mirrored toast text, the footer fallback after expiry.
    last_toast_text: String,
    /// Footer toast source (HUD `ToastManager`, CORE-07).
    toast_manager: hud::ToastManager,
    /// Wall-clock origin for `ToastManager` virtual times.
    started: Instant,
    /// Window mode from `config.toml` (`compact_mode`).
    window_mode: window_mode::WindowModeConfig,
    /// Non-lab desktop shell state (DESK-02). `None` for [`Self::new`]
    /// and lab windows, so lab layout dumps never track focus or
    /// handle keys.
    desktop: Option<desktop_shell::DesktopShell>,
}

impl Default for LauncherView {
    fn default() -> Self {
        Self {
            glass_applied: false,
            glass_attempted: false,
            app_state: None,
            viewed_version: None,
            viewed_snapshot: None,
            settings: None,
            settings_open: false,
            events_seen: 0,
            toasts_mirrored: 0,
            last_toast_text: "Ready".to_owned(),
            toast_manager: hud::ToastManager::new(),
            started: Instant::now(),
            window_mode: Self::configured_window_mode(),
            desktop: None,
        }
    }
}

impl LauncherView {
    /// Standalone window: the unified empty-query root shell.
    pub fn new() -> Self {
        Self::default()
    }

    /// Lab window sharing `app_state` with the automation pipe.
    pub fn with_app_state(app_state: Arc<LabAppState>) -> Self {
        Self {
            app_state: Some(app_state),
            ..Self::default()
        }
    }

    /// Non-lab interactive desktop window (DESK-02).
    ///
    /// Shares `state` with the `main.rs` poll loop and the desktop
    /// catalog evaluator, and holds a real GPUI [`gpui::FocusHandle`]
    /// via `cx.focus_handle()` so [`Self::focus_desktop`] can route
    /// keys to the root element. Lab constructors never set
    /// `desktop`, keeping their render identical to before.
    pub fn desktop(
        state: Arc<LabAppState>,
        exec: Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: Arc<AtomicBool>,
        quit_requested: Arc<AtomicBool>,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        Self {
            app_state: Some(Arc::clone(&state)),
            desktop: Some(desktop_shell::DesktopShell {
                state,
                exec,
                hide_requested,
                quit_requested,
                focus,
                quick_ai: Arc::new(Mutex::new(desktop_shell::QuickAiState::new())),
                sub_view: desktop_shell::ActiveSubView::Root,
                clipboard: desktop_shell::ClipboardHistoryState::new(),
                files: desktop_shell::FileSearchState::new(),
            }),
            ..Self::default()
        }
    }

    /// Opens the Clipboard History sub-view on the desktop shell
    /// (DESK-04B): Enter on `Clipboard History`, or a Win+V hook
    /// trigger from `main.rs`. Leaves inline Quick AI, so the requested
    /// view is the one that renders. No-op for lab/standalone views.
    pub fn open_clipboard_history(&mut self) {
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::ClipboardHistory;
            desktop.clipboard.enter();
        }
    }

    /// Opens the File Search sub-view, pre-filled with `prefill`
    /// (the root query). Leaves inline Quick AI, and searches off the UI
    /// thread (see [`desktop_shell::FileSearchState`]). No-op for
    /// lab/standalone views.
    pub fn open_file_search(&mut self, prefill: &str) {
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::FileSearch;
            desktop.files.enter(prefill);
        }
    }

    /// Returns the desktop shell to root search. No-op for
    /// lab/standalone views.
    pub fn enter_root(&mut self) {
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::Root;
        }
    }

    /// The active desktop sub-view (`Root` for lab/standalone).
    pub fn active_sub_view(&self) -> desktop_shell::ActiveSubView {
        self.desktop
            .as_ref()
            .map(|desktop| desktop.sub_view)
            .unwrap_or(desktop_shell::ActiveSubView::Root)
    }

    /// Opens the Settings route (CORE-22), lazily creating its view. No
    /// marker is left for lab/standalone views beyond the route flag.
    pub fn open_settings(&mut self) {
        self.open_settings_route();
    }

    /// Enters the inline Quick AI prompt (DESK-03) pre-filled with
    /// `prefill`. No-op for lab/standalone views.
    pub fn enter_quick_ai(&mut self, prefill: &str) {
        let Some(desktop) = &mut self.desktop else {
            return;
        };
        desktop
            .quick_ai
            .lock()
            .expect("quick ai lock poisoned")
            .enter(prefill);
        desktop.sub_view = desktop_shell::ActiveSubView::QuickAi;
    }

    /// Routes one per-command hotkey trigger (SRCH-07) to its command.
    ///
    /// The command id comes from [`desktop_shell::DesktopKeyAction`]'s
    /// counterpart on the hook side (`DesktopHooks::poll_command_hotkey`,
    /// applied by `main.rs`). It happens exactly like `Enter` on that row:
    /// `clipboard-history` / `search-files` open their sub-views,
    /// `open-settings` and `settings:<page>` open Settings, `quick-ai`
    /// opens the inline prompt, `quit-zug` quits, and every other id runs
    /// [`desktop_exec::execute_desktop_row`] — a hotkey can therefore
    /// launch an app, run a system command or toggle a hook.
    ///
    /// Returns `true` when the launcher must stay visible. No-op
    /// returning `true` for lab/standalone views.
    pub fn dispatch_command_hotkey(&mut self, command_id: &str, cx: &mut Context<Self>) -> bool {
        use desktop_exec::ExecOutcome;
        let Some(desktop) = self.desktop.as_ref() else {
            return true;
        };
        let state = Arc::clone(&desktop.state);
        let exec = Arc::clone(&desktop.exec);
        let hide_requested = Arc::clone(&desktop.hide_requested);
        let quit_requested = Arc::clone(&desktop.quit_requested);
        // Quick AI owns an inline prompt rather than a row outcome.
        if command_id == "quick-ai" {
            self.enter_quick_ai("");
            cx.notify();
            return true;
        }
        let outcome = {
            let mut guard = exec.lock().expect("desktop exec lock poisoned");
            desktop_exec::execute_desktop_row(command_id, "", &mut guard)
        };
        let (visible, message) = match outcome {
            ExecOutcome::Executed {
                toast,
                hide_launcher,
            } => {
                if hide_launcher {
                    state.close();
                    hide_requested.store(true, Ordering::Relaxed);
                }
                (!hide_launcher, Some((toast, hud::ToastKind::Success)))
            }
            ExecOutcome::NeedsConfirm { toast } => (true, Some((toast, hud::ToastKind::Info))),
            ExecOutcome::OpenSettings(page) => {
                self.open_settings_route();
                if let Some(page) = page {
                    if let Some(view) = &self.settings {
                        view.state().select_page(page);
                    }
                }
                (true, None)
            }
            ExecOutcome::OpenClipboardHistory => {
                self.open_clipboard_history();
                (true, None)
            }
            ExecOutcome::OpenFileSearch => {
                self.open_file_search("");
                (true, None)
            }
            ExecOutcome::Quit => {
                quit_requested.store(true, Ordering::Relaxed);
                (false, None)
            }
            ExecOutcome::Failed(err) => (
                true,
                Some((format!("Error: {err}"), hud::ToastKind::Failure)),
            ),
        };
        if let Some((message, kind)) = message {
            self.show_desktop_toast(message, kind);
        }
        cx.notify();
        visible
    }

    /// Moves keyboard focus to the desktop root (`window.focus`).
    /// No-op for lab / standalone views (no desktop shell).
    pub fn focus_desktop(&self, window: &mut Window) {
        if let Some(desktop) = &self.desktop {
            window.focus(&desktop.focus);
        }
    }

    /// Asks GPUI to repaint the desktop shell from the shared state.
    /// Clears the snapshot cache so the next frame re-reads
    /// `LabAppState` even when its version did not move.
    pub fn sync_from_desktop(&mut self, cx: &mut Context<Self>) {
        self.viewed_version = None;
        cx.notify();
    }

    /// Navy-black window tint from `[color]`.
    pub fn background(&self) -> Rgba {
        glass::window_tint()
    }

    /// Outer 1 px hairline from `[color]`.
    pub fn border(&self) -> Rgba {
        glass::glass_border()
    }

    /// Corner radius from `[layout]`.
    pub fn radius(&self) -> f32 {
        glass::window_radius()
    }

    /// Whether the DWM backdrop has been applied (dry-run counts, so lab
    /// proves the call was logged without touching the real window).
    pub fn glass_applied(&self) -> bool {
        self.glass_applied
    }

    /// Whether a glass attempt has been made and latched for this window:
    /// either it succeeded, or an HWND was present but applying failed.
    /// While no HWND exists yet the view keeps retrying, but a failed
    /// attempt against a present HWND is never repeated.
    pub fn glass_attempted(&self) -> bool {
        self.glass_attempted
    }

    /// The shared lab state, when this is a lab window.
    pub fn app_state(&self) -> Option<&Arc<LabAppState>> {
        self.app_state.as_ref()
    }

    /// Snapshot for this frame, re-read only on mutation.
    fn snapshot_for_render(&mut self) -> StateSnapshot {
        if let Some(state) = &self.app_state {
            let version = state.version();
            let fresh = self.viewed_version != Some(version);
            if fresh || self.viewed_snapshot.is_none() {
                let snapshot = state.snapshot();
                self.viewed_version = Some(version);
                self.viewed_snapshot = Some(snapshot);
            }
        } else if self.viewed_snapshot.is_none() {
            self.viewed_snapshot = Some(search::standalone_snapshot());
        }
        self.viewed_snapshot
            .clone()
            .expect("render cache is filled")
    }

    /// Window mode from the live `config.toml` (`compact_mode`).
    ///
    /// Compact carries the favorites strip (`compact_with_favorites`):
    /// the config has no dedicated "show favorites in compact" key, and
    /// the strip is the whole point of the mode on an empty query. Reads
    /// go through `ConfigStore::from_env`, so lab windows read the
    /// isolated lab config dir, and a missing/invalid file is expanded.
    fn configured_window_mode() -> window_mode::WindowModeConfig {
        let store = ConfigStore::from_env();
        if store.snapshot().app.compact_mode {
            window_mode::WindowModeConfig::compact_with_favorites()
        } else {
            window_mode::WindowModeConfig::expanded()
        }
    }

    /// The CORE-22 Settings window route, latched on the first trigger.
    ///
    /// The window lives over the same `ConfigStore::from_env` the rest
    /// of the shell reads, so in lab mode it opens the isolated lab
    /// `config.toml` — where `autostart_row` shows the current
    /// `Open at login` mode (CORE-12) from the platform read.
    fn open_settings_route(&mut self) {
        if self.settings.is_none() {
            self.settings = Some(settings::SettingsView::new(Arc::new(
                ConfigStore::from_env(),
            )));
        }
        self.settings_open = true;
    }

    /// Virtual milliseconds since construction, for `ToastManager`.
    fn toast_now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::from(u32::MAX))
    }

    /// Reacts to lab events that arrived since the previous frame.
    ///
    /// Two reactions, both gated so legacy behaviour cannot change:
    ///
    /// * the Settings route (CORE-22) latches on `Enter` on the
    ///   `Open Settings` row (an `action` event with detail
    ///   `open-settings`) or on the `Ctrl+,` chord (a `key` event) —
    ///   and only those: typing `settings` must never replace the
    ///   shell, which is what keeps the lab selftests green;
    /// * `Ctrl+F` (SRCH-04) toggles the selected row in the shared
    ///   favorites manager and re-registers the evaluator so the
    ///   snapshot picks up the `Favorites` section on the next frame.
    ///   The view is the only party that sees the event log, so it is
    ///   the one that toggles; it only does so when the unified
    ///   evaluator is installed (`has_search_evaluator`), leaving the
    ///   fixture-evaluator labs (lab selftests, core-12/22) untouched.
    ///
    /// Snapshot toasts are mirrored into the footer `ToastManager` on
    /// the same pass.
    fn sync_shell_state(&mut self, snapshot: &StateSnapshot, window: &mut Window) {
        if self.events_seen < snapshot.events.len() {
            let mut toggled = false;
            for event in &snapshot.events[self.events_seen..] {
                match reaction_for(&event.kind, &event.detail) {
                    ShellReaction::OpenSettings => self.open_settings_route(),
                    ShellReaction::OpenSettingsPage(page) => {
                        self.open_settings_route();
                        if let Some(view) = &self.settings {
                            view.state().select_page(page);
                        }
                    }
                    #[allow(clippy::single_match)]
                    ShellReaction::ToggleFavorite => {
                        if !self.settings_open {
                            if let Some(state) = &self.app_state {
                                if state.has_search_evaluator() {
                                    if let Some(row) = snapshot.rows.get(snapshot.selection) {
                                        search::toggle_favorite(&row.id);
                                        state.set_search_evaluator(search::evaluator());
                                        toggled = true;
                                    }
                                }
                            }
                        }
                    }
                    ShellReaction::None => {}
                }
            }
            self.events_seen = snapshot.events.len();
            if toggled {
                // The re-registered evaluator moved the version; paint the
                // fresh snapshot (with the Favorites section) next frame.
                window.request_animation_frame();
            }
        }
        if snapshot.toasts.len() > self.toasts_mirrored {
            let now = self.toast_now_ms();
            for toast in &snapshot.toasts[self.toasts_mirrored..] {
                self.toast_manager.show(
                    hud::Toast::new_at(hud::ToastKind::Success, toast.message.clone(), now)
                        .with_ttl(30_000),
                );
                self.last_toast_text = toast.message.clone();
            }
            self.toasts_mirrored = snapshot.toasts.len();
        }
    }

    /// Shows one footer toast from desktop dispatch (DESK-02).
    ///
    /// Mirrors [`Self::sync_shell_state`]'s mirror: the toast lands in
    /// `toast_manager` (30 s TTL) and `last_toast_text` is the footer
    /// fallback after expiry.
    fn show_desktop_toast(&mut self, message: String, kind: hud::ToastKind) {
        let now = self.toast_now_ms();
        self.toast_manager
            .show(hud::Toast::new_at(kind, message.clone(), now).with_ttl(30_000));
        self.last_toast_text = message;
    }

    /// Cycles the Settings sidebar one page (DESK-02 desktop keys).
    fn cycle_settings_page(&mut self, forward: bool) {
        if let Some(view) = &self.settings {
            let current = view.state().model_snapshot().page;
            let pages = SettingsPage::ALL;
            let pos = pages.iter().position(|page| *page == current).unwrap_or(0);
            let next = if forward {
                (pos + 1) % pages.len()
            } else {
                (pos + pages.len() - 1) % pages.len()
            };
            view.state().select_page(pages[next]);
        }
    }

    /// Clipboard History sub-view keys (DESK-04B, CLIP-04/05).
    ///
    /// Desktop-only: only reached when `sub_view` is
    /// `ClipboardHistory`, so lab renders never see it.
    fn handle_clipboard_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        let clip_query = self
            .desktop
            .as_ref()
            .map(|desktop| desktop.clipboard.query.clone())
            .unwrap_or_default();
        let rows = clipboard_rows_for(exec, &clip_query);
        match action {
            DesktopKeyAction::Escape => {
                self.enter_root();
            }
            DesktopKeyAction::Activate => {
                let Some(desktop) = &self.desktop else {
                    return;
                };
                let Some(row) = rows.get(desktop.clipboard.selection) else {
                    cx.notify();
                    return;
                };
                let item = {
                    let guard = exec.lock().expect("desktop exec lock poisoned");
                    guard
                        .desktop_hooks
                        .as_ref()
                        .and_then(|hooks| {
                            hooks
                                .lock()
                                .expect("desktop hooks lock poisoned")
                                .clipboard_store()
                        })
                        .and_then(|store| {
                            store
                                .lock()
                                .expect("clipboard store lock poisoned")
                                .get(&row.id)
                                .ok()
                                .flatten()
                        })
                };
                let (target_hwnd, results) = {
                    let guard = exec.lock().expect("desktop exec lock poisoned");
                    (guard.target_hwnd, Arc::clone(&guard.paste_results))
                };
                match item
                    .map(|item| desktop_exec::paste_clipboard_item(&item, target_hwnd, results))
                {
                    Some(desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    }) => {
                        if !toast.is_empty() {
                            self.show_desktop_toast(toast, hud::ToastKind::Success);
                        }
                        if hide_launcher {
                            state.close();
                            hide_requested.store(true, Ordering::Relaxed);
                        }
                    }
                    Some(desktop_exec::ExecOutcome::Failed(err)) => {
                        self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
                    }
                    _ => {}
                }
            }
            DesktopKeyAction::Backspace => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.clipboard.pop_char();
                }
            }
            DesktopKeyAction::Up => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.clipboard.move_selection(-1, rows.len());
                }
            }
            DesktopKeyAction::Down => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.clipboard.move_selection(1, rows.len());
                }
            }
            DesktopKeyAction::Type(text) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.clipboard.push_text(text);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// File Search sub-view keys (DESK-04B, FILE-01..10).
    ///
    /// Desktop-only: only reached when `sub_view` is `FileSearch`.
    fn handle_file_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        match action {
            DesktopKeyAction::Escape => {
                self.enter_root();
            }
            DesktopKeyAction::Activate => {
                // Apply a result that landed since the last frame so the
                // row the user sees is the row that opens.
                if let Some(desktop) = &mut self.desktop {
                    desktop.files.poll();
                    if desktop.files.pending() {
                        cx.notify();
                        return;
                    }
                }
                let selected = self
                    .desktop
                    .as_ref()
                    .and_then(|desktop| desktop.files.selected().cloned());
                let Some(entry) = selected else {
                    cx.notify();
                    return;
                };
                match desktop_exec::open_file(&entry) {
                    desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } => {
                        self.show_desktop_toast(toast, hud::ToastKind::Success);
                        if hide_launcher {
                            state.close();
                            hide_requested.store(true, Ordering::Relaxed);
                        }
                    }
                    desktop_exec::ExecOutcome::Failed(err) => {
                        self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
                    }
                    _ => {}
                }
            }
            DesktopKeyAction::Backspace => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.files.pop_char();
                }
            }
            DesktopKeyAction::Up => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.files.move_selection(-1);
                }
            }
            DesktopKeyAction::Down => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.files.move_selection(1);
                }
            }
            DesktopKeyAction::Type(text) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.files.push_text(text);
                }
            }
            _ => {}
        }
        let _ = exec;
        cx.notify();
    }

    /// Desktop keyboard handling (DESK-02).
    ///
    /// Only attached when `desktop` is `Some` ([`Self::desktop`]), via
    /// `.track_focus(&desktop.focus)` and
    /// `.on_key_down(cx.listener(Self::handle_desktop_key_down))` on
    /// the root element in [`Render`], so lab renders never see it.
    /// Steps through [`desktop_shell::map_key_down`]: Escape closes
    /// actions / Settings / launcher, Enter dispatches the selected
    /// row through [`desktop_exec::execute_desktop_row`], printable
    /// text types, and the Ctrl chords map to actions / favorites /
    /// jumps.
    fn handle_desktop_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        let action = desktop_shell::map_key_down(&event.keystroke);
        let Some((state, exec, hide_requested, quit_requested, quick_ai)) =
            self.desktop.as_ref().map(|desktop| {
                (
                    Arc::clone(&desktop.state),
                    Arc::clone(&desktop.exec),
                    Arc::clone(&desktop.hide_requested),
                    Arc::clone(&desktop.quit_requested),
                    Arc::clone(&desktop.quick_ai),
                )
            })
        else {
            return;
        };
        let snapshot = state.snapshot();
        // DESK-03: inline Quick AI owns keys while active. Typing edits
        // the prompt, Backspace deletes, Enter dispatches async, and
        // Esc/Tab returns to root search. Root-search keys are untouched.
        if quick_ai.lock().expect("quick ai lock poisoned").is_active() {
            match action {
                DesktopKeyAction::Escape | DesktopKeyAction::QuickAi => {
                    quick_ai.lock().expect("quick ai lock poisoned").exit();
                    if let Some(desktop) = &mut self.desktop {
                        desktop.sub_view = desktop_shell::ActiveSubView::Root;
                    }
                    cx.notify();
                }
                DesktopKeyAction::Backspace => {
                    quick_ai.lock().expect("quick ai lock poisoned").pop_char();
                    cx.notify();
                }
                DesktopKeyAction::Type(text) => {
                    quick_ai
                        .lock()
                        .expect("quick ai lock poisoned")
                        .push_text(&text);
                    cx.notify();
                }
                DesktopKeyAction::Activate => {
                    desktop_shell::submit_quick_ai(Arc::clone(&quick_ai));
                    cx.notify();
                }
                _ => {}
            }
            return;
        }
        // DESK-04B: Clipboard History / File Search sub-views own keys
        // while active. Esc returns to root search; typing filters;
        // Up/Down select; Enter pastes (clipboard) or opens (files)
        // and hides the launcher.
        if self.active_sub_view() == desktop_shell::ActiveSubView::ClipboardHistory {
            self.handle_clipboard_key(&action, &state, &exec, &hide_requested, cx);
            return;
        }
        if self.active_sub_view() == desktop_shell::ActiveSubView::FileSearch {
            self.handle_file_key(&action, &state, &exec, &hide_requested, cx);
            return;
        }
        match action {
            DesktopKeyAction::QuickAi => {
                quick_ai
                    .lock()
                    .expect("quick ai lock poisoned")
                    .enter(&snapshot.query);
                if let Some(desktop) = &mut self.desktop {
                    desktop.sub_view = desktop_shell::ActiveSubView::QuickAi;
                }
                cx.notify();
            }

            DesktopKeyAction::Ignore => {}
            DesktopKeyAction::Escape => {
                if snapshot.actions_open {
                    let _ = state.press_key("ctrl+k");
                    cx.notify();
                } else if self.settings_open {
                    self.settings_open = false;
                    cx.notify();
                } else {
                    state.close();
                    hide_requested.store(true, Ordering::Relaxed);
                    cx.notify();
                }
            }
            DesktopKeyAction::Activate => {
                if self.settings_open {
                    cx.notify();
                    return;
                }
                let Some(row) = snapshot.rows.get(snapshot.selection).cloned() else {
                    cx.notify();
                    return;
                };
                // Quick AI row also opens the inline Quick AI shell
                // (Tab does the same from anywhere in root search).
                if row.id == "quick-ai" {
                    quick_ai
                        .lock()
                        .expect("quick ai lock poisoned")
                        .enter(&snapshot.query);
                    cx.notify();
                    return;
                }
                let outcome = {
                    let mut guard = exec.lock().expect("desktop exec lock poisoned");
                    desktop_exec::execute_desktop_row(&row.id, &snapshot.query, &mut guard)
                };
                match outcome {
                    desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } => {
                        self.show_desktop_toast(toast, hud::ToastKind::Success);
                        if hide_launcher {
                            state.close();
                            hide_requested.store(true, Ordering::Relaxed);
                        }
                        cx.notify();
                    }
                    desktop_exec::ExecOutcome::NeedsConfirm { toast } => {
                        self.show_desktop_toast(toast, hud::ToastKind::Info);
                        cx.notify();
                    }
                    desktop_exec::ExecOutcome::OpenSettings(page) => {
                        self.open_settings_route();
                        if let Some(page) = page {
                            if let Some(view) = &self.settings {
                                view.state().select_page(page);
                            }
                        }
                        cx.notify();
                    }
                    desktop_exec::ExecOutcome::OpenClipboardHistory => {
                        self.open_clipboard_history();
                        cx.notify();
                    }
                    desktop_exec::ExecOutcome::OpenFileSearch => {
                        self.open_file_search(&snapshot.query);
                        cx.notify();
                    }
                    desktop_exec::ExecOutcome::Quit => {
                        quit_requested.store(true, Ordering::Relaxed);
                        cx.notify();
                    }
                    desktop_exec::ExecOutcome::Failed(err) => {
                        self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
                        cx.notify();
                    }
                }
            }
            DesktopKeyAction::Backspace => {
                let _ = state.press_key("backspace");
                cx.notify();
            }
            DesktopKeyAction::Up | DesktopKeyAction::Down | DesktopKeyAction::ShiftTab => {
                if self.settings_open {
                    match action {
                        DesktopKeyAction::Up | DesktopKeyAction::ShiftTab => {
                            self.cycle_settings_page(false);
                        }
                        DesktopKeyAction::Down => {
                            self.cycle_settings_page(true);
                        }
                        _ => {}
                    }
                    cx.notify();
                } else {
                    let chord = match action {
                        DesktopKeyAction::Up => "up",
                        DesktopKeyAction::Down => "down",
                        DesktopKeyAction::ShiftTab => "shift+tab",
                        _ => "up",
                    };
                    let _ = state.press_key(chord);
                    cx.notify();
                }
            }
            DesktopKeyAction::ToggleActions => {
                let _ = state.press_key("ctrl+k");
                cx.notify();
            }
            DesktopKeyAction::OpenSettings => {
                self.open_settings_route();
                cx.notify();
            }
            DesktopKeyAction::ToggleFavorite => {
                if !self.settings_open {
                    if let Some(row) = snapshot.rows.get(snapshot.selection) {
                        let _ = search::toggle_favorite(&row.id);
                        let catalog = exec
                            .lock()
                            .expect("desktop exec lock poisoned")
                            .catalog
                            .clone();
                        state.set_search_evaluator(desktop_catalog::DesktopCatalog::evaluator(
                            catalog,
                        ));
                        let _ = state.snapshot();
                    }
                }
                cx.notify();
            }
            DesktopKeyAction::JumpTo(digit) => {
                let _ = state.press_key(&format!("ctrl+{digit}"));
                cx.notify();
            }
            DesktopKeyAction::Type(text) => {
                let _ = state.type_text(&text);
                cx.notify();
            }
        }
    }
}

/// What [`LauncherView::sync_shell_state`] does with one lab event.
///
/// Pure so the trigger table is unit-testable without a window: the
/// Settings route (CORE-22) fires on exactly two events, everything
/// else is ignored (in particular, no query text ever opens Settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShellReaction {
    /// Latch the Settings window (`Enter` on `Open Settings`, `Ctrl+,`).
    OpenSettings,
    /// Latch the Settings window on one page (`Enter` on a
    /// `settings:<page>` deep-link row, e.g. `settings:about`).
    OpenSettingsPage(SettingsPage),
    /// Toggle the selected row in the favorites manager (`Ctrl+F`).
    ToggleFavorite,
    /// No shell reaction.
    None,
}

fn reaction_for(kind: &str, detail: &str) -> ShellReaction {
    match (kind, detail) {
        ("action", "open-settings") | ("key", "ctrl+,") => ShellReaction::OpenSettings,
        ("key", "ctrl+f") => ShellReaction::ToggleFavorite,
        // Settings deep links (`settings:<page>` rows from
        // `settings_search_items`): `Enter` on e.g. `settings:about`
        // opens Settings on that page. Entry rows
        // (`settings:<page>/<entry>`) carry no page reaction — they are
        // searchable rows, not page links.
        ("action", detail) => {
            let page = detail
                .strip_prefix("settings:")
                .and_then(SettingsPage::from_id);
            match page {
                Some(page) => ShellReaction::OpenSettingsPage(page),
                None => ShellReaction::None,
            }
        }
        _ => ShellReaction::None,
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let paste_results = self
            .desktop
            .as_ref()
            .map(|desktop| {
                let exec = desktop.exec.lock().expect("desktop exec lock poisoned");
                let mut results = exec.paste_results.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *results)
            })
            .unwrap_or_default();
        for result in paste_results {
            match result {
                Ok(toast) => self.show_desktop_toast(toast, hud::ToastKind::Success),
                Err(err) => {
                    self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure)
                }
            }
        }
        if !self.glass_attempted {
            if glass::try_apply_glass().is_some() {
                self.glass_applied = true;
                self.glass_attempted = true;
            } else if glass::find_glass_window().is_some() {
                // An HWND was present but the DWM calls failed: latch
                // once per window instead of spinning on every frame.
                self.glass_attempted = true;
            }
            // No HWND yet (headless / window not created): retry next frame.
        }
        // DESK-02: interactive keys attach only in desktop mode. Lab
        // (`with_app_state`) and standalone (`new`) keep the plain glass
        // root so layout dumps and ui-lint nodes never change.
        let root = glass::glass_root();
        let root = if let Some(desktop) = &self.desktop {
            let listener = cx.listener(Self::handle_desktop_key_down);
            root.track_focus(&desktop.focus).on_key_down(listener)
        } else {
            root
        };
        let snapshot = self.snapshot_for_render();
        if !snapshot.visible {
            // Closed launcher: the bare window (the dump does the same).
            // Closing also exits the Settings route, so the next open
            // always starts on the root shell.
            self.settings_open = false;
            return root;
        }
        self.sync_shell_state(&snapshot, window);
        // DESK-03: inline Quick AI replaces the shell while active.
        // Checked before Settings so Esc/Tab there still returns cleanly.
        if let Some(desktop) = &self.desktop {
            let qa = desktop.quick_ai.lock().expect("quick ai lock poisoned");
            if qa.is_active() {
                if qa.pending {
                    window.request_animation_frame();
                }
                drop(qa);
                return root.child(quick_ai_shell(Arc::clone(&desktop.quick_ai)));
            }
        }
        // DESK-04B: Clipboard History / File Search replace the shell
        // while active (desktop-only, like Quick AI above).
        if let Some(desktop) = &mut self.desktop {
            match desktop.sub_view {
                desktop_shell::ActiveSubView::ClipboardHistory => {
                    let rows = clipboard_rows_for(&desktop.exec, &desktop.clipboard.query);
                    let query = desktop.clipboard.query.clone();
                    let selection = desktop.clipboard.selection;
                    return root.child(clipboard_shell(rows, &query, selection));
                }
                desktop_shell::ActiveSubView::FileSearch => {
                    // FILE-01..10: the hits arrive from a background
                    // worker. Apply whatever landed and keep requesting
                    // frames while the current query is still running,
                    // so results paint the instant they arrive instead
                    // of waiting for the next input event.
                    desktop.files.poll();
                    if desktop.files.pending() {
                        window.request_animation_frame();
                    }
                    let hits = desktop.files.hits.clone();
                    let query = desktop.files.query.clone();
                    let selection = desktop.files.selection;
                    let pending = desktop.files.pending();
                    return root.child(file_shell(hits, &query, selection, pending));
                }
                desktop_shell::ActiveSubView::Root | desktop_shell::ActiveSubView::QuickAi => {}
            }
        }
        if self.settings_open {
            if let Some(view) = &self.settings {
                return root.child(settings::settings_shell(view.state()));
            }
        }
        if snapshot
            .rows
            .iter()
            .filter(|row| row.tag == "Application")
            .any(|row| app_icons::get(&row.id).1)
        {
            window.request_animation_frame();
        }
        if window_mode::effective_mode(&self.window_mode, snapshot.query.is_empty())
            == window_mode::WindowMode::Compact
        {
            return root.child(compact_shell(&snapshot));
        }
        let toast_text = {
            self.toast_manager.tick(self.toast_now_ms());
            self.toast_manager
                .current(self.toast_now_ms())
                .map(|toast| toast.title.clone())
                .unwrap_or_else(|| self.last_toast_text.clone())
        };
        let desktop_state = self
            .desktop
            .as_ref()
            .map(|desktop| Arc::clone(&desktop.state));
        root.child(root_shell(snapshot, &toast_text, desktop_state))
    }
}

/// The `Ctrl+K` action panel overlay (SRCH-10): the selected row's
/// contextual actions in definition order (primary first, so `Enter`
/// works before anything is typed), each with its shortcut chip.
/// Sub-menus carry a `›` marker. The item comes from the unified
/// catalog by row id; fixture rows (legacy labs) fall back to a
/// `SearchItem` built from the row itself.
fn action_panel(snapshot: &StateSnapshot) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let header_style = &tokens.type_.section_header;
    let title_style = &tokens.type_.row_title;
    let tag_style = &tokens.type_.type_tag;
    let row_height = layout.row_height;
    let Some(row) = snapshot.rows.get(snapshot.selection) else {
        return div();
    };
    let item = search::catalog_item_by_id(&row.id).unwrap_or_else(|| {
        zug_search::SearchItem::new(
            row.id.clone(),
            row.title.clone(),
            search::kind_for_tag(&row.tag),
        )
        .subtitle(row.subtitle.clone())
    });
    let actions = zug_search::actions::actions_for_item(&item);
    let ranked = zug_search::rank_actions(&actions, "");
    let mut panel = div()
        .absolute()
        .top(px(layout.search_bar_height + layout.spacing[3]))
        .right(px(layout.spacing[3]))
        // ~48% of the token window width (360 px of 750).
        .w(px(layout.window_width * 0.48))
        .flex()
        .flex_col()
        .rounded(px(layout.window_radius))
        // The denser window tint painted twice: there is no solid card
        // token, so two token-pure layers (80% over 80% ≈ 96%) keep
        // the list from bleeding through the overlay.
        .bg(gpui_color(tokens.color.window_tint_compact))
        .px(px(layout.spacing[3]))
        .py(px(layout.spacing[2]))
        .gap(px(layout.spacing[0]))
        .overflow_hidden();
    // Second tint layer, filling the card under the content: 80% over
    // 80% ≈ 96% opacity, so list text stops bleeding through. There is
    // no solid card token, so this is the token-pure near-solid card.
    panel = panel.child(
        div()
            .absolute()
            .size_full()
            .rounded(px(layout.window_radius))
            .bg(gpui_color(tokens.color.window_tint_compact)),
    );
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[2]))
            .child(
                div()
                    .text_size(px(header_style.size))
                    .font_weight(FontWeight(header_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child("Actions"),
            )
            .child(
                div()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .truncate()
                    .child(row.title.clone()),
            ),
    );
    for (index, ranked_action) in ranked.iter().take(12).enumerate() {
        let action = &ranked_action.action;
        let title = if action.children.is_empty() {
            action.title.clone()
        } else {
            format!("{}  ›", action.title)
        };
        let mut entry = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[2]))
            .h(px(row_height))
            .px(px(layout.spacing[1]))
            .rounded(px(layout.row_radius))
            .child(
                div()
                    .flex_1()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(title),
            )
            .child(
                div()
                    .px(px(layout.spacing[1]))
                    .rounded(px(layout.row_radius))
                    .bg(gpui_color(tokens.color.tag_bg))
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(tag_style.weight as f32))
                    .text_color(gpui_color(tokens.color.tag_text))
                    .child(action.shortcut_label()),
            );
        if index == 0 {
            // The primary action is the `Enter` target.
            entry = entry.bg(gpui_color(tokens.color.accent_soft));
        }
        panel = panel.child(entry);
    }
    panel
}

/// The token root shell over the glass: search bar, divider, list,
/// divider, footer. Full-size relative column so it paints above the
/// absolute glass layers. When `Ctrl+K` opened the action panel
/// (`snapshot.actions_open`), the panel overlays the list.
///
/// `desktop_state` is `Some` only in `LauncherView::desktop` mode:
/// rows get their click handler from it (never in lab).
fn root_shell(
    snapshot: StateSnapshot,
    toast_text: &str,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let selected_row = snapshot.rows.get(snapshot.selection);
    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(search_bar(&snapshot))
        .child(divider())
        .child(result_list(&snapshot, desktop_state))
        .child(divider())
        .child(footer(toast_text, selected_row));
    if snapshot.actions_open {
        shell = shell.child(action_panel(&snapshot));
    }
    shell
}

/// The compact bar ([`window_mode::WindowMode::Compact`] on an empty
/// query, CORE-22 `compact_mode`): the search bar plus the favorites
/// strip when compact carries one. The window stays 750×474, so the
/// bar paints at the top over the glass; typing switches back to the
/// full [`root_shell`].
fn compact_shell(snapshot: &StateSnapshot) -> impl IntoElement {
    let mut shell = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(search_bar(snapshot));
    if let Some(strip) = favorites_strip_element() {
        shell = shell.child(strip);
    }
    shell
}

/// The 44 px favorites strip for the compact bar (SRCH-04 §5.2):
/// pinned rows in `FavoriteManager` order with `Ctrl+1..9` chips.
/// `None` when nothing is pinned — an empty strip is never painted.
fn favorites_strip_element() -> Option<impl IntoElement> {
    let ids = search::favorite_ids();
    if ids.is_empty() {
        return None;
    }
    let strip = window_mode::FavoritesStrip::new(
        ids.iter()
            .map(|id| {
                let title = search::catalog_item_by_id(id)
                    .map(|item| item.title)
                    .unwrap_or_else(|| id.clone());
                window_mode::Favorite::new(id.clone(), title)
            })
            .collect(),
    );
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let mut element = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(window_mode::favorites_strip_height(true)))
        .px(px(layout.spacing[3]));
    for (index, favorite) in strip.favorites().iter().enumerate() {
        let digit = window_mode::shortcut_digit(index).unwrap_or(0);
        element = element.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[0]))
                .child(
                    div()
                        .text_size(px(style.size))
                        .font_weight(FontWeight(style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .truncate()
                        .child(favorite.title.clone()),
                )
                .child(
                    div()
                        .text_size(px(style.size))
                        .font_weight(FontWeight(style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child(format!("Ctrl+{digit}")),
                ),
        );
    }
    Some(element)
}

/// Zugspitze glyph (DESK-03): the crisp embedded SVG, tinted accent.
///
/// The asset source (`assets::ZugAssets`) is registered in `main.rs`;
/// headless unit tests paint a sized empty element instead — still no
/// fallback letter box anywhere.
fn zug_glyph(size_px: f32) -> impl IntoElement {
    svg()
        .path(crate::assets::GLYPH_PATH)
        .size(px(size_px))
        .text_color(gpui_color(Tokens::get().color.accent))
}

/// Glacier-blue cursor caret: 2×20 px `accent` bar (DESK-03).
fn caret() -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .w(px(tokens.layout.spacing[0] / 2.0))
        .h(px(tokens.layout.logo_size))
        .rounded(px(glass::hairline_thickness()))
        .bg(gpui_color(tokens.color.accent))
}

/// Crisp keycap badge (`kbd_bg`, 1 px `kbd_border`, 6 px radius).
fn kbd_chip(label: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.type_tag;
    div()
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[0]))
        .rounded(px(6.0))
        .bg(gpui_color(tokens.color.kbd_bg))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(tokens.color.kbd_border))
        .text_size(px(style.size))
        .font_weight(FontWeight(style.weight as f32))
        .text_color(gpui_color(tokens.color.text_secondary))
        .child(label.to_owned())
}

/// 56 px search bar: glyph, query with caret, Quick AI hint + Tab chip.
fn search_bar(snapshot: &StateSnapshot) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let (text, color) = if snapshot.query.is_empty() {
        (tokens.type_.placeholder.clone(), tokens.color.text_tertiary)
    } else {
        (snapshot.query.clone(), tokens.color.text_primary)
    };
    let text_div = div()
        .text_size(px(input.size))
        .font_weight(FontWeight(input.weight as f32))
        .text_color(gpui_color(color))
        .truncate()
        .child(text);
    let mut input_row = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .gap(px(layout.spacing[0]))
        .overflow_hidden();
    if snapshot.query.is_empty() {
        input_row = input_row.child(caret()).child(text_div);
    } else {
        input_row = input_row.child(text_div).child(caret());
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.search_bar_height))
        .px(px(layout.spacing[3]))
        .child(zug_glyph(layout.logo_size))
        .child(input_row)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .text_size(px(tokens.type_.row_subtitle.size))
                .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child("Quick AI")
                .child(kbd_chip("Tab")),
        )
}

/// 1 px divider under the search bar and above the footer.
fn divider() -> impl IntoElement {
    div()
        .h(px(glass::hairline_thickness()))
        .bg(gpui_color(Tokens::get().color.divider))
}

/// Sectioned result list: one header per group, 40 px rows.
fn result_list(
    snapshot: &StateSnapshot,
    desktop_state: Option<Arc<LabAppState>>,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut list = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(layout.spacing[0]))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_hidden();
    if snapshot.rows.is_empty() {
        let title = snapshot
            .sections
            .first()
            .map(|section| section.title.clone())
            .unwrap_or_else(|| "Commands".to_owned());
        return list.child(section_header(&title)).child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(layout.row_height))
                .child(
                    div()
                        .text_size(px(tokens.type_.row_subtitle.size))
                        .font_weight(FontWeight(tokens.type_.row_subtitle.weight as f32))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child("No results"),
                ),
        );
    }
    let mut index = 0_usize;
    if snapshot.sections.len() <= 1 {
        let title = snapshot
            .sections
            .first()
            .map(|section| section.title.clone())
            .unwrap_or_else(|| "Commands".to_owned());
        list = list.child(section_header(&title));
        for row in &snapshot.rows {
            list = list.child(list_row(
                row,
                index,
                index == snapshot.selection,
                &snapshot.query,
                desktop_state.clone(),
            ));
            index += 1;
        }
        return list;
    }
    // Multi-section snapshot: rows arrive grouped, so a header opens
    // whenever the row's section changes. A leading `favorites` section
    // (SRCH-04) does not follow from the row tags — its rows keep the
    // tags of their kinds — so its rows are the manager's ids in
    // snapshot order, rendered first under the `Favorites` header.
    // (Favorite rows arrive grouped at the front, so one pass suffices.)
    let favorite_ids = search::favorite_ids();
    let favorites_section = snapshot
        .sections
        .iter()
        .any(|section| section.id == "favorites");
    let mut current: Option<String> = None;
    for row in &snapshot.rows {
        let title = if favorites_section && favorite_ids.contains(&row.id) {
            "Favorites".to_owned()
        } else {
            search::section_for_tag(&row.tag).1
        };
        if current.as_deref() != Some(title.as_str()) {
            list = list.child(section_header(&title));
            current = Some(title);
        }
        list = list.child(list_row(
            row,
            index,
            index == snapshot.selection,
            &snapshot.query,
            desktop_state.clone(),
        ));
        index += 1;
    }
    list
}

/// `section_header` type token as a header line.
fn section_header(title: &str) -> impl IntoElement {
    let tokens = Tokens::get();
    let style = &tokens.type_.section_header;
    div()
        .px(px(tokens.layout.spacing[2]))
        .py(px(tokens.layout.spacing[0]))
        .text_size(px(style.size))
        .font_weight(FontWeight(style.weight as f32))
        .text_color(gpui_color(tokens.color.text_tertiary))
        .child(title.to_owned())
}

/// Subtle category glyph for rows without a real app icon.
///
/// Pure so the glyph table is unit-testable: quicklinks point out,
/// Settings gears, apps tile — never a raw initial letter.
fn category_glyph(row: &Row) -> &'static str {
    if row.id.starts_with("quicklink:") {
        "\u{2197}"
    } else if row.id.starts_with("settings:") || row.tag == "Windows Settings" {
        "\u{2699}"
    } else if row.tag == "Application" {
        "\u{25A3}"
    } else {
        "\u{203A}"
    }
}

/// Desktop-only click: selects the row in the shared state.
///
/// `None` in lab/standalone (handler never attached), so lab layout
/// dumps and ui-lint keep the rows non-interactive.
fn with_desktop_click(
    row_div: Div,
    desktop_state: &Option<Arc<LabAppState>>,
    index: usize,
) -> gpui::Stateful<Div> {
    // Identical element identity in both branches; only the desktop
    // branch attaches the mouse handler (never in lab).
    if let Some(state) = desktop_state.as_ref() {
        let state = Arc::clone(state);
        row_div
            .id(("zug-row", index))
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                let _ = state.select(index);
            })
    } else {
        row_div.id(("zug-row", index))
    }
}

/// One list row: the live calculator card for `Calculator` rows
/// (CALC-01..04), a regular row otherwise.
fn list_row(
    row: &Row,
    index: usize,
    selected: bool,
    query: &str,
    desktop_state: Option<Arc<LabAppState>>,
) -> gpui::Stateful<Div> {
    if row.tag == "Calculator" {
        with_desktop_click(calculator_card(row, selected, query), &desktop_state, index)
    } else {
        with_desktop_click(result_row(row, selected, query), &desktop_state, index)
    }
}

/// The live calculator card (CALC-01..04): the query on top, the
/// answer large, and `Enter to copy` / `Ctrl+Enter to paste` hints plus
/// the `Calculator` tag at the right. Re-derived from the query on
/// every frame via `CalResult::to_card`, so the snapshot's routing row
/// and this card can never disagree. If the engine refuses the query
/// (the routing row exists but nothing evaluates), the routing text
/// renders in the card shape instead of a broken answer.
fn calculator_card(row: &Row, selected: bool, query: &str) -> Div {
    let calc_card = match zug_calc::Calculator::new().evaluate(query) {
        Ok(result) => result.to_card(),
        Err(_) => zug_calc::CalcCard {
            query: query.to_owned(),
            result: row.subtitle.clone(),
            copy_text: String::new(),
            paste_text: String::new(),
            enter_hint: "Enter to copy".to_owned(),
            ctrl_enter_hint: "Ctrl+Enter to paste".to_owned(),
            tag: "Calculator".to_owned(),
        },
    };
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let input = &tokens.type_.search_input;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let mut card = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[2]))
        .h(px(layout.row_height * 2.0))
        .px(px(layout.spacing[1]))
        .rounded(px(layout.row_radius));
    if selected {
        card = card.bg(gpui_color(tokens.color.accent_soft));
    }
    card.child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .truncate()
                    .child(calc_card.query.clone()),
            )
            .child(
                div()
                    .text_size(px(input.size))
                    .font_weight(FontWeight(input.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(calc_card.result.clone()),
            ),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(layout.spacing[0]))
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .child(calc_card.enter_hint.clone()),
            )
            .child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .child(calc_card.ctrl_enter_hint.clone()),
            ),
    )
    .child(
        div()
            .text_size(px(tag_style.size))
            .font_weight(FontWeight(tag_style.weight as f32))
            .text_color(gpui_color(tokens.color.text_tertiary))
            .child(calc_card.tag.clone()),
    )
}

/// One 40 px result row: single horizontal line (DESK-03, Raycast
/// parity) — icon, `Title` + inline `Subtitle`, unboxed type label.
///
/// When the whole query is an exact alias of this row (SRCH-06), the
/// alias badge renders inline after the subtitle — the display alias
/// the user typed, like Raycast's alias tag.
fn result_row(row: &Row, selected: bool, query: &str) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let mut row_div = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .h(px(layout.row_height))
        .px(px(layout.spacing[2]))
        .mx(px(layout.spacing[1]))
        .rounded(px(layout.row_radius));
    if selected {
        row_div = row_div.bg(gpui_color(tokens.color.accent_soft));
    }
    let mut icon = div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(layout.row_icon))
        .rounded(px(6.0))
        .bg(gpui_color(tokens.color.tag_bg));
    if row.tag == "Application" {
        if let Some(image) = app_icons::get(&row.id).0 {
            icon = icon.child(img(image).size(px(layout.row_icon)));
        } else {
            icon = icon.child(
                div()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_secondary))
                    .child(category_glyph(row)),
            );
        }
    } else {
        icon = icon.child(
            div()
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child(category_glyph(row)),
        );
    }
    row_div.child(icon).child(result_middle(row, query)).child(
        div()
            .flex_shrink_0()
            .text_size(px(tag_style.size))
            .font_weight(FontWeight(tag_style.weight as f32))
            .text_color(gpui_color(tokens.color.text_tertiary))
            .child(row.tag.clone()),
    )
}

/// The result-row middle (DESK-03): `Title` + inline `Subtitle` on
/// ONE line, plus the alias badge when the whole query is an exact
/// alias of this row (SRCH-06).
///
/// The redundant `Application` subtitle on apps is omitted — the
/// title carries the row; repeating the kind under it is noise.
fn result_middle(row: &Row, query: &str) -> Div {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let mut line = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .flex_1()
        .overflow_hidden()
        .child(
            div()
                .text_size(px(title_style.size))
                .font_weight(FontWeight(title_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_primary))
                .truncate()
                .child(row.title.clone()),
        );
    let redundant_app = row.tag == "Application" && row.subtitle == "Application";
    if !redundant_app {
        line = line.child(
            div()
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_tertiary))
                .truncate()
                .child(row.subtitle.clone()),
        );
    }
    if let Some(alias) = search::alias_badge(&row.id, query) {
        line = line.child(
            div()
                .flex_shrink_0()
                .px(px(layout.spacing[0]))
                .rounded(px(layout.row_radius))
                .bg(gpui_color(tokens.color.tag_bg))
                .text_size(px(tag_style.size))
                .font_weight(FontWeight(tag_style.weight as f32))
                .text_color(gpui_color(tokens.color.accent))
                .child(alias),
        );
    }
    line
}

/// Primary action label for the footer, from the selected row.
///
/// Pure so the label table is unit-testable headlessly.
fn primary_action_label(row: Option<&Row>) -> &'static str {
    match row {
        Some(row) if row.tag == "Calculator" => "Copy Answer",
        Some(row) if row.id.starts_with("settings:") || row.tag == "Windows Settings" => {
            "Open Settings"
        }
        Some(row) if row.id == "quick-ai" => "Ask AI",
        Some(row) if row.tag == "Application" => "Open Application",
        Some(row) if row.id.starts_with("quicklink:") => "Open Quicklink",
        Some(row) if row.id.starts_with("window-") => "Move Window",
        Some(_) => "Open Command",
        None => "Open",
    }
}

/// The 40 px footer: toast/context left, actions right.
///
/// `toast_text` is the HUD `ToastManager`'s current toast (or the last
/// mirrored snapshot toast, or `Ready`), threaded from the view so the
/// manager stays the single footer source.
fn footer(toast_text: &str, selected_row: Option<&Row>) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let label = primary_action_label(selected_row);
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(layout.spacing[2]))
        .h(px(layout.footer_height))
        .px(px(layout.spacing[3]))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .child(zug_glyph(layout.logo_size))
                .child(
                    div()
                        .text_size(px(style.size))
                        .font_weight(FontWeight(style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .truncate()
                        .child(toast_text.to_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap(px(layout.spacing[1]))
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child(label)
                .child(kbd_chip("\u{21B5}"))
                .child("|")
                .child("Actions")
                .child(kbd_chip("Ctrl"))
                .child(kbd_chip("K")),
        )
}

/// Clipboard rows for the live store behind `exec` (empty when no
/// store is open — lab/standalone — so the sub-view renders an
/// empty list instead of panicking).
fn clipboard_rows_for(
    exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
    query: &str,
) -> Vec<desktop_shell::ClipboardRow> {
    let store = {
        let guard = exec.lock().expect("desktop exec lock poisoned");
        guard.desktop_hooks.as_ref().and_then(|hooks| {
            hooks
                .lock()
                .expect("desktop hooks lock poisoned")
                .clipboard_store()
        })
    };
    let Some(store) = store else {
        return Vec::new();
    };
    let store_guard = store.lock().expect("clipboard store lock poisoned");
    desktop_shell::clipboard_rows(&store_guard, query)
}

/// Shared inline sub-view shell (DESK-04B): `<- Title` header,
/// search bar with placeholder, rows and an action footer. All
/// token colours/sizes. `rows` are `(title, subtitle, tag)`;
/// `empty_label` is what the list shows when there are no rows (a
/// pending background search says so instead of claiming no results).
fn subview_shell(
    title: &str,
    placeholder: &str,
    query: &str,
    rows: &[(String, String, String)],
    selection: usize,
    action_label: &str,
    empty_label: &str,
) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let tag_style = &tokens.type_.type_tag;
    let input = &tokens.type_.search_input;
    let (text, color) = if query.is_empty() {
        (placeholder.to_owned(), tokens.color.text_tertiary)
    } else {
        (query.to_owned(), tokens.color.text_primary)
    };
    let mut list = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(px(layout.spacing[0]))
        .px(px(layout.spacing[1]))
        .py(px(layout.spacing[1]))
        .overflow_hidden();
    if rows.is_empty() {
        list = list.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(layout.row_height))
                .child(
                    div()
                        .text_size(px(subtitle_style.size))
                        .font_weight(FontWeight(subtitle_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_tertiary))
                        .child(empty_label.to_owned()),
                ),
        );
    }
    for (index, (row_title, row_subtitle, row_tag)) in rows.iter().enumerate() {
        let mut row_div = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[1]))
            .h(px(layout.row_height))
            .px(px(layout.spacing[2]))
            .mx(px(layout.spacing[1]))
            .rounded(px(layout.row_radius))
            .child(
                div()
                    .flex_1()
                    .text_size(px(title_style.size))
                    .font_weight(FontWeight(title_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_primary))
                    .truncate()
                    .child(row_title.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(subtitle_style.size))
                    .font_weight(FontWeight(subtitle_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .truncate()
                    .child(row_subtitle.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(tag_style.size))
                    .font_weight(FontWeight(tag_style.weight as f32))
                    .text_color(gpui_color(tokens.color.text_tertiary))
                    .child(row_tag.clone()),
            );
        if index == selection {
            row_div = row_div.bg(gpui_color(tokens.color.accent_soft));
        }
        list = list.child(row_div);
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(
                    div()
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(title_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(format!("<- {title}")),
                ),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(zug_glyph(layout.logo_size))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(input.size))
                        .font_weight(FontWeight(input.weight as f32))
                        .text_color(gpui_color(color))
                        .truncate()
                        .child(text),
                ),
        )
        .child(divider())
        .child(list)
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .h(px(layout.footer_height))
                .px(px(layout.spacing[3]))
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child(action_label.to_owned())
                .child(kbd_chip("Enter"))
                .child("|")
                .child("Back")
                .child(kbd_chip("Esc")),
        )
}

/// Clipboard History shell (DESK-04B, CLIP-04): `Search clipboard
/// history...`, preview + kind + source app per row. `Enter` pastes
/// the selected item, `Esc` returns to root search.
fn clipboard_shell(
    rows: Vec<desktop_shell::ClipboardRow>,
    query: &str,
    selection: usize,
) -> impl IntoElement {
    let display: Vec<(String, String, String)> = rows
        .into_iter()
        .map(|row| {
            let kind = row
                .subtitle
                .rsplit(" | ")
                .next()
                .unwrap_or("Text")
                .to_owned();
            (row.title, row.subtitle, kind)
        })
        .collect();
    subview_shell(
        "Clipboard History",
        "Search clipboard history...",
        query,
        &display,
        selection,
        "Paste",
        "No results",
    )
}

/// File Search shell (DESK-04B, FILE-01..10): `Search files (or
/// ext:rs, kind:doc)...`, file name + parent dir per row. `Enter`
/// opens the selected file, `Esc` returns to root search. `pending`
/// says whether the background search for this query is still running,
/// so an empty list reads `Searching...` instead of `No results`.
fn file_shell(
    hits: Vec<zug_index::entry::FileEntry>,
    query: &str,
    selection: usize,
    pending: bool,
) -> impl IntoElement {
    let display: Vec<(String, String, String)> = hits
        .into_iter()
        .map(|entry| {
            let tag = if entry.is_dir() { "Folder" } else { "File" }.to_owned();
            (entry.file_name(), entry.parent_dir(), tag)
        })
        .collect();
    let empty_label = if pending {
        "Searching..."
    } else {
        "No results"
    };
    subview_shell(
        "Search Files",
        "Search files (or ext:rs, kind:doc)...",
        query,
        &display,
        selection,
        "Open",
        empty_label,
    )
}

/// Leaves inline Quick AI, if it is active. Sub-view switches go
/// through this so a stale `active` flag can never paint the Quick AI
/// prompt over the view the user asked for.
fn exit_quick_ai(desktop: &desktop_shell::DesktopShell) {
    let mut quick_ai = desktop.quick_ai.lock().expect("quick ai lock poisoned");
    if quick_ai.is_active() {
        quick_ai.exit();
    }
}

/// Crisp inline Quick AI shell (DESK-03): Tab-entered view.
///
/// Header "<- Quick AI" + model badge, prompt bar with caret, a
/// message/response card (or BYOK setup prompt), and the
/// "Ask AI [Enter] | Back [Esc]" footer. All token colours/sizes.
fn quick_ai_shell(shared: Arc<Mutex<desktop_shell::QuickAiState>>) -> impl IntoElement {
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let (prompt, status, model_label) = {
        let guard = shared.lock().expect("quick ai lock poisoned");
        let status = if guard.status.is_empty() {
            "Add your AI key in Settings, then press Enter to ask.".to_owned()
        } else {
            guard.status.clone()
        };
        (guard.prompt.clone(), status, guard.model_label())
    };
    let (prompt_text, prompt_color) = if prompt.is_empty() {
        ("Ask AI...".to_owned(), tokens.color.text_tertiary)
    } else {
        (prompt.clone(), tokens.color.text_primary)
    };
    let input = &tokens.type_.search_input;
    let title_style = &tokens.type_.row_title;
    let subtitle_style = &tokens.type_.row_subtitle;
    let mut prompt_row = div()
        .flex()
        .flex_1()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[0]))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(input.size))
                .font_weight(FontWeight(input.weight as f32))
                .text_color(gpui_color(prompt_color))
                .truncate()
                .child(prompt_text),
        );
    if !prompt.is_empty() {
        prompt_row = prompt_row.child(caret());
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(
                    div()
                        .text_size(px(title_style.size))
                        .font_weight(FontWeight(title_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child("<- Quick AI"),
                )
                .child(
                    div()
                        .px(px(layout.spacing[1]))
                        .py(px(layout.spacing[0]))
                        .rounded(px(6.0))
                        .bg(gpui_color(tokens.color.kbd_bg))
                        .border(px(glass::hairline_thickness()))
                        .border_color(gpui_color(tokens.color.kbd_border))
                        .text_size(px(subtitle_style.size))
                        .font_weight(FontWeight(subtitle_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_secondary))
                        .child(model_label),
                ),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[2]))
                .h(px(layout.search_bar_height))
                .px(px(layout.spacing[3]))
                .child(zug_glyph(layout.logo_size))
                .child(prompt_row),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .gap(px(layout.spacing[1]))
                .px(px(layout.spacing[3]))
                .py(px(layout.spacing[2]))
                .overflow_hidden()
                .child(
                    div()
                        .px(px(layout.spacing[2]))
                        .py(px(layout.spacing[2]))
                        .rounded(px(layout.row_radius))
                        .bg(gpui_color(tokens.color.accent_soft))
                        .text_size(px(subtitle_style.size))
                        .font_weight(FontWeight(subtitle_style.weight as f32))
                        .text_color(gpui_color(tokens.color.text_primary))
                        .child(status),
                ),
        )
        .child(divider())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout.spacing[1]))
                .h(px(layout.footer_height))
                .px(px(layout.spacing[3]))
                .text_size(px(subtitle_style.size))
                .font_weight(FontWeight(subtitle_style.weight as f32))
                .text_color(gpui_color(tokens.color.text_secondary))
                .child("Ask AI")
                .child(kbd_chip("Enter"))
                .child("|")
                .child("Back")
                .child(kbd_chip("Esc")),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[test]
    fn window_options_use_the_token_geometry() {
        let cx = TestAppContext::single();
        let options = cx.update(|cx| window_options(cx));
        let bounds = options
            .window_bounds
            .expect("bootstrap window has explicit bounds")
            .get_bounds();

        assert_eq!(bounds.size.width, px(750.0));
        assert_eq!(bounds.size.height, px(474.0));
        assert_eq!(
            bounds.size.width,
            px(Tokens::get().layout.window_width),
            "width must come from the token file"
        );
        assert_eq!(bounds.size.height, px(Tokens::get().layout.window_height));
        assert_eq!(
            options.window_background,
            WindowBackgroundAppearance::Transparent
        );
        assert!(!options.is_resizable);
        assert_eq!(
            options
                .titlebar
                .as_ref()
                .and_then(|titlebar| titlebar.title.as_ref().map(ToString::to_string)),
            Some(WINDOW_TITLE.to_owned())
        );
    }

    #[test]
    fn launcher_window_opens_at_750_by_474() {
        let mut cx = TestAppContext::single();
        let options = cx.update(|cx| window_options(cx));
        let handle = cx
            .update(|cx| cx.open_window(options, |_, cx| cx.new(|_| LauncherView::new())))
            .expect("open the bootstrap window headlessly");

        let bounds = handle
            .update(&mut cx, |_, window, _| window.bounds())
            .expect("read the opened window bounds");

        assert_eq!(bounds.size.width, px(750.0));
        assert_eq!(bounds.size.height, px(474.0));
    }

    #[test]
    fn glass_colours_come_from_the_token_file() {
        let view = LauncherView::new();
        let tokens = Tokens::get();

        assert_eq!(view.background(), tokens.color.window_tint);
        assert_eq!(view.border(), tokens.color.glass_border);
        assert_eq!(view.radius(), tokens.layout.window_radius);
        assert_eq!(gpui_color(view.background()), gpui::rgba(0x060A_16B8));
    }

    #[test]
    fn launcher_starts_without_the_glass_backdrop_applied() {
        let view = LauncherView::new();
        assert!(!view.glass_applied());
        assert!(!view.glass_attempted());
        assert!(view.app_state().is_none());
        assert_eq!(view.background(), glass::window_tint());
        assert_eq!(view.border(), glass::glass_border());
        assert_eq!(view.radius(), glass::window_radius());
        // The hairline is token-derived: spacing[0] / lint.grid.
        assert_eq!(
            glass::hairline_thickness(),
            Tokens::get().layout.spacing[0] / Tokens::get().lint.grid
        );
    }

    #[test]
    fn lab_view_shares_the_pipe_state() {
        let state = Arc::new(LabAppState::new());
        let view = LauncherView::with_app_state(Arc::clone(&state));
        assert!(view.app_state().is_some());
        state.open();
        state.type_text("hdr").expect("type hdr");
        assert_eq!(
            state.snapshot().rows.first().map(|row| row.id.as_str()),
            Some("toggle-hdr")
        );
    }

    #[test]
    fn settings_route_fires_on_open_settings_enter_and_ctrl_comma_only() {
        // CORE-22: the route is `Enter` on Open Settings or `Ctrl+,` —
        // never on query text (that is what keeps lab selftests green).
        assert_eq!(
            reaction_for("action", "open-settings"),
            ShellReaction::OpenSettings
        );
        assert_eq!(reaction_for("key", "ctrl+,"), ShellReaction::OpenSettings);
        assert_eq!(reaction_for("key", "ctrl+f"), ShellReaction::ToggleFavorite);
        // Settings deep links latch the window on the linked page.
        assert_eq!(
            reaction_for("action", "settings:about"),
            ShellReaction::OpenSettingsPage(SettingsPage::About)
        );
        assert_eq!(
            reaction_for("action", "settings:launcher"),
            ShellReaction::OpenSettingsPage(SettingsPage::Launcher)
        );
        // Entry rows and unknown pages never deep-link.
        assert_eq!(
            reaction_for("action", "settings:launcher/hotkey"),
            ShellReaction::None
        );
        assert_eq!(reaction_for("action", "settings:nope"), ShellReaction::None);
        // Typing and launching anything else must not open Settings.
        assert_eq!(reaction_for("action", "toggle-hdr"), ShellReaction::None);
        assert_eq!(reaction_for("key", "enter"), ShellReaction::None);
        assert_eq!(reaction_for("key", "ctrl+k"), ShellReaction::None);
        assert_eq!(reaction_for("type", "settings"), ShellReaction::None);
        assert_eq!(reaction_for("key", "settings"), ShellReaction::None);
    }

    #[test]
    fn view_defaults_to_expanded_with_no_settings_route_latched() {
        let view = LauncherView::new();
        assert!(!view.settings_open);
        assert!(view.settings.is_none());
        assert_eq!(view.events_seen, 0);
        assert_eq!(view.toasts_mirrored, 0);
        assert_eq!(view.last_toast_text, "Ready");
    }

    #[test]
    fn desktop_keeps_lab_constructors_untouched_and_holds_focus() {
        // DESK-02: new() and with_app_state() keep desktop None so lab
        // renders never track focus; desktop() holds a real FocusHandle.
        let plain = LauncherView::new();
        assert!(plain.desktop.is_none());
        let lab_state = Arc::new(LabAppState::new());
        let lab = LauncherView::with_app_state(Arc::clone(&lab_state));
        assert!(lab.app_state().is_some());
        assert!(lab.desktop.is_none());
        let mut cx = TestAppContext::single();
        let options = cx.update(|cx| window_options(cx));
        let state = Arc::new(LabAppState::new());
        let catalog = Arc::new(crate::desktop_catalog::DesktopCatalog::empty_catalog_for_test());
        state.set_search_evaluator(crate::desktop_catalog::DesktopCatalog::evaluator(
            Arc::clone(&catalog),
        ));
        let exec = Arc::new(Mutex::new(crate::desktop_exec::DesktopExecContext::new(
            catalog,
        )));
        let hide = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let state_open = Arc::clone(&state);
        let exec_open = Arc::clone(&exec);
        let hide_open = Arc::clone(&hide);
        let quit_open = Arc::clone(&quit);
        let handle = cx
            .update(|cx| {
                cx.open_window(options, move |_, cx| {
                    cx.new(move |cx| {
                        LauncherView::desktop(state_open, exec_open, hide_open, quit_open, cx)
                    })
                })
            })
            .expect("open the desktop window headlessly");
        handle
            .update(&mut cx, |view, window, cx| {
                view.focus_desktop(window);
                view.sync_from_desktop(cx);
                view.desktop.is_some()
            })
            .expect("focus the desktop view headlessly");
        // The desktop state carries the catalog evaluator.
        assert!(state.has_search_evaluator());
    }

    /// A headless desktop window over a test catalog, plus the flags the
    /// `main.rs` poll loop would read.
    struct DesktopHarness {
        cx: TestAppContext,
        handle: gpui::WindowHandle<LauncherView>,
        hide: Arc<AtomicBool>,
        quit: Arc<AtomicBool>,
    }

    fn desktop_harness() -> DesktopHarness {
        let cx = TestAppContext::single();
        let options = cx.update(|cx| window_options(cx));
        let state = Arc::new(LabAppState::new());
        let catalog = Arc::new(crate::desktop_catalog::DesktopCatalog::empty_catalog_for_test());
        state.set_search_evaluator(crate::desktop_catalog::DesktopCatalog::evaluator(
            Arc::clone(&catalog),
        ));
        state.open();
        let exec = Arc::new(Mutex::new(crate::desktop_exec::DesktopExecContext::new(
            catalog,
        )));
        let hide = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let state_open = Arc::clone(&state);
        let exec_open = Arc::clone(&exec);
        let hide_open = Arc::clone(&hide);
        let quit_open = Arc::clone(&quit);
        let handle = cx
            .update(|cx| {
                cx.open_window(options, move |_, cx| {
                    cx.new(move |cx| {
                        LauncherView::desktop(state_open, exec_open, hide_open, quit_open, cx)
                    })
                })
            })
            .expect("open the desktop window headlessly");
        DesktopHarness {
            cx,
            handle,
            hide,
            quit,
        }
    }

    #[test]
    fn command_hotkeys_route_to_every_desktop_command() {
        // SRCH-07: a per-command hotkey trigger lands on its command —
        // sub-views, Settings, Quick AI, plain rows and quit — instead of
        // dumping the user back on root search.
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        // Keep the Settings route away from the real user config.
        let config_dir =
            std::env::temp_dir().join(format!("zug-app-hotkeys-{}", std::process::id()));
        std::fs::create_dir_all(&config_dir).expect("temp config dir");
        let prior_config_dir = std::env::var_os(zug_config::paths::CONFIG_DIR_ENV);
        std::env::set_var(zug_config::paths::CONFIG_DIR_ENV, &config_dir);

        let mut harness = desktop_harness();
        harness
            .handle
            .update(&mut harness.cx, |view, _window, cx| {
                assert!(view.dispatch_command_hotkey("clipboard-history", cx));
                assert_eq!(
                    view.active_sub_view(),
                    desktop_shell::ActiveSubView::ClipboardHistory
                );
                assert!(view.dispatch_command_hotkey("search-files", cx));
                assert_eq!(
                    view.active_sub_view(),
                    desktop_shell::ActiveSubView::FileSearch
                );
                assert!(view.dispatch_command_hotkey("quick-ai", cx));
                assert_eq!(
                    view.active_sub_view(),
                    desktop_shell::ActiveSubView::QuickAi
                );
                let quick_ai_active = view
                    .desktop
                    .as_ref()
                    .expect("desktop")
                    .quick_ai
                    .lock()
                    .expect("quick ai")
                    .is_active();
                assert!(quick_ai_active, "quick-ai opens the inline prompt");
                view.enter_root();
                assert!(view.dispatch_command_hotkey("open-settings", cx));
                assert!(view.settings_open, "open-settings reaches Settings");
                view.settings_open = false;
                assert!(view.dispatch_command_hotkey("settings:launcher", cx));
                assert!(view.settings_open, "deep links reach Settings too");
                view.settings_open = false;
                // A hook toggle row runs through the same dispatcher and
                // reports its dry-run toast instead of doing nothing.
                assert!(view.dispatch_command_hotkey("toggle-start-menu", cx));
                assert!(
                    view.last_toast_text.contains("Start Menu"),
                    "toggle toast: {}",
                    view.last_toast_text
                );
                // An unknown id fails loudly but keeps the launcher open.
                assert!(view.dispatch_command_hotkey("no-such-command", cx));
                assert!(view.last_toast_text.contains("Error:"));
                // quit-zug asks the process to exit and reports "hidden".
                assert!(!view.dispatch_command_hotkey("quit-zug", cx));
            })
            .expect("dispatch command hotkeys headlessly");
        assert!(harness.quit.load(Ordering::Relaxed));
        assert!(!harness.hide.load(Ordering::Relaxed));

        match prior_config_dir {
            Some(value) => std::env::set_var(zug_config::paths::CONFIG_DIR_ENV, value),
            None => std::env::remove_var(zug_config::paths::CONFIG_DIR_ENV),
        }
        let _ = std::fs::remove_dir_all(&config_dir);
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn desktop_map_key_down_is_stable() {
        // Re-exported pure mapping stays testable from the crate root.
        let letter = gpui::Keystroke {
            modifiers: gpui::Modifiers::none(),
            key: "x".to_owned(),
            key_char: Some("x".to_owned()),
        };
        assert_eq!(
            map_key_down(&letter),
            DesktopKeyAction::Type("x".to_owned())
        );
        let escape = gpui::Keystroke {
            modifiers: gpui::Modifiers::none(),
            key: "escape".to_owned(),
            key_char: None,
        };
        assert_eq!(map_key_down(&escape), DesktopKeyAction::Escape);
    }

    #[test]
    fn desk03_footer_labels_and_category_glyphs() {
        fn row(id: &str, tag: &str) -> Row {
            Row {
                id: id.to_owned(),
                title: format!("Title {id}"),
                subtitle: "Sub".to_owned(),
                tag: tag.to_owned(),
                score: zug_lab::state::ScoreBreakdown {
                    total: 0.5,
                    match_score: 0.5,
                    frecency: 0.5,
                },
            }
        }
        assert_eq!(primary_action_label(None), "Open");
        assert_eq!(
            primary_action_label(Some(&row("arc", "Application"))),
            "Open Application"
        );
        assert_eq!(
            primary_action_label(Some(&row("toggle-hdr", "Command"))),
            "Open Command"
        );
        assert_eq!(
            primary_action_label(Some(&row("settings:general", "Windows Settings"))),
            "Open Settings"
        );
        assert_eq!(
            primary_action_label(Some(&row("__zug_calculator", "Calculator"))),
            "Copy Answer"
        );
        assert_eq!(
            primary_action_label(Some(&row("window-left-half", "Command"))),
            "Move Window"
        );
        assert_eq!(
            primary_action_label(Some(&row("quicklink:docs", "Command"))),
            "Open Quicklink"
        );
        assert_eq!(
            primary_action_label(Some(&row("quick-ai", "Command"))),
            "Ask AI"
        );
        // Glyphs are symbols, never raw initial letters.
        for (id, tag, glyph) in [
            ("quicklink:docs", "Command", "\u{2197}"),
            ("settings:about", "Windows Settings", "\u{2699}"),
            ("arc", "Application", "\u{25A3}"),
            ("toggle-hdr", "Command", "\u{203A}"),
        ] {
            let r = row(id, tag);
            assert_eq!(category_glyph(&r), glyph, "{id}");
            assert!(!glyph.chars().all(|c| c.is_ascii_alphabetic()));
        }
    }
}
