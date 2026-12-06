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
pub mod ai_settings;
pub mod animations;
pub mod app_icons;
pub mod appearance;
pub mod assets;
pub mod autostart;
pub mod capture;
pub mod clipboard_self_write;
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
pub mod icons;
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
pub mod tray_host;
pub mod ui_actions;
pub mod ui_calc;
pub mod ui_quick_ai;
pub mod ui_root;
pub mod ui_subviews;
pub mod update;
pub mod watchdog;
pub mod window_lifecycle;
pub mod window_mode;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gpui::{
    px, size, App, Bounds, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowOptions,
};
use zug_config::ConfigStore;
use zug_config::SettingsPage;
use zug_lab::state::StateSnapshot;
use zug_lab::LabAppState;
use zug_ui::{Rgba, Tokens};

pub use desktop_shell::{map_key_down, DesktopKeyAction};
use ui_quick_ai::quick_ai_shell;
use ui_root::{compact_shell, root_shell};
use ui_subviews::{
    clipboard_rows_for, clipboard_shell, emoji_shell, file_shell, notes_shell, snippets_shell,
};

/// Window title, also used by the lab layout dump in LAB-02.
pub const WINDOW_TITLE: &str = "Zug";

/// Converts a design-token colour to the `0xRRGGBBAA` form GPUI accepts.
pub fn gpui_color(color: Rgba) -> gpui::Rgba {
    gpui::rgba(color.to_hex())
}

/// The look a launch starts in.
///
/// `ZUG_THEME` (`light` / `dark`) wins, so a lab capture can pin either
/// palette regardless of the isolated lab `config.toml`. Otherwise the
/// `config.toml` `theme` string decides: `dark` is Moonlit Pine, and
/// `light`, `system` (no system read here: Birch Paper is the default look)
/// and unknown values are Birch Paper.
pub fn theme_for_startup(env_override: Option<&str>, config_theme: &str) -> zug_ui::ThemeMode {
    if let Some(mode) = env_override.and_then(zug_ui::ThemeMode::parse) {
        return mode;
    }
    if config_theme.trim().eq_ignore_ascii_case("light") {
        zug_ui::ThemeMode::Light
    } else {
        zug_ui::ThemeMode::Dark
    }
}

/// Applies [`theme_for_startup`] to the process-wide palette and returns it.
///
/// Every view paints from [`zug_ui::active_palette`], so this is the whole
/// theme switch: one call, then repaint.
pub fn apply_startup_theme(env_override: Option<&str>, config_theme: &str) -> zug_ui::ThemeMode {
    let mode = theme_for_startup(env_override, config_theme);
    zug_ui::set_active_theme(mode);
    mode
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
    viewed_snapshot: Option<Arc<StateSnapshot>>,
    /// The CORE-22 Settings window, created lazily on the first
    /// `Open Settings` trigger so views that never open it pay nothing.
    settings: Option<settings::SettingsView>,
    /// Latched while the Settings window covers the root shell.
    settings_open: bool,
    /// Highlighted row in the `Ctrl+K` Action Panel (desktop only).
    /// Reset to `0` whenever the panel opens/closes or the root
    /// selection changes, so the panel always starts on the
    /// primary action. Published to `ui_actions` before rendering
    /// (see `ui_actions::set_selected_index`).
    action_selection: usize,
    /// Lab events already reacted to (settings route, `Ctrl+F` toggle).
    events_seen: usize,
    /// Snapshot toasts already mirrored into `toast_manager`.
    toasts_mirrored: usize,
    /// Last mirrored toast text. Kept for diagnostics/tests (the footer
    /// paints only the live [`hud::ToastManager`] toast, never this).
    last_toast_text: String,
    /// Footer toast source (HUD `ToastManager`, CORE-07).
    toast_manager: hud::ToastManager,
    /// Wall-clock origin for `ToastManager` virtual times.
    started: Instant,
    /// Window mode from `config.toml` (`compact_mode`).
    window_mode: window_mode::WindowModeConfig,
    /// In-app `reduce_motion` setting from `config.toml` (CORE-09).
    /// Read once at construction; a Settings change applies to the next
    /// launcher window.
    reduce_motion: bool,
    /// Windows client-area animations flag at construction (CORE-09).
    /// Cached so a paint never costs a `SystemParametersInfoW` call.
    system_animations: bool,
    /// Non-lab desktop shell state (DESK-02). `None` for [`Self::new`]
    /// and lab windows, so lab layout dumps never track focus or
    /// handle keys.
    desktop: Option<desktop_shell::DesktopShell>,
    /// Live animation clocks (desktop only; lab always renders settled at 1.0).
    opened_at: Option<Instant>,
    view_transition_at: Option<Instant>,
    actions_opened_at: Option<Instant>,
    last_visible: bool,
    last_actions_open: bool,
    last_view_tag: u8,
    last_quick_ai_scroll_seq: u64,
    /// Inline filter query for the `Ctrl+K` Action Panel (`Search for actions…`).
    action_query: String,
}

impl Default for LauncherView {
    fn default() -> Self {
        let app = ConfigStore::from_env().snapshot().app;
        Self::with_config(app.compact_mode, app.reduce_motion)
    }
}

impl LauncherView {
    fn with_config(compact_mode: bool, reduce_motion: bool) -> Self {
        let window_mode = if compact_mode {
            window_mode::WindowModeConfig::compact_with_favorites()
        } else {
            window_mode::WindowModeConfig::expanded()
        };
        Self {
            glass_applied: false,
            glass_attempted: false,
            app_state: None,
            viewed_version: None,
            viewed_snapshot: None,
            settings: None,
            settings_open: false,
            action_selection: 0,
            events_seen: 0,
            toasts_mirrored: 0,
            last_toast_text: "Ready".to_owned(),
            toast_manager: hud::ToastManager::new(),
            started: Instant::now(),
            window_mode,
            reduce_motion,
            system_animations: animations::system_animations_enabled(),
            desktop: None,
            opened_at: None,
            view_transition_at: None,
            actions_opened_at: None,
            last_visible: false,
            last_actions_open: false,
            last_view_tag: 0,
            last_quick_ai_scroll_seq: 0,
            action_query: String::new(),
        }
    }

    /// Construction from the window mode alone: the motion setting comes
    /// from the live `config.toml`.
    fn with_window_mode(compact_mode: bool) -> Self {
        Self::with_config(
            compact_mode,
            ConfigStore::from_env().snapshot().app.reduce_motion,
        )
    }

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
        compact_mode: bool,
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
                quick_ai_scroll: gpui::ScrollHandle::new(),
                sub_view: desktop_shell::ActiveSubView::Root,
                clipboard: desktop_shell::ClipboardHistoryState::new(),
                files: desktop_shell::FileSearchState::new(),
                emoji: desktop_shell::EmojiPickerState::new(),
                notes: desktop_shell::NotesViewState::new(),
                snippets: desktop_shell::SnippetsViewState::new(),
            }),
            ..Self::with_window_mode(compact_mode)
        }
    }

    /// Re-reads the motion settings for this window: the in-app
    /// `reduce_motion` flag plus the live Windows client-area animation
    /// query. Called from the poll loop after a `config.toml` reload so a
    /// Settings change takes effect without a restart.
    pub fn refresh_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        self.system_animations = animations::system_animations_enabled();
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

    /// Opens the inline Emoji & Symbols picker (WINT-09).
    pub fn open_emoji_picker(&mut self) {
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::EmojiPicker;
            desktop.emoji.enter();
        }
    }

    /// Opens the inline Markdown Notes browser (WINT-13).
    pub fn open_notes(&mut self) {
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::Notes;
            desktop.notes.enter();
        }
    }

    /// Opens the inline Snippets browser (SNIP-03).
    pub fn open_snippets(&mut self) {
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::Snippets;
            desktop.snippets.enter();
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

    /// Opens Quick AI with a freshly captured screenshot already attached
    /// (used by the `Alt+PrintScreen` global hotkey).
    pub fn enter_quick_ai_with_screenshot(&mut self, png_bytes: Vec<u8>) {
        let Some(desktop) = &mut self.desktop else {
            return;
        };
        {
            let mut guard = desktop.quick_ai.lock().expect("quick ai lock poisoned");
            guard.enter("");
            guard.attach_screenshot_png(png_bytes);
        }
        desktop.sub_view = desktop_shell::ActiveSubView::QuickAi;
    }

    /// Shares the signals the desktop loop can consume without borrowing
    /// the window or locking the Quick AI conversation.
    pub fn quick_ai_signals(&self) -> Option<Arc<desktop_shell::QuickAiSignals>> {
        self.desktop.as_ref().map(|desktop| {
            Arc::clone(
                &desktop
                    .quick_ai
                    .lock()
                    .expect("quick ai lock poisoned")
                    .signals,
            )
        })
    }

    /// Repaints streamed text only while Quick AI is on screen.
    pub fn refresh_quick_ai_stream(&self, cx: &mut Context<Self>) {
        if self.desktop.as_ref().is_some_and(|desktop| {
            desktop
                .quick_ai
                .lock()
                .expect("quick ai lock poisoned")
                .is_active()
        }) {
            cx.notify();
        }
    }

    /// Attaches an auto-captured screenshot and submits the pending Quick AI prompt.
    pub fn deliver_screen_capture_and_submit(
        &mut self,
        png_bytes: Option<Vec<u8>>,
        cx: &mut Context<Self>,
    ) {
        let Some(desktop) = &self.desktop else {
            return;
        };
        {
            let mut guard = desktop.quick_ai.lock().expect("quick ai lock poisoned");
            if let Some(bytes) = png_bytes {
                guard.attach_screenshot_png(bytes);
            }
        }
        desktop_shell::submit_quick_ai(Arc::clone(&desktop.quick_ai));
        cx.notify();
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
            ExecOutcome::OpenQuickAi => {
                self.enter_quick_ai("");
                (true, None)
            }
            ExecOutcome::OpenEmojiPicker => {
                self.open_emoji_picker();
                (true, None)
            }
            ExecOutcome::OpenNotes => {
                self.open_notes();
                (true, None)
            }
            ExecOutcome::OpenSnippets => {
                self.open_snippets();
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

    /// Updates `compact_mode` live from `config.toml`.
    pub fn refresh_window_mode(&mut self, compact_mode: bool) {
        self.window_mode = if compact_mode {
            window_mode::WindowModeConfig::compact_with_favorites()
        } else {
            window_mode::WindowModeConfig::expanded()
        };
    }

    /// Logical height (in DIPs) to clip the OS window to for click-through in
    /// Compact mode, or `None` when the full `750×474` window is active.
    pub fn visible_clip_height(&self) -> Option<f32> {
        if self.settings_open {
            return None;
        }
        if let Some(desktop) = &self.desktop {
            if desktop.sub_view != desktop_shell::ActiveSubView::Root {
                return None;
            }
        }
        let snapshot = self.app_state.as_ref().map(|s| s.snapshot())?;
        if snapshot.view != "root" {
            return None;
        }
        if window_mode::effective_mode(&self.window_mode, snapshot.query.is_empty())
            == window_mode::WindowMode::Compact
        {
            Some(window_mode::target_height(window_mode::WindowMode::Compact))
        } else {
            None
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
    fn snapshot_for_render(&mut self) -> Arc<StateSnapshot> {
        if let Some(state) = &self.app_state {
            let version = state.version();
            let fresh = self.viewed_version != Some(version);
            if fresh || self.viewed_snapshot.is_none() {
                let snapshot = state.snapshot();
                self.viewed_version = Some(version);
                self.viewed_snapshot = Some(Arc::new(snapshot));
            }
        } else if self.viewed_snapshot.is_none() {
            self.viewed_snapshot = Some(Arc::new(search::standalone_snapshot()));
        }
        self.viewed_snapshot
            .clone()
            .expect("render cache is filled")
    }

    /// The CORE-22 Settings window route, latched on the first trigger.
    ///
    /// The window lives over the same `ConfigStore::from_env` the rest
    /// of the shell reads, so in lab mode it opens the isolated lab
    /// `config.toml` — where `autostart_row` shows the current
    /// `Open at login` mode (CORE-12) from the platform read.
    fn open_settings_route(&mut self) {
        // Settings is a full window over the shell: leave inline Quick AI and
        // the Clipboard History / File Search sub-views so Settings can never
        // be painted behind them (Ctrl+, works from every surface).
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::Root;
        }
        if let Some(view) = &self.settings {
            if !self.settings_open {
                view.state().reload_ai();
            }
        } else {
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
    /// `toast_manager` (30 s TTL) and is recorded in `last_toast_text`.
    /// The footer paints only the live toast, so an expired toast leaves
    /// the footer idle instead of resurrecting stale text.
    fn show_desktop_toast(&mut self, message: String, kind: hud::ToastKind) {
        let now = self.toast_now_ms();
        self.toast_manager
            .show(hud::Toast::new_at(kind, message.clone(), now).with_ttl(30_000));
        self.last_toast_text = message;
    }

    /// Steps the Settings sidebar one item (traverses all core + feature
    /// pages and scrolls the sidebar to keep the selection visible).
    fn cycle_settings_page(&mut self, forward: bool) {
        if let Some(view) = &self.settings {
            view.state().step_sidebar(if forward { 1 } else { -1 });
        }
    }

    /// The current Settings search text (`""` when Settings was
    /// never created). While `settings_open` this — not the hidden
    /// root query — owns typing.
    fn settings_query(&self) -> String {
        self.settings
            .as_ref()
            .map(|view| view.state().model_snapshot().query)
            .unwrap_or_default()
    }

    /// Appends `text` to the Settings search box.
    fn push_settings_text(&mut self, text: &str) {
        if let Some(view) = &self.settings {
            let mut query = view.state().model_snapshot().query;
            query.push_str(text);
            view.state().set_query(query);
        }
    }

    /// Pops one character from the Settings search box.
    fn pop_settings_char(&mut self) {
        if let Some(view) = &self.settings {
            let mut query = view.state().model_snapshot().query;
            query.pop();
            view.state().set_query(query);
        }
    }

    /// Clears the Settings search box (first `Esc` while it is
    /// non-empty; a second `Esc` closes Settings).
    fn clear_settings_query(&mut self) {
        if let Some(view) = &self.settings {
            view.state().set_query(String::new());
        }
    }

    /// Closes the Action Panel if it is open and resets the
    /// highlight to the primary action.
    fn close_action_panel(&mut self, snapshot: &StateSnapshot, state: &Arc<LabAppState>) {
        if snapshot.actions_open {
            let _ = state.press_key("ctrl+k");
        }
        self.action_selection = 0;
    }

    /// Dispatches the selected root row exactly like `Enter`
    /// (DESK-02): Quick AI, Settings / Clipboard History / File
    /// Search routes, quits and plain `execute_desktop_row`
    /// outcomes. Shared by the `Activate` arm and the Action
    /// Panel's primary action.
    #[allow(clippy::too_many_arguments)] // Desktop dispatch splits cloned Arc handles from &mut self.
    fn activate_selected_row(
        &mut self,
        snapshot: &StateSnapshot,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        quick_ai: &Arc<Mutex<desktop_shell::QuickAiState>>,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = snapshot.rows.get(snapshot.selection).cloned() else {
            cx.notify();
            return;
        };
        // Quick AI row also opens the inline Quick AI shell
        // (Tab does the same from anywhere in root search).
        if row.id == "quick-ai" {
            crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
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
                // Learned frecency: the surface rows below only switch a
                // view, so `execute_desktop_row` (which records the
                // `Executed` launches) never sees them. Record them here;
                // the `Executed` arm is *not* recorded again, because one
                // launch must teach the ranker exactly one pick.
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.open_settings_route();
                if let Some(page) = page {
                    if let Some(view) = &self.settings {
                        view.state().select_page(page);
                    }
                }
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenClipboardHistory => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.open_clipboard_history();
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenFileSearch => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.open_file_search(&snapshot.query);
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenQuickAi => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.enter_quick_ai("");
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenEmojiPicker => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.open_emoji_picker();
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenNotes => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.open_notes();
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenSnippets => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.open_snippets();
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

    /// Executes the highlighted Action Panel row on `Enter` and
    /// closes the panel cleanly. Primary / `run` actions dispatch
    /// the selected row like a plain `Enter`; `toggle-favorite`
    /// toggles the favorite; `copy-*` copies to the clipboard
    /// (dry-run safe / test sink) with a toast; anything else
    /// reports a clear toast instead of doing nothing.
    #[allow(clippy::too_many_arguments)] // Desktop dispatch splits cloned Arc handles from &mut self.
    fn execute_selected_action(
        &mut self,
        snapshot: &StateSnapshot,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        quick_ai: &Arc<Mutex<desktop_shell::QuickAiState>>,
        cx: &mut Context<Self>,
    ) {
        let actions = ui_actions::actions_for_snapshot_filtered(snapshot, &self.action_query);
        if actions.is_empty() {
            self.close_action_panel(snapshot, state);
            cx.notify();
            return;
        }
        let index = ui_actions::clamp_action_selection(self.action_selection, actions.len());
        let action = actions[index].clone();
        // Close first so the dispatch outcome paints without the
        // panel still overlaying the root list.
        self.close_action_panel(snapshot, state);
        match action.id.as_str() {
            "copy" => {
                // Sub-menu parent ("Copy ›"): execute its primary child so Enter
                // copies immediately instead of hitting a dead-end toast.
                let child_id = action
                    .children
                    .first()
                    .map(|c| c.id.as_str())
                    .unwrap_or("copy-name");
                let text = ui_actions::copy_text_for_action(snapshot, child_id)
                    .filter(|text| !text.is_empty())
                    .or_else(|| {
                        snapshot
                            .rows
                            .get(snapshot.selection)
                            .map(|row| row.title.clone())
                    })
                    .unwrap_or_default();
                if text.is_empty() {
                    self.show_desktop_toast("Nothing to copy".to_owned(), hud::ToastKind::Info);
                } else {
                    self.copy_action_text(&text, exec);
                }
                cx.notify();
            }
            "toggle-favorite" => {
                if let Some(row) = snapshot.rows.get(snapshot.selection) {
                    let pinned = search::toggle_favorite(&row.id);
                    if state.has_search_evaluator() {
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
                    self.show_desktop_toast(
                        if pinned {
                            "Added to Favorites".to_owned()
                        } else {
                            "Removed from Favorites".to_owned()
                        },
                        hud::ToastKind::Success,
                    );
                }
                cx.notify();
            }
            id if id.starts_with("copy-") => {
                let text = ui_actions::copy_text_for_action(snapshot, &action.id)
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| action.subtitle.clone());
                if text.is_empty() {
                    self.show_desktop_toast("Nothing to copy".to_owned(), hud::ToastKind::Info);
                } else {
                    self.copy_action_text(&text, exec);
                }
                cx.notify();
            }
            _ if action.is_primary() || action.id == "run" => {
                self.activate_selected_row(
                    snapshot,
                    state,
                    exec,
                    hide_requested,
                    quit_requested,
                    quick_ai,
                    cx,
                );
            }
            _ => {
                self.show_desktop_toast(
                    format!("Action '{}' isn't available here yet", action.title),
                    hud::ToastKind::Info,
                );
                cx.notify();
            }
        }
    }

    /// Copies `text` for a `copy-*` Action Panel action: into the
    /// test sink when one is installed, otherwise through the
    /// dry-run gate first (the intent is always recorded, the host
    /// clipboard is only touched live on Windows) and toasts the
    /// outcome.
    fn copy_action_text(
        &mut self,
        text: &str,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
    ) {
        let sink = exec
            .lock()
            .expect("desktop exec lock poisoned")
            .clipboard_sink
            .clone();
        let is_dry_run = zug_platform::skip_if_dry_run(
            "clipboard-write",
            format!("text={text:?} chars={}", text.len()),
        );
        let copied = if let Some(sink) = sink {
            sink.lock()
                .expect("clipboard sink lock poisoned")
                .push(text.to_owned());
            true
        } else if is_dry_run {
            true
        } else {
            #[cfg(windows)]
            let live_copied = clipboard_win::set_clipboard_string(text).is_ok();
            #[cfg(not(windows))]
            let live_copied = false;
            live_copied
        };
        if copied {
            self.show_desktop_toast(format!("Copied: {text}"), hud::ToastKind::Success);
        } else {
            self.show_desktop_toast(
                "Copy failed: clipboard is unavailable".to_owned(),
                hud::ToastKind::Failure,
            );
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
                let (target_hwnd, deps) = {
                    let guard = exec.lock().expect("desktop exec lock poisoned");
                    (guard.target_hwnd, guard.paste_deps())
                };
                match item.map(|item| desktop_exec::paste_clipboard_item(&item, target_hwnd, deps))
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

    /// Emoji & Symbols sub-view keys (WINT-09).
    fn handle_emoji_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        match action {
            DesktopKeyAction::Escape => self.enter_root(),
            DesktopKeyAction::Activate => {
                let picked = self.desktop.as_mut().and_then(|desktop| {
                    let rows = desktop.emoji.rows();
                    let row = rows.get(desktop.emoji.selection)?.clone();
                    desktop.emoji.record_pick(&row.glyph);
                    Some(row)
                });
                if let Some(row) = picked {
                    let outcome = {
                        let guard = exec.lock().expect("desktop exec lock poisoned");
                        desktop_exec::copy_text_to_clipboard(
                            &row.glyph,
                            &format!("{} {}", row.glyph, row.name),
                            &guard,
                        )
                    };
                    if let desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } = outcome
                    {
                        self.show_desktop_toast(toast, hud::ToastKind::Success);
                        if hide_launcher {
                            state.close();
                            hide_requested.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
            DesktopKeyAction::Backspace => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.emoji.pop_char();
                }
            }
            DesktopKeyAction::Up => {
                if let Some(desktop) = &mut self.desktop {
                    let len = desktop.emoji.rows().len();
                    desktop.emoji.move_selection(-1, len);
                }
            }
            DesktopKeyAction::Down => {
                if let Some(desktop) = &mut self.desktop {
                    let len = desktop.emoji.rows().len();
                    desktop.emoji.move_selection(1, len);
                }
            }
            DesktopKeyAction::Type(text) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.emoji.push_text(text);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Markdown Notes sub-view keys (WINT-13).
    fn handle_notes_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        match action {
            DesktopKeyAction::Escape => self.enter_root(),
            DesktopKeyAction::Activate => {
                let picked = self.desktop.as_ref().and_then(|desktop| {
                    let filtered = desktop.notes.filtered();
                    filtered.get(desktop.notes.selection).map(|n| (*n).clone())
                });
                if let Some(note) = picked {
                    let title = if note.title.is_empty() {
                        note.file_name.clone()
                    } else {
                        note.title.clone()
                    };
                    let outcome = {
                        let guard = exec.lock().expect("desktop exec lock poisoned");
                        desktop_exec::copy_text_to_clipboard(&note.body, &title, &guard)
                    };
                    if let desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } = outcome
                    {
                        self.show_desktop_toast(toast, hud::ToastKind::Success);
                        if hide_launcher {
                            state.close();
                            hide_requested.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
            DesktopKeyAction::Backspace => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.notes.pop_char();
                }
            }
            DesktopKeyAction::Up => {
                if let Some(desktop) = &mut self.desktop {
                    let len = desktop.notes.filtered().len();
                    desktop.notes.move_selection(-1, len);
                }
            }
            DesktopKeyAction::Down => {
                if let Some(desktop) = &mut self.desktop {
                    let len = desktop.notes.filtered().len();
                    desktop.notes.move_selection(1, len);
                }
            }
            DesktopKeyAction::Type(text) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.notes.push_text(text);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Snippets sub-view keys (SNIP-03).
    fn handle_snippets_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        match action {
            DesktopKeyAction::Escape => self.enter_root(),
            DesktopKeyAction::Activate => {
                let picked = self.desktop.as_ref().and_then(|desktop| {
                    let filtered = desktop.snippets.filtered();
                    filtered.get(desktop.snippets.selection).cloned()
                });
                if let Some(snippet) = picked {
                    let mut ctx = zug_snip::PlaceholderContext::default();
                    let expanded = zug_snip::expand_text(&snippet.body, &mut ctx)
                        .unwrap_or_else(|_| snippet.body.clone());
                    let outcome = {
                        let guard = exec.lock().expect("desktop exec lock poisoned");
                        desktop_exec::copy_text_to_clipboard(&expanded, &snippet.name, &guard)
                    };
                    if let desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } = outcome
                    {
                        self.show_desktop_toast(toast, hud::ToastKind::Success);
                        if hide_launcher {
                            state.close();
                            hide_requested.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
            DesktopKeyAction::Backspace => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.snippets.pop_char();
                }
            }
            DesktopKeyAction::Up => {
                if let Some(desktop) = &mut self.desktop {
                    let len = desktop.snippets.filtered().len();
                    desktop.snippets.move_selection(-1, len);
                }
            }
            DesktopKeyAction::Down => {
                if let Some(desktop) = &mut self.desktop {
                    let len = desktop.snippets.filtered().len();
                    desktop.snippets.move_selection(1, len);
                }
            }
            DesktopKeyAction::Type(text) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.snippets.push_text(text);
                }
            }
            _ => {}
        }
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
        // Alt+Space closes the launcher immediately from ANY view
        // (Quick AI, Clipboard History, File Search, Settings, Action Panel, or Root).
        if matches!(action, DesktopKeyAction::CloseLauncher) {
            if let Some(desktop) = &mut self.desktop {
                exit_quick_ai(desktop);
                desktop.sub_view = desktop_shell::ActiveSubView::Root;
            }
            self.settings_open = false;
            self.action_selection = 0;
            state.close();
            hide_requested.store(true, Ordering::Relaxed);
            cx.notify();
            return;
        }
        // Settings is reachable from every surface (`Ctrl+,`), including
        // inline Quick AI and the Clipboard History / File Search sub-views.
        // Routing it before those surfaces own the key means Settings can
        // never be painted behind the view the user was in, and
        // `open_settings_route` leaves that view as part of the switch.
        if matches!(action, DesktopKeyAction::OpenSettings) {
            self.open_settings_route();
            cx.notify();
            return;
        }
        // DESK-03: inline Quick AI owns keys while active. Typing edits
        // the prompt, Backspace deletes, Enter dispatches async, and
        // Esc/Tab returns to root search. Root-search keys are untouched.
        if quick_ai.lock().expect("quick ai lock poisoned").is_active() {
            let mods = &event.keystroke.modifiers;
            let key_lc = event.keystroke.key.to_ascii_lowercase();
            if mods.control && key_lc == "backspace" {
                quick_ai.lock().expect("quick ai lock poisoned").pop_word();
                cx.notify();
                return;
            }
            // `Ctrl+U` clears the prompt. `Ctrl+A` deliberately does nothing:
            // there is no selection model in the composer, and wiping a long
            // prompt on a reflex chord is worse than a no-op.
            if mods.control && key_lc == "u" {
                quick_ai
                    .lock()
                    .expect("quick ai lock poisoned")
                    .clear_prompt();
                cx.notify();
                return;
            }
            if mods.control && key_lc == "v" {
                quick_ai
                    .lock()
                    .expect("quick ai lock poisoned")
                    .paste_from_clipboard();
                cx.notify();
                return;
            }
            if mods.control && key_lc == "n" {
                quick_ai
                    .lock()
                    .expect("quick ai lock poisoned")
                    .reset_chat();
                cx.notify();
                return;
            }
            if mods.control && mods.shift && key_lc == "c" {
                quick_ai
                    .lock()
                    .expect("quick ai lock poisoned")
                    .copy_transcript();
                cx.notify();
                return;
            }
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
                DesktopKeyAction::Up => {
                    if let Some(desktop) = &self.desktop {
                        let cur = desktop.quick_ai_scroll.offset();
                        let next_y = (f32::from(cur.y) + 64.0).min(0.0);
                        desktop
                            .quick_ai_scroll
                            .set_offset(gpui::point(cur.x, px(next_y)));
                    }
                    cx.notify();
                }
                DesktopKeyAction::Down => {
                    if let Some(desktop) = &self.desktop {
                        let cur = desktop.quick_ai_scroll.offset();
                        let next_y = (f32::from(cur.y) - 64.0).min(0.0);
                        desktop
                            .quick_ai_scroll
                            .set_offset(gpui::point(cur.x, px(next_y)));
                    }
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
        if self.active_sub_view() == desktop_shell::ActiveSubView::EmojiPicker {
            self.handle_emoji_key(&action, &state, &exec, &hide_requested, cx);
            return;
        }
        if self.active_sub_view() == desktop_shell::ActiveSubView::Notes {
            self.handle_notes_key(&action, &state, &exec, &hide_requested, cx);
            return;
        }
        if self.active_sub_view() == desktop_shell::ActiveSubView::Snippets {
            self.handle_snippets_key(&action, &state, &exec, &hide_requested, cx);
            return;
        }
        // `Ctrl+V` in root search (and Settings) pastes the clipboard's text
        // into the query. `map_key_down` maps it to `Ignore`, and lab/dry-run
        // never reads the real clipboard.
        if desktop_shell::is_clipboard_paste(&event.keystroke) {
            if let Some(text) = desktop_shell::clipboard_paste_text() {
                if self.settings_open {
                    self.push_settings_text(&text);
                } else {
                    let _ = state.type_text(&text);
                    self.action_selection = 0;
                }
                cx.notify();
            }
            return;
        }
        let snapshot = state.snapshot();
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

            DesktopKeyAction::CloseLauncher | DesktopKeyAction::Ignore => {}
            DesktopKeyAction::Escape => {
                if self.settings_open {
                    // Layered Esc: clear the Settings search first,
                    // only close Settings once it is already empty.
                    if self.settings_query().is_empty() {
                        self.settings_open = false;
                    } else {
                        self.clear_settings_query();
                    }
                    cx.notify();
                } else if snapshot.actions_open {
                    self.action_query.clear();
                    self.close_action_panel(&snapshot, &state);
                    cx.notify();
                } else {
                    self.action_selection = 0;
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
                if snapshot.actions_open {
                    self.execute_selected_action(
                        &snapshot,
                        &state,
                        &exec,
                        &hide_requested,
                        &quit_requested,
                        &quick_ai,
                        cx,
                    );
                    return;
                }
                self.activate_selected_row(
                    &snapshot,
                    &state,
                    &exec,
                    &hide_requested,
                    &quit_requested,
                    &quick_ai,
                    cx,
                );
            }
            DesktopKeyAction::Backspace => {
                if self.settings_open {
                    // Settings owns typing: pop its search box, never
                    // the hidden root query behind it.
                    self.pop_settings_char();
                } else if snapshot.actions_open {
                    self.action_query.pop();
                    self.action_selection = 0;
                } else if event.keystroke.modifiers.control {
                    let mut q = snapshot.query.clone();
                    let before_chars = q.chars().count();
                    while q.ends_with(char::is_whitespace) {
                        q.pop();
                    }
                    while !q.is_empty() && !q.ends_with(char::is_whitespace) {
                        q.pop();
                    }
                    let delete_count = before_chars.saturating_sub(q.chars().count());
                    for _ in 0..delete_count {
                        let _ = state.press_key("backspace");
                    }
                    self.action_selection = 0;
                } else {
                    let _ = state.press_key("backspace");
                    self.action_selection = 0;
                }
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
                } else if snapshot.actions_open {
                    // The Action Panel owns navigation while open:
                    // Up/Down move its highlight, never the root list.
                    let delta = match action {
                        DesktopKeyAction::Up | DesktopKeyAction::ShiftTab => -1,
                        _ => 1,
                    };
                    let count =
                        ui_actions::actions_for_snapshot_filtered(&snapshot, &self.action_query)
                            .len();
                    self.action_selection =
                        ui_actions::move_action_selection(self.action_selection, delta, count);
                    cx.notify();
                } else {
                    let chord = match action {
                        DesktopKeyAction::Up => "up",
                        DesktopKeyAction::Down => "down",
                        DesktopKeyAction::ShiftTab => "shift+tab",
                        _ => "up",
                    };
                    let _ = state.press_key(chord);
                    // The root selection moved: the next panel opens
                    // on its primary action again.
                    self.action_selection = 0;
                    cx.notify();
                }
            }
            DesktopKeyAction::ToggleActions => {
                let _ = state.press_key("ctrl+k");
                // Opening or closing the panel always restarts the
                // highlight on the primary action and clears any prior filter.
                self.action_selection = 0;
                self.action_query.clear();
                cx.notify();
            }
            DesktopKeyAction::OpenSettings => {
                // Handled before the Quick AI / sub-view branches above.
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
                self.action_selection = 0;
                cx.notify();
            }
            DesktopKeyAction::Type(text) => {
                if self.settings_open {
                    // Settings owns typing: append to its search
                    // box, never the hidden root query behind it.
                    self.push_settings_text(&text);
                } else if snapshot.actions_open {
                    self.action_query.push_str(&text);
                    self.action_selection = 0;
                } else {
                    let _ = state.type_text(&text);
                    self.action_selection = 0;
                }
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
        let snapshot = self.snapshot_for_render();
        // Compact mode paints only the bar: painting the expanded canvas
        // here would leave a 474 px tinted box behind it, so the root is
        // the transparent container in that mode.
        let compact = window_mode::effective_mode(&self.window_mode, snapshot.query.is_empty())
            == window_mode::WindowMode::Compact;
        let root = if compact {
            glass::glass_root_compact()
        } else {
            glass::glass_root()
        };
        let root = if let Some(desktop) = &self.desktop {
            let listener = cx.listener(Self::handle_desktop_key_down);
            root.track_focus(&desktop.focus).on_key_down(listener)
        } else {
            root
        };
        // CORE-09: motion needs BOTH the in-app setting off and Windows
        // client-area animations on. Both are read at construction (and
        // refreshed on a config reload), never hard-coded.
        let animate = self.desktop.is_some()
            && !animations::is_reduced_motion(self.reduce_motion, self.system_animations);
        if !snapshot.visible {
            // Closed launcher: the bare window (the dump does the same).
            // Closing also exits the Settings route, so the next open
            // always starts on the root shell.
            self.settings_open = false;
            self.last_visible = false;
            self.last_actions_open = false;
            self.opened_at = None;
            self.view_transition_at = None;
            self.actions_opened_at = None;
            ui_actions::set_open_progress(1.0);
            return root;
        }
        if animate && !self.last_visible {
            self.opened_at = Some(Instant::now());
        }
        self.last_visible = true;
        self.sync_shell_state(&snapshot, window);
        let current_view_tag: u8 = if let Some(desktop) = &self.desktop {
            if desktop
                .quick_ai
                .lock()
                .expect("quick ai lock poisoned")
                .is_active()
            {
                1
            } else {
                match desktop.sub_view {
                    desktop_shell::ActiveSubView::ClipboardHistory => 2,
                    desktop_shell::ActiveSubView::FileSearch => 3,
                    desktop_shell::ActiveSubView::EmojiPicker => 5,
                    desktop_shell::ActiveSubView::Notes => 6,
                    desktop_shell::ActiveSubView::Snippets => 7,
                    _ if self.settings_open => 4,
                    _ => 0,
                }
            }
        } else if self.settings_open {
            4
        } else {
            0
        };
        if animate && current_view_tag != self.last_view_tag {
            self.view_transition_at = Some(Instant::now());
        }
        self.last_view_tag = current_view_tag;

        // Compute smooth cubic ease-out open & view transition progress (0% idle GPU once settled).
        let open_ms = Tokens::get().motion.open_ms.max(1) as f32;
        let open_eased = if animate {
            if let Some(started) = self.opened_at {
                let t = (started.elapsed().as_secs_f32() * 1000.0 / open_ms).clamp(0.0, 1.0);
                if t < 1.0 {
                    window.request_animation_frame();
                } else {
                    self.opened_at = None;
                }
                1.0 - (1.0 - t).powi(3)
            } else {
                1.0
            }
        } else {
            1.0
        };
        let view_eased = if animate {
            if let Some(started) = self.view_transition_at {
                let t = (started.elapsed().as_secs_f32() * 1000.0 / 90.0).clamp(0.0, 1.0);
                if t < 1.0 {
                    window.request_animation_frame();
                } else {
                    self.view_transition_at = None;
                }
                1.0 - (1.0 - t).powi(3)
            } else {
                1.0
            }
        } else {
            1.0
        };
        let root = if animate && open_eased < 1.0 {
            root.opacity(open_eased)
        } else {
            root
        };
        let wrap_content = |child: gpui::AnyElement| -> gpui::AnyElement {
            if animate && (open_eased < 1.0 || view_eased < 1.0) {
                let alpha = (0.45 + 0.55 * view_eased).min(1.0);
                let glide = (1.0 - open_eased) * 4.0;
                gpui::div()
                    .size_full()
                    .opacity(alpha)
                    .mt(px(glide))
                    .child(child)
                    .into_any_element()
            } else {
                child
            }
        };
        // DESK-03: inline Quick AI replaces the shell while active.
        // Checked before Settings so Esc/Tab there still returns cleanly.
        if let Some(desktop) = &self.desktop {
            let qa = desktop.quick_ai.lock().expect("quick ai lock poisoned");
            if qa.is_active() {
                let seq = qa.scroll_to_bottom_seq;
                drop(qa);
                if seq != self.last_quick_ai_scroll_seq {
                    self.last_quick_ai_scroll_seq = seq;
                    desktop
                        .quick_ai_scroll
                        .set_offset(gpui::point(px(0.0), px(-100_000.0)));
                }
                return root.child(wrap_content(
                    quick_ai_shell(
                        Arc::clone(&desktop.quick_ai),
                        desktop.quick_ai_scroll.clone(),
                    )
                    .into_any_element(),
                ));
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
                    return root.child(wrap_content(
                        clipboard_shell(rows, &query, selection).into_any_element(),
                    ));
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
                    return root.child(wrap_content(
                        file_shell(hits, &query, selection, pending).into_any_element(),
                    ));
                }
                desktop_shell::ActiveSubView::EmojiPicker => {
                    let rows = desktop.emoji.rows();
                    let query = desktop.emoji.query.clone();
                    let selection = desktop.emoji.selection;
                    return root.child(wrap_content(
                        emoji_shell(&rows, &query, selection).into_any_element(),
                    ));
                }
                desktop_shell::ActiveSubView::Notes => {
                    let filtered = desktop.notes.filtered();
                    let query = desktop.notes.query.clone();
                    let selection = desktop.notes.selection;
                    return root.child(wrap_content(
                        notes_shell(&filtered, &query, selection).into_any_element(),
                    ));
                }
                desktop_shell::ActiveSubView::Snippets => {
                    let filtered = desktop.snippets.filtered();
                    let query = desktop.snippets.query.clone();
                    let selection = desktop.snippets.selection;
                    return root.child(wrap_content(
                        snippets_shell(&filtered, &query, selection).into_any_element(),
                    ));
                }
                desktop_shell::ActiveSubView::Root | desktop_shell::ActiveSubView::QuickAi => {}
            }
        }
        if self.settings_open {
            if let Some(view) = &self.settings {
                return root.child(wrap_content(
                    settings::settings_shell(view.state()).into_any_element(),
                ));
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
        if compact && !snapshot.actions_open {
            return root.child(wrap_content(compact_shell(&snapshot).into_any_element()));
        }
        // CORE-07: the footer shows the live toast only. An expired toast
        // leaves the footer idle (no stale text lingering from a previous
        // action), so `last_toast_text` is never painted.
        let toast_text = {
            self.toast_manager.tick(self.toast_now_ms());
            self.toast_manager
                .current(self.toast_now_ms())
                .map(|toast| toast.title.clone())
                .unwrap_or_default()
        };
        let desktop_state = self
            .desktop
            .as_ref()
            .map(|desktop| Arc::clone(&desktop.state));
        // `ui_root::root_shell` paints the Action Panel via
        // `ui_actions::action_panel`, which cannot see this view's
        // `action_selection`: publish it so the highlighted row is
        // the one Up/Down moved (lab/standalone keep the default 0
        // because they never reach the desktop key handler).
        if snapshot.actions_open {
            if animate && !self.last_actions_open {
                self.actions_opened_at = Some(Instant::now());
            }
            let count =
                ui_actions::actions_for_snapshot_filtered(&snapshot, &self.action_query).len();
            self.action_selection =
                ui_actions::clamp_action_selection(self.action_selection, count);
        } else {
            self.actions_opened_at = None;
            if !self.action_query.is_empty() {
                self.action_query.clear();
            }
        }
        self.last_actions_open = snapshot.actions_open;
        let action_progress = if animate && snapshot.actions_open {
            if let Some(started) = self.actions_opened_at {
                let t = (started.elapsed().as_secs_f32() * 1000.0 / 90.0).clamp(0.0, 1.0);
                if t < 1.0 {
                    window.request_animation_frame();
                } else {
                    self.actions_opened_at = None;
                }
                1.0 - (1.0 - t).powi(3)
            } else {
                1.0
            }
        } else {
            1.0
        };
        ui_actions::set_open_progress(action_progress);
        ui_actions::set_selected_index(self.action_selection);
        ui_actions::set_action_query(&self.action_query);
        root.child(wrap_content(
            root_shell(&snapshot, &toast_text, desktop_state).into_any_element(),
        ))
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::category_glyph;
    use crate::ui_root::primary_action_label;
    use gpui::{AppContext, TestAppContext};
    use zug_lab::state::Row;
    use zug_ui::{active_palette, ThemeMode};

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
        // Birch Paper is the default look: the light palette of the token file.
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Light);
        let view = LauncherView::new();
        let tokens = Tokens::get();

        assert_eq!(view.background(), tokens.color.window_tint);
        assert_eq!(view.border(), tokens.color.glass_border);
        assert_eq!(view.radius(), tokens.layout.window_radius);
        assert_eq!(gpui_color(view.background()), gpui::rgba(0xF4F7_FCFF));
        assert_eq!(gpui_color(view.border()), gpui::rgba(0xD3DF_EEFF));
    }

    #[test]
    fn glass_colours_follow_the_active_theme() {
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Dark);
        let view = LauncherView::new();
        assert_eq!(view.background(), Tokens::get().color_dark.bg);
        assert_eq!(view.border(), Tokens::get().color_dark.border);
        assert_eq!(gpui_color(view.background()), gpui::rgba(0x0B12_20FF));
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
                        LauncherView::desktop(
                            state_open, exec_open, hide_open, quit_open, false, cx,
                        )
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
        state: Arc<LabAppState>,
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
                        LauncherView::desktop(
                            state_open, exec_open, hide_open, quit_open, false, cx,
                        )
                    })
                })
            })
            .expect("open the desktop window headlessly");
        DesktopHarness {
            cx,
            handle,
            state,
            hide,
            quit,
        }
    }

    /// A `Ctrl` + `key` keystroke, as GPUI delivers it.
    fn ctrl(key: &str) -> gpui::KeyDownEvent {
        gpui::KeyDownEvent {
            keystroke: gpui::Keystroke {
                modifiers: gpui::Modifiers {
                    control: true,
                    ..gpui::Modifiers::none()
                },
                key: key.to_owned(),
                key_char: None,
            },
            is_held: false,
        }
    }

    /// Lab mode + an isolated `config.toml` dir for tests that open Settings.
    ///
    /// Holds the process-wide lab test lock for its whole lifetime, so the
    /// `ZUG_*` env overrides cannot race another lab test, and restores
    /// everything on drop (also on panic).
    struct LabConfigGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prior_flag: bool,
        prior_config_dir: Option<std::ffi::OsString>,
        dir: std::path::PathBuf,
    }

    impl LabConfigGuard {
        fn new(tag: &str) -> Self {
            let lock = crate::lab::lab_test_guard();
            let prior_flag = zug_platform::lab_mode();
            zug_platform::set_lab_mode(true);
            let prior_config_dir = std::env::var_os(zug_config::paths::CONFIG_DIR_ENV);
            let dir = std::env::temp_dir().join(format!("zug-app-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("temp config dir");
            std::env::set_var(zug_config::paths::CONFIG_DIR_ENV, &dir);
            Self {
                _lock: lock,
                prior_flag,
                prior_config_dir,
                dir,
            }
        }
    }

    impl Drop for LabConfigGuard {
        fn drop(&mut self) {
            match self.prior_config_dir.take() {
                Some(value) => std::env::set_var(zug_config::paths::CONFIG_DIR_ENV, value),
                None => std::env::remove_var(zug_config::paths::CONFIG_DIR_ENV),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
            zug_platform::set_lab_mode(self.prior_flag);
        }
    }

    #[test]
    fn theme_for_startup_prefers_the_env_then_the_config() {
        // `ZUG_THEME` pins the palette: that is how a lab capture picks a
        // theme, whatever the isolated lab config.toml says.
        assert_eq!(theme_for_startup(Some("dark"), "light"), ThemeMode::Dark);
        assert_eq!(theme_for_startup(Some("dark"), "system"), ThemeMode::Dark);
        assert_eq!(theme_for_startup(Some("light"), "dark"), ThemeMode::Light);
        // An unknown env value falls through to the config string.
        assert_eq!(theme_for_startup(Some("sepia"), "dark"), ThemeMode::Dark);
        assert_eq!(theme_for_startup(None, "dark"), ThemeMode::Dark);
        assert_eq!(theme_for_startup(None, " DARK "), ThemeMode::Dark);
        // Zug Midnight Blue (dark) is the default for dark, system and junk; light selects Crisp Ice.
        assert_eq!(theme_for_startup(None, "light"), ThemeMode::Light);
        assert_eq!(theme_for_startup(None, "system"), ThemeMode::Dark);
        assert_eq!(theme_for_startup(None, ""), ThemeMode::Dark);
        assert_eq!(theme_for_startup(None, "nonsense"), ThemeMode::Dark);
    }

    #[test]
    fn apply_startup_theme_publishes_the_palette_every_view_reads() {
        let _theme = zug_ui::ThemeTestGuard::lock();
        assert_eq!(apply_startup_theme(Some("dark"), "light"), ThemeMode::Dark);
        assert_eq!(zug_ui::active_theme(), ThemeMode::Dark);
        assert_eq!(active_palette(), Tokens::get().palette(ThemeMode::Dark));

        assert_eq!(apply_startup_theme(None, "light"), ThemeMode::Light);
        assert_eq!(zug_ui::active_theme(), ThemeMode::Light);
        assert_eq!(active_palette(), Tokens::get().palette(ThemeMode::Light));
    }

    #[test]
    fn settings_shortcut_reaches_settings_from_quick_ai_and_sub_views() {
        let _env = LabConfigGuard::new("settings-shortcut");
        let mut harness = desktop_harness();
        harness
            .handle
            .update(&mut harness.cx, |view, window, cx| {
                // Inline Quick AI: `Ctrl+,` opens Settings and leaves Quick AI,
                // so Settings is never painted behind the prompt.
                view.enter_quick_ai("");
                assert!(view
                    .desktop
                    .as_ref()
                    .expect("desktop")
                    .quick_ai
                    .lock()
                    .expect("quick ai")
                    .is_active());
                view.handle_desktop_key_down(&ctrl(","), window, cx);
                assert!(view.settings_open, "Ctrl+, opens Settings from Quick AI");
                assert_eq!(view.active_sub_view(), desktop_shell::ActiveSubView::Root);
                assert!(!view
                    .desktop
                    .as_ref()
                    .expect("desktop")
                    .quick_ai
                    .lock()
                    .expect("quick ai")
                    .is_active());

                // Clipboard History: same chord, same result.
                view.settings_open = false;
                view.open_clipboard_history();
                assert_eq!(
                    view.active_sub_view(),
                    desktop_shell::ActiveSubView::ClipboardHistory
                );
                view.handle_desktop_key_down(&ctrl(","), window, cx);
                assert!(view.settings_open, "Ctrl+, opens Settings from Clipboard");
                assert_eq!(view.active_sub_view(), desktop_shell::ActiveSubView::Root);
            })
            .expect("Ctrl+, routes to Settings");
    }

    #[test]
    fn quick_ai_ctrl_a_keeps_the_prompt_and_ctrl_u_clears_it() {
        let mut harness = desktop_harness();
        harness
            .handle
            .update(&mut harness.cx, |view, window, cx| {
                view.enter_quick_ai("draft prompt");
                view.handle_desktop_key_down(&ctrl("a"), window, cx);
                assert_eq!(
                    view.desktop
                        .as_ref()
                        .expect("desktop")
                        .quick_ai
                        .lock()
                        .expect("quick ai")
                        .prompt,
                    "draft prompt",
                    "Ctrl+A must never wipe the prompt"
                );
                view.handle_desktop_key_down(&ctrl("u"), window, cx);
                assert!(
                    view.desktop
                        .as_ref()
                        .expect("desktop")
                        .quick_ai
                        .lock()
                        .expect("quick ai")
                        .prompt
                        .is_empty(),
                    "Ctrl+U clears the prompt"
                );
            })
            .expect("Ctrl+A / Ctrl+U in Quick AI");
    }

    #[test]
    fn ctrl_v_in_root_never_pastes_the_real_clipboard_in_lab() {
        let mut harness = desktop_harness();
        harness
            .handle
            .update(&mut harness.cx, |view, window, cx| {
                view.handle_desktop_key_down(&ctrl("v"), window, cx);
                assert_eq!(
                    harness.state.snapshot().query,
                    "",
                    "dry-run/lab never reads the host clipboard"
                );
            })
            .expect("Ctrl+V in root");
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
