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
pub mod assets;
pub mod capture;
pub mod deeplink;
pub mod diagnostics;
pub mod hud;
pub mod icons;
pub mod inactivity;
pub mod lab;
pub mod platform;
pub mod search;
pub mod settings;
pub mod shell;
pub mod update;
pub mod views;
pub mod watchdog;

// Backward-compatible re-exports so internal and external callers (`main.rs`,
// `xtask`, integration tests) keep working while modules live in `views/`,
// `shell/`, and `platform/`.
pub use platform::{
    appearance, autostart, clipboard_self_write, focus, game_mode, glass, hotkey, hyper_hook, ime,
    placement, restore_focus, scale, start_menu, taskbar, tray, tray_host, window_lifecycle,
    window_mode,
};
pub use shell::{
    catalog as desktop_catalog, exec as desktop_exec, ext_runtime, hooks as desktop_hooks,
    indexer_client, state as desktop_shell,
};
pub use views::{
    actions as ui_actions, ai_notes as views_ai_notes, calc as ui_calc,
    media_browser as views_media_browser, quick_ai as ui_quick_ai, root as ui_root,
    subviews as ui_subviews, virtual_list as ui_virtual, win_tools as views_win_tools,
};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
use ui_root::{compact_shell_with_favorites, root_shell_motion};
use ui_subviews::{
    clipboard_shell_interactive, emoji_shell_interactive, file_shell_with_quick_look,
    notes_shell_interactive, snippets_shell_interactive, window_switcher_view,
};

/// Window title, also used by the lab layout dump in LAB-02.
pub const WINDOW_TITLE: &str = "Zug";

/// Desktop intents queued by UI click handlers.
///
/// `ui_root`, `ui_actions` and `ui_subviews` render free functions: they can
/// paint a row and receive a `&mut Window`, but they hold no `LauncherView`,
/// so a click cannot call `activate_selected_row` directly. Every interactive
/// element therefore pushes one of the `desktop-*` tokens through
/// [`request_desktop_action`] (or [`desktop_action`], which also schedules the
/// repaint), and the next [`LauncherView::render`] drains the queue through
/// [`LauncherView::pump_desktop_actions`] — the exact same code paths the
/// keyboard uses. Lab events with a `desktop-` prefix land here too, so a
/// `zugctl` scenario can drive the same dispatch headlessly.
static PENDING_DESKTOP_ACTIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Queues one desktop intent (`desktop-activate`, `desktop-toggle-actions`,
/// `desktop-panel-exec:<idx>`, `desktop-subview-back`,
/// `desktop-subview-click:<idx>`, `desktop-clip-filter:<kind>`, …).
pub fn request_desktop_action(action: impl Into<String>) {
    if let Ok(mut queue) = PENDING_DESKTOP_ACTIONS.lock() {
        queue.push(action.into());
    }
}

/// Takes every queued desktop intent (the render pump calls this).
pub fn take_desktop_actions() -> Vec<String> {
    PENDING_DESKTOP_ACTIONS
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default()
}

/// Queues `action` and repaints the window: the one-liner a click handler
/// needs (`on_click(move |_, window, _| desktop_action(window, token))`).
pub fn desktop_action(window: &mut Window, action: impl Into<String>) {
    request_desktop_action(action);
    window.refresh();
}

/// Lets renderer code that only holds the shared `LabAppState` queue a
/// desktop intent with the vocabulary the workers were briefed on:
/// `state.trigger_action("desktop-activate")`.
pub trait DesktopActionExt {
    /// Queues one `desktop-*` intent for the next render.
    fn trigger_action(&self, action: &str);
}

impl DesktopActionExt for LabAppState {
    fn trigger_action(&self, action: &str) {
        request_desktop_action(action.to_owned());
    }
}

/// One Action Panel sub-menu level (`Copy ›`).
///
/// `Enter` on a parent drills in (rather than guessing a child), and the
/// level is painted by [`floating_menu_card`] in the panel's own slot.
#[derive(Clone, Debug)]
struct ActionSubmenu {
    /// Id of the parent action the user opened (`copy`, `open-with`, …).
    parent_id: String,
    /// Parent label, painted as the level's title.
    parent_title: String,
    /// The parent's children, in panel order.
    children: Vec<zug_search::actions::ActionItem>,
    /// Highlighted child index.
    selection: usize,
}

/// One verb of a sub-view Action Panel (`Ctrl+K` inside Clipboard / Files /
/// Notes / Snippets).
#[derive(Clone, Debug, PartialEq, Eq)]
struct SubViewVerb {
    /// Stable id the pump dispatches on (`pin`, `delete`, `reveal`, …).
    id: &'static str,
    /// Row label.
    title: &'static str,
    /// Paints in `palette.danger` (destructive verbs).
    destructive: bool,
}

/// The `Ctrl+K` Action Panel of the active sub-view.
#[derive(Clone, Debug)]
struct SubViewMenu {
    /// Level title (the selected row's title, or the view name).
    title: String,
    /// Verbs the view supports for its selection.
    verbs: Vec<SubViewVerb>,
    /// Highlighted verb index.
    selection: usize,
}

/// Converts a design-token colour to the `0xRRGGBBAA` form GPUI accepts.
pub fn gpui_color(color: Rgba) -> gpui::Rgba {
    gpui::rgba(color.to_hex())
}

/// Whether Windows prefers dark apps right now.
///
/// This is the one OS read the startup theme needs. It goes through
/// [`crate::platform::appearance`] → [`zug_platform::appearance::system_is_dark`],
/// which is dry-run safe: lab and `ZUG_DRY_RUN=1` record the query intent and
/// return the deterministic default (`dark`) or the unit-test override, so a
/// lab launch can never paint a palette from the developer's real desktop and
/// a test can pin either answer with
/// [`zug_platform::appearance::set_test_override`].
pub fn system_prefers_dark() -> bool {
    crate::platform::appearance::system_is_dark()
}

/// Resolves the look a launch starts in — pure, no OS read.
///
/// The precedence, in order:
///
/// 1. `env_override` (`ZUG_THEME` = `light` / `dark`) wins when it parses, so
///    a lab capture pins either palette regardless of the isolated lab
///    `config.toml`.
/// 2. A pinned `config_theme` (`light` / `dark`) always wins over the system:
///    the theme picker persists exactly these strings
///    ([`crate::settings::SettingsState::set_appearance`]), which is what stops
///    a config reload from snapping a light choice back to dark.
/// 3. `system` — and any unknown string, which [`ThemePreference::parse`]
///    treats the same way — follows `system_dark` while `follow_system` (the
///    `follow_system_appearance` setting) is on, and otherwise lands on the
///    default look [`ThemeMode::Dark`] (Zug Midnight Blue).
///
/// `system_dark` is passed in rather than read here so the whole matrix is
/// deterministic in a unit test, in lab, and on a real launch — the caller
/// decides whether the OS is queried.
pub fn startup_theme(
    env_override: Option<&str>,
    config_theme: &str,
    follow_system: bool,
    system_dark: bool,
) -> zug_ui::ThemeMode {
    use crate::platform::appearance::ThemePreference;
    if let Some(mode) = env_override.and_then(zug_ui::ThemeMode::parse) {
        return mode;
    }
    match crate::platform::appearance::theme_from_config(config_theme) {
        ThemePreference::Light => zug_ui::ThemeMode::Light,
        ThemePreference::Dark => zug_ui::ThemeMode::Dark,
        ThemePreference::System if follow_system => {
            if system_dark {
                zug_ui::ThemeMode::Dark
            } else {
                zug_ui::ThemeMode::Light
            }
        }
        // Following the system is off and no fixed theme was picked: keep the
        // shipped default (Zug Midnight Blue) instead of guessing.
        ThemePreference::System => zug_ui::ThemeMode::Dark,
    }
}

/// The look a launch starts in, following the live system preference.
///
/// `ZUG_THEME` (`light` / `dark`) wins, so a lab capture can pin either
/// palette regardless of the isolated lab `config.toml`. A pinned
/// `config_theme` decides next (`dark` = Zug Midnight Blue, `light` = Zug
/// Crisp Ice), and `system` / unknown values follow Windows' apps theme
/// ([`system_prefers_dark`]) — see [`startup_theme`] for the full matrix.
///
/// This is the two-argument form `main.rs` calls today, so it treats
/// `follow_system_appearance` as on (the shipped default).
/// [`theme_for_startup_config`] is the config-aware form that also honours the
/// toggle being off.
pub fn theme_for_startup(env_override: Option<&str>, config_theme: &str) -> zug_ui::ThemeMode {
    startup_theme(env_override, config_theme, true, system_prefers_dark())
}

/// [`theme_for_startup`] over a whole config snapshot.
///
/// The `theme` string picks the look; when it says `system` (or carries an
/// unknown value), `follow_system_appearance` decides whether Windows' apps
/// theme is followed or the default dark look is kept.
pub fn theme_for_startup_config(
    env_override: Option<&str>,
    config: &zug_config::AppConfig,
) -> zug_ui::ThemeMode {
    startup_theme(
        env_override,
        &config.theme,
        config.follow_system_appearance,
        system_prefers_dark(),
    )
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

/// Applies [`theme_for_startup_config`] to the process-wide palette and
/// returns it: the config-aware twin of [`apply_startup_theme`], for the
/// launch / config-reload path that already holds the snapshot.
pub fn apply_startup_theme_config(
    env_override: Option<&str>,
    config: &zug_config::AppConfig,
) -> zug_ui::ThemeMode {
    let mode = theme_for_startup_config(env_override, config);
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
    /// Origin of [`Self::motion_now_ms`]: the clock every live-motion frame is
    /// advanced to. `animations` never reads the wall clock itself, it only
    /// takes the `now_ms` this origin produces.
    motion_origin: Instant,
    /// The desktop shell's live-motion clocks (CORE-09): the close glide, the
    /// compact ↔ expanded travel, the selection slide and the open rim sweep.
    /// One [`animations::LiveMotion::frame`] call per render advances them, and
    /// lab / reduced motion advance it with `animate == false`, which snaps
    /// every clock to its settled value.
    motion: animations::LiveMotion,
    /// Scroll handle the root list tracks, so arrowing past the visible rows
    /// reveals the selection. Owned by the view (instead of `ui_root`'s
    /// thread-local) because the motion-aware shell paints from it: the same
    /// handle then survives across the animated frames.
    root_scroll: gpui::ScrollHandle,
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
    /// Open Action Panel sub-menu level (`Copy ›`). `None` at the top level.
    action_submenu: Option<ActionSubmenu>,
    /// Armed Enter-to-confirm for a destructive panel verb (`Uninstall`):
    /// `(key, armed_at)` — a second deliberate press on the same id within
    /// [`CONFIRM_ARM_WINDOW`] runs it; expiry or any other action disarms it.
    pending_confirm: Option<(String, Instant)>,
    /// Coyote-time debounce for row activation: prevents a double-click on an
    /// already-selected row right after opening from launching the same target twice.
    last_activation: Option<(String, Instant)>,
    /// WIN-17 Switch Windows sub-view: the live MRU windows, its own fuzzy
    /// query and its selection. Owned here (not on `DesktopShell`) because
    /// the shell's constructor is a struct literal and the switcher is the
    /// one surface with no `ActiveSubView` variant, so it renders as a flag.
    window_switcher: desktop_shell::WindowSwitcherState,
    /// Inline composer (`Ctrl+N` in Notes / Snippets). `Some` while the user
    /// is typing a new note or snippet, so the list filter is frozen and the
    /// composer owns every key.
    draft: Option<desktop_shell::DraftEditor>,
    /// Lab events already pumped into the desktop action queue (separate
    /// from `events_seen`, which only feeds the shell-reaction table).
    desktop_events_seen: usize,
    /// A toast-expiry repaint is already scheduled (never two at once).
    toast_repaint_pending: bool,
    /// `Ctrl+K` Action Panel of the active sub-view.
    subview_menu: Option<SubViewMenu>,
}

impl Default for LauncherView {
    fn default() -> Self {
        let app = ConfigStore::from_env().snapshot().app;
        Self::with_config(app.compact_mode, app.reduce_motion)
    }
}

impl LauncherView {
    fn with_config(compact_mode: bool, reduce_motion: bool) -> Self {
        // Compact mode is the bar only: the favorites strip is an opt-in
        // (`Show Favorites in Compact Mode`), so a fresh compact window never
        // force-enables it - the view mode it starts in is exactly the
        // `compact_mode` setting from `config.toml`.
        let window_mode = if compact_mode {
            window_mode::WindowModeConfig::compact()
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
            // A fresh window paints the height its mode wants right now, so
            // the first frame starts no travel and the shell never expands
            // out of the wrong height.
            motion_origin: Instant::now(),
            motion: animations::LiveMotion::new(window_mode::target_height_for(&window_mode)),
            root_scroll: gpui::ScrollHandle::new(),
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
            action_submenu: None,
            pending_confirm: None,
            last_activation: None,
            window_switcher: desktop_shell::WindowSwitcherState::new(),
            draft: None,
            desktop_events_seen: 0,
            toast_repaint_pending: false,
            subview_menu: None,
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
                // EXT-01 / AI-02 / AI-03 / WINT: the newer sub-views own
                // their live state on the shell. Wave 3b-2 paints them.
                ext_host: crate::ext_runtime::ExtensionsHost::from_env(),
                ext_view: None,
                ai_chat: crate::views_ai_notes::AiChatViewState::new(),
                ai_commands: crate::views_ai_notes::AiCommandsViewState::new(),
                floating_note: None,
                translator: crate::views_win_tools::TranslatorViewState::new(),
                calendar: crate::views_win_tools::CalendarViewState::new(
                    crate::desktop_catalog::now_unix_millis(),
                    "Offline",
                ),
                focus_session: crate::views_win_tools::FocusSessionViewState::new(
                    u64::try_from(crate::desktop_catalog::now_unix_millis()).unwrap_or(0),
                ),
                dictation: crate::views_win_tools::DictationViewState::new(),
                browser: crate::views_media_browser::BrowserViewState::new(),
                games: crate::views_media_browser::GamesViewState::new(),
                screenshots: desktop_shell::initial_screenshots_view(),
                quick_look: crate::views_media_browser::QuickLookState::new(),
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

    /// Whether live motion is allowed in this window (CORE-09): a desktop
    /// window, the in-app `reduce_motion` setting off **and** Windows
    /// client-area animations on. Lab and standalone views never animate, so
    /// their paint stays byte-identical to the pre-animation shell.
    fn animate_motion(&self) -> bool {
        self.desktop.is_some()
            && !animations::is_reduced_motion(self.reduce_motion, self.system_animations)
    }

    /// Milliseconds since this view was created: the one clock every
    /// [`animations::LiveMotion`] call is advanced to.
    fn motion_now_ms(&self) -> u64 {
        u64::try_from(self.motion_origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Closes the shared snapshot and asks the `main.rs` poll loop for the
    /// Win32 hide + focus restore.
    fn hide_now(state: &Arc<LabAppState>, hide_requested: &Arc<AtomicBool>) {
        state.close();
        hide_requested.store(true, Ordering::Relaxed);
    }

    /// Closes the launcher: the 80 ms fade when motion is allowed, the
    /// immediate hide otherwise.
    ///
    /// Returns `true` when the glide owns the hide. The caller must then leave
    /// the shared state and `hide_requested` alone: the frame that reports
    /// [`animations::MotionFrame::close_finished`] finalises both through
    /// [`Self::hide_now`]. `false` means the window is already on its way out,
    /// exactly like the pre-animation close (lab, reduced motion, or a close
    /// already in flight).
    fn request_close(
        &mut self,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> bool {
        let now_ms = self.motion_now_ms();
        if self.motion.begin_close(now_ms, self.animate_motion()) {
            // The glide's first step is painted on the next frame.
            cx.notify();
            return true;
        }
        Self::hide_now(state, hide_requested);
        false
    }

    /// Closes any floating panel level (Action Panel sub-menu, sub-view
    /// `Ctrl+K` panel) and disarms the confirm guard: every view switch
    /// starts from a clean surface.
    fn clear_panel_menus(&mut self) {
        // Any surface entry cancels a close glide that is still painting: the
        // user asked for something else, so the shell must stay up (a reopen
        // mid-close is never left half-faded).
        self.motion.cancel_close();
        self.action_submenu = None;
        self.subview_menu = None;
        self.pending_confirm = None;
        // A view switch also drops a half-typed composer and closes the
        // Switch Windows sub-view: two surfaces are never mounted at once
        // (the switcher is a flag, so nothing else would reset it).
        self.draft = None;
        self.window_switcher.exit();
    }

    /// Opens the Clipboard History sub-view on the desktop shell
    /// (DESK-04B): Enter on `Clipboard History`, or a Win+V hook
    /// trigger from `main.rs`. Leaves inline Quick AI, so the requested
    /// view is the one that renders. No-op for lab/standalone views.
    pub fn open_clipboard_history(&mut self) {
        self.clear_panel_menus();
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
        self.clear_panel_menus();
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::FileSearch;
            desktop.files.enter(prefill);
        }
    }

    /// Opens the inline Emoji & Symbols picker (WINT-09).
    pub fn open_emoji_picker(&mut self) {
        self.clear_panel_menus();
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::EmojiPicker;
            desktop.emoji.enter();
        }
    }

    /// Opens the inline Markdown Notes browser (WINT-13).
    pub fn open_notes(&mut self) {
        self.clear_panel_menus();
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::Notes;
            desktop.notes.enter();
        }
    }

    /// Opens the inline Snippets browser (SNIP-03).
    pub fn open_snippets(&mut self) {
        self.clear_panel_menus();
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::Snippets;
            desktop.snippets.enter();
        }
    }

    /// Opens the Switch Windows sub-view (WIN-17): the live MRU window list
    /// the `Switch Windows` row stands for.
    ///
    /// The root query is cleared (and the shell returned to root) first, so
    /// typing filters windows instead of a hidden root search, and Esc lands
    /// on an empty root list. Focus needs no work: the root element tracks
    /// `desktop.focus` on every render.
    pub fn open_window_switcher(&mut self, state: &Arc<LabAppState>) {
        // Also drops a half-typed composer, so the switcher starts clean.
        self.clear_panel_menus();
        // `Backspace` is the only public way to shrink the root query, so the
        // replay is bounded by the query's own length.
        for _ in 0..state.snapshot().query.chars().count() {
            let _ = state.press_key("backspace");
        }
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.sub_view = desktop_shell::ActiveSubView::Root;
        }
        self.window_switcher.enter();
    }

    /// Returns the desktop shell to root search. No-op for
    /// lab/standalone views.
    pub fn enter_root(&mut self) {
        // Esc always lands on a clean root search: the composer is dropped and
        // the switcher closed by `clear_panel_menus`, and a FILE-07 Quick Look
        // overlay never outlives the File Search list it previews.
        self.clear_panel_menus();
        if let Some(desktop) = &mut self.desktop {
            exit_quick_ai(desktop);
            desktop.quick_look.close();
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
        self.clear_panel_menus();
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
                    self.request_close(&state, &hide_requested, cx);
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
            // EXT-01 / AI-02 / AI-03 / WINT: the shell owns these views; the
            // outcome only names them (Wave 3b-2 paints them).
            ExecOutcome::OpenSubView(view) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.open_sub_view(view);
                }
                (true, None)
            }
            ExecOutcome::OpenExtension(state) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.open_extension_view(*state);
                }
                (true, None)
            }
            // WIN-17: the switcher is its own view (not an `ActiveSubView`), so
            // it mounts through `open_window_switcher` — the same entry point
            // the root row uses.
            ExecOutcome::OpenWindowSwitcher => {
                self.open_window_switcher(&state);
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
    ///
    /// The favorites strip keeps whatever [`Self::set_show_favorites_in_compact`]
    /// last published (off, i.e. the `config.toml` default): switching mode is
    /// not the same decision as showing the strip.
    pub fn refresh_window_mode(&mut self, compact_mode: bool) {
        let show_favorites = self.window_mode.show_favorites_in_compact;
        self.window_mode = if compact_mode {
            window_mode::WindowModeConfig::compact()
        } else {
            window_mode::WindowModeConfig::expanded()
        };
        self.window_mode.show_favorites_in_compact = show_favorites;
    }

    /// Publishes the `Show Favorites in Compact Mode` setting.
    pub fn set_show_favorites_in_compact(&mut self, show: bool) {
        self.window_mode.show_favorites_in_compact = show;
    }

    /// Whether the compact bar paints the favorites strip.
    pub fn show_favorites_in_compact(&self) -> bool {
        self.window_mode.show_favorites_in_compact
    }

    /// Logical height (in DIPs) to clip the OS window to for click-through in
    /// Compact mode, or `None` when the full `750×474` window is active.
    ///
    /// The snapshot view reads `launcher` (every `LabAppState` snapshot) or
    /// `root` (older fixture dumps); anything else - the `actions` view, a
    /// desktop sub-view, or the Settings route - keeps the full window, so the
    /// Action Panel or the Settings pane is never clipped behind a 64 px bar.
    pub fn visible_clip_height(&self) -> Option<f32> {
        if self.settings_open {
            return None;
        }
        if let Some(desktop) = &self.desktop {
            if desktop.sub_view != desktop_shell::ActiveSubView::Root {
                return None;
            }
        }
        // A compact ↔ expanded travel needs the whole window: cropping to the
        // bar mid-travel would chop the shell it is growing into, so the OS
        // clip is applied on the frame after the travel settles.
        if self.motion.height_in_flight() {
            return None;
        }
        let snapshot = self.app_state.as_ref().map(|s| s.snapshot())?;
        if !matches!(snapshot.view.as_str(), "launcher" | "root") {
            return None;
        }
        if snapshot.actions_open {
            // The Action Panel hangs below the bar: the full window must stay
            // clickable while it is open.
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
        self.clear_panel_menus();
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

    /// Applies `mutate` to the Settings search box query when Settings is mounted.
    fn with_settings_query(&mut self, mutate: impl FnOnce(&mut String)) {
        if let Some(view) = &self.settings {
            let mut query = view.state().model_snapshot().query;
            mutate(&mut query);
            view.state().set_query(query);
        }
    }

    /// Appends `text` to the Settings search box.
    fn push_settings_text(&mut self, text: &str) {
        self.with_settings_query(|query| query.push_str(text));
    }

    /// Pops one character from the Settings search box.
    fn pop_settings_char(&mut self) {
        self.with_settings_query(|query| {
            query.pop();
        });
    }

    /// Clears the Settings search box (first `Esc` while it is
    /// non-empty; a second `Esc` closes Settings).
    fn clear_settings_query(&mut self) {
        self.with_settings_query(String::clear);
    }

    /// Closes the Action Panel if it is open and resets the
    /// highlight to the primary action.
    fn close_action_panel(&mut self, snapshot: &StateSnapshot, state: &Arc<LabAppState>) {
        if snapshot.actions_open {
            let _ = state.press_key("ctrl+k");
        }
        self.action_selection = 0;
        self.pending_confirm = None;
        // F25: a closed panel must not remember where it was scrolled to, or
        // the next `Ctrl+K` opens on row 0 with the list still at the bottom.
        ui_actions::reset_reveal();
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
        if self.is_duplicate_activation(&row.id, Instant::now()) {
            return;
        }
        // Quick AI row also opens the inline Quick AI shell
        // (Tab does the same from anywhere in root search).
        if row.id == "quick-ai" {
            crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
            quick_ai
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .enter(&snapshot.query);
            cx.notify();
            return;
        }
        // WIN-17: `Switch Windows` mounts the live switcher instead of moving
        // the target window, so the row never reaches
        // `SWITCH_WINDOWS_UNWIRED`.
        if desktop_exec::is_window_switcher_row(&row.id) {
            crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
            self.open_window_switcher(state);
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
                    self.request_close(state, hide_requested, cx);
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
            desktop_exec::ExecOutcome::OpenSubView(view) => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                if let Some(desktop) = &mut self.desktop {
                    desktop.open_sub_view(view);
                }
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenExtension(state) => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                if let Some(desktop) = &mut self.desktop {
                    desktop.open_extension_view(*state);
                }
                cx.notify();
            }
            desktop_exec::ExecOutcome::OpenWindowSwitcher => {
                crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
                self.open_window_switcher(state);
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

    /// Executes the highlighted Action Panel row on `Enter` and closes the
    /// panel cleanly.
    ///
    /// With a sub-menu level open (`Copy ›`) `Enter` runs the highlighted
    /// child; otherwise the highlighted top-level action is dispatched. The
    /// panel closes *first* so the outcome paints without the panel still
    /// overlaying the list.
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
        if let Some(submenu) = self.action_submenu.take() {
            let index =
                ui_actions::clamp_action_selection(submenu.selection, submenu.children.len());
            if let Some(child) = submenu.children.get(index).cloned() {
                self.close_action_panel(snapshot, state);
                self.execute_action_verb(
                    &child,
                    snapshot,
                    state,
                    exec,
                    hide_requested,
                    quit_requested,
                    quick_ai,
                    cx,
                );
            } else {
                cx.notify();
            }
            return;
        }
        let actions = ui_actions::actions_for_snapshot_filtered(snapshot, &self.action_query);
        if actions.is_empty() {
            self.close_action_panel(snapshot, state);
            cx.notify();
            return;
        }
        let index = ui_actions::clamp_action_selection(self.action_selection, actions.len());
        let action = actions[index].clone();
        let uninstall_row_id = snapshot.rows.get(snapshot.selection).map(|r| r.id.clone());
        let now = Instant::now();
        let arming_uninstall = action.id == "uninstall"
            && uninstall_row_id.as_deref().is_some_and(|id| {
                !self.is_confirm_armed_for(&Self::uninstall_confirm_key(id), now)
            });
        if !arming_uninstall && !action.is_submenu() {
            let saved_confirm = self.pending_confirm.clone();
            self.close_action_panel(snapshot, state);
            if action.id == "uninstall" {
                self.pending_confirm = saved_confirm;
            }
        }
        self.execute_action_verb(
            &action,
            snapshot,
            state,
            exec,
            hide_requested,
            quit_requested,
            quick_ai,
            cx,
        );
    }

    /// The panel entry that advertises the `Ctrl+C` chip, if the open panel
    /// shows one.
    ///
    /// Every copy verb carries the chip (`copy-name`, `copy-path`,
    /// `copy-result`, …), some of them inside the `Copy ›` sub-menu, so the
    /// search walks the whole tree — the visible top level first, then each
    /// sub-menu's children — and respects the panel filter: a filtered-out
    /// copy entry is never dispatched behind the user's back.
    fn copy_chip_action(
        &self,
        snapshot: &StateSnapshot,
    ) -> Option<zug_search::actions::ActionItem> {
        fn find(
            actions: &[zug_search::actions::ActionItem],
        ) -> Option<zug_search::actions::ActionItem> {
            actions
                .iter()
                .find(|action| {
                    !action.is_submenu() && action.shortcut_label().eq_ignore_ascii_case("ctrl+c")
                })
                .cloned()
                .or_else(|| actions.iter().find_map(|action| find(&action.children)))
        }
        if let Some(submenu) = &self.action_submenu {
            return find(&submenu.children);
        }
        find(&ui_actions::actions_for_snapshot_filtered(
            snapshot,
            &self.action_query,
        ))
    }

    /// Expiry window for a destructive two-press confirmation arm (`Uninstall`).
    const CONFIRM_ARM_WINDOW: Duration = Duration::from_secs(4);
    /// Coyote-time debounce window against accidental double-activation on the
    /// same row id (e.g. double-clicking the top row right after opening).
    const ACTIVATE_DEBOUNCE: Duration = Duration::from_millis(250);

    /// Key the Uninstall confirm is armed on: the exact row id.
    fn uninstall_confirm_key(row_id: &str) -> String {
        format!("uninstall:{row_id}")
    }

    /// Currently armed confirm key, if any.
    #[cfg(test)]
    fn pending_confirm_key(&self) -> Option<&str> {
        self.pending_confirm.as_ref().map(|(key, _)| key.as_str())
    }

    /// Whether `pending_confirm` is currently armed for `key` and has not expired.
    fn is_confirm_armed_for(&self, key: &str, now: Instant) -> bool {
        self.pending_confirm.as_ref().is_some_and(|(armed, at)| {
            armed == key && now.saturating_duration_since(*at) <= Self::CONFIRM_ARM_WINDOW
        })
    }

    /// Returns `true` if activating `row_id` at `now` is within the coyote-time
    /// debounce window for the same row; otherwise records this activation.
    fn is_duplicate_activation(&mut self, row_id: &str, now: Instant) -> bool {
        if let Some((last_id, at)) = &self.last_activation {
            if last_id == row_id && now.saturating_duration_since(*at) < Self::ACTIVATE_DEBOUNCE {
                return true;
            }
        }
        self.last_activation = Some((row_id.to_owned(), now));
        false
    }

    /// Handles one Uninstall press for `row_id` at `now` and reports whether
    /// this is the confirming press.
    ///
    /// The first press arms `pending_confirm` (the panel stays open); a
    /// second deliberate press on the *same* row within [`Self::CONFIRM_ARM_WINDOW`]
    /// confirms and clears it. Arming on App A therefore never confirms App B,
    /// and a stale arm decays safely.
    fn press_uninstall_at(&mut self, row_id: Option<&str>, now: Instant) -> bool {
        let Some(key) = row_id.map(Self::uninstall_confirm_key) else {
            self.pending_confirm = None;
            return false;
        };
        if self.is_confirm_armed_for(&key, now) {
            self.pending_confirm = None;
            true
        } else {
            self.pending_confirm = Some((key, now));
            false
        }
    }

    /// Handles one Uninstall press for `row_id` using the current wall clock.
    fn press_uninstall(&mut self, row_id: Option<&str>) -> bool {
        self.press_uninstall_at(row_id, Instant::now())
    }

    /// Runs one Action Panel verb for the snapshot's selected row.
    ///
    /// A sub-menu parent (`Copy ›`, `Open With… ›`, `Convert To… ›`) drills
    /// into its children instead of guessing one, and every leaf runs a real
    /// engine ([`desktop_exec::execute_app_row_action`],
    /// [`desktop_exec::execute_file_action`], the calculator's own currency
    /// conversion, or the Settings route). Nothing dead-ends on a
    /// "isn't available here yet" toast any more.
    #[allow(clippy::too_many_arguments)] // Desktop dispatch splits cloned Arc handles from &mut self.
    fn execute_action_verb(
        &mut self,
        action: &zug_search::actions::ActionItem,
        snapshot: &StateSnapshot,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        quick_ai: &Arc<Mutex<desktop_shell::QuickAiState>>,
        cx: &mut Context<Self>,
    ) {
        if action.is_submenu() {
            // Drill in: the children are the real verbs, so the next Enter
            // runs the highlighted one and Esc comes back to this level.
            self.action_submenu = Some(ActionSubmenu {
                parent_id: action.id.clone(),
                parent_title: action.title.clone(),
                children: action.children.clone(),
                selection: 0,
            });
            self.show_desktop_toast(
                format!(
                    "{}: Up/Down to choose, Enter to run, Esc to go back",
                    action.title
                ),
                hud::ToastKind::Info,
            );
            cx.notify();
            return;
        }
        // Any verb other than the armed one disarms the confirm guard, so a
        // stray Enter can never uninstall something the user forgot about.
        if action.id != "uninstall" {
            self.pending_confirm = None;
        }
        let row = snapshot.rows.get(snapshot.selection).cloned();
        match action.id.as_str() {
            "toggle-favorite" => {
                if let Some(row) = &row {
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
            id if id.starts_with("convert-") => {
                let target = match id {
                    "convert-usd" => "USD",
                    "convert-eur" => "EUR",
                    "convert-gbp" => "GBP",
                    _ => "",
                };
                match converted_copy_text(&snapshot.query, target) {
                    Some(text) => self.copy_action_text(&text, exec),
                    None => self.show_desktop_toast(
                        format!("No {} conversion for this expression", target),
                        hud::ToastKind::Info,
                    ),
                }
                cx.notify();
            }
            // App verbs: the engines in `desktop_exec` own launch, quit,
            // uninstall, elevation and Explorer reveal.
            "open-new-window" => self.run_app_action(
                desktop_exec::AppAction::OpenNewWindow,
                false,
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            "run-as-admin" => self.run_app_action(
                desktop_exec::AppAction::RunAsAdmin,
                false,
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            "quit" => self.run_app_action(
                desktop_exec::AppAction::Quit,
                false,
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            "uninstall" => {
                // Enter-to-confirm, keyed on the exact row ID so arming on App A
                // can never unconfirmed-uninstall App B. The first press arms
                // `pending_confirm` while keeping the panel open; the second
                // press on the same app runs the uninstall.
                let confirmed = self.press_uninstall(row.as_ref().map(|r| r.id.as_str()));
                self.run_app_action(
                    desktop_exec::AppAction::Uninstall,
                    confirmed,
                    snapshot,
                    state,
                    exec,
                    hide_requested,
                    quit_requested,
                    cx,
                );
            }
            "properties" => self.run_app_action(
                desktop_exec::AppAction::Properties,
                false,
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            "reveal" => {
                if row.as_ref().is_some_and(|row| row.tag == "Application") {
                    self.run_app_action(
                        desktop_exec::AppAction::Reveal,
                        false,
                        snapshot,
                        state,
                        exec,
                        hide_requested,
                        quit_requested,
                        cx,
                    );
                } else {
                    self.run_file_action(
                        "reveal",
                        snapshot,
                        state,
                        exec,
                        hide_requested,
                        quit_requested,
                        cx,
                    );
                }
            }
            "reveal-in-explorer" => self.run_file_action(
                "reveal",
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            "move-to-bin" => self.run_file_action(
                "move-to-bin",
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            "open-with" => self.run_file_action(
                "open-with",
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            id @ ("open-with-notepad" | "open-with-vscode" | "open-with-terminal"
            | "open-with-explorer") => self.run_file_action(
                id,
                snapshot,
                state,
                exec,
                hide_requested,
                quit_requested,
                cx,
            ),
            "rename" => {
                // A rename needs a name. Instead of a toast that goes nowhere,
                // reveal the row in Explorer and hand over the F2 chord there.
                let name = row
                    .as_ref()
                    .map(|row| row.title.clone())
                    .unwrap_or_default();
                self.show_desktop_toast(
                    format!("Press F2 in Explorer to rename \u{201C}{name}\u{201D}"),
                    hud::ToastKind::Info,
                );
                self.run_file_action(
                    "reveal",
                    snapshot,
                    state,
                    exec,
                    hide_requested,
                    quit_requested,
                    cx,
                );
            }
            "edit-command" => {
                self.open_settings_route();
                if let Some(view) = &self.settings {
                    view.state().select_page(SettingsPage::Shortcuts);
                }
                self.show_desktop_toast(
                    "Commands are edited in Settings \u{203A} Shortcuts".to_owned(),
                    hud::ToastKind::Info,
                );
                cx.notify();
            }
            "open-setting" => {
                let page = row
                    .as_ref()
                    .and_then(|row| row.id.strip_prefix("settings:"))
                    .and_then(|rest| rest.split('/').next())
                    .and_then(SettingsPage::from_id);
                self.open_settings_route();
                if let Some(page) = page {
                    if let Some(view) = &self.settings {
                        view.state().select_page(page);
                    }
                }
                cx.notify();
            }
            "reset-setting" => {
                let entry = row
                    .as_ref()
                    .and_then(|row| row.id.strip_prefix("settings:"))
                    .and_then(|rest| rest.split('/').nth(1))
                    .map(str::to_owned);
                self.open_settings_route();
                let message = match (self.settings.as_ref(), entry) {
                    (Some(view), Some(entry)) => match view.state().reset_entry(&entry) {
                        Ok(()) => format!("Reset {entry} to its default"),
                        Err(err) => format!("Error: {err}"),
                    },
                    _ => "This row has no setting to reset".to_owned(),
                };
                self.show_desktop_toast(message, hud::ToastKind::Info);
                cx.notify();
            }
            "open-calculator" => {
                let outcome = {
                    let mut guard = exec.lock().expect("desktop exec lock poisoned");
                    let id = guard
                        .catalog
                        .items()
                        .iter()
                        .find(|item| {
                            item.kind == zug_search::ItemKind::App
                                && item.title.eq_ignore_ascii_case("Calculator")
                        })
                        .map(|item| item.id.clone());
                    match id {
                        Some(id) => desktop_exec::execute_desktop_row(&id, "", &mut guard),
                        None => desktop_exec::ExecOutcome::Failed(
                            "Calculator is not in the app catalog".to_owned(),
                        ),
                    }
                };
                self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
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
                    format!("Action '{}' is not supported on this row", action.title),
                    hud::ToastKind::Info,
                );
                cx.notify();
            }
        }
    }

    /// Applies one [`desktop_exec::ExecOutcome`] exactly like `Enter` on a
    /// root row: toasts, launcher hide, Settings / sub-view routes, quit.
    fn apply_exec_outcome(
        &mut self,
        outcome: desktop_exec::ExecOutcome,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_exec::ExecOutcome;
        match outcome {
            ExecOutcome::Executed {
                toast,
                hide_launcher,
            } => {
                if !toast.is_empty() {
                    self.show_desktop_toast(toast, hud::ToastKind::Success);
                }
                if hide_launcher {
                    self.request_close(state, hide_requested, cx);
                }
            }
            ExecOutcome::NeedsConfirm { toast } => {
                self.show_desktop_toast(toast, hud::ToastKind::Info);
            }
            ExecOutcome::OpenSettings(page) => {
                self.open_settings_route();
                if let Some(page) = page {
                    if let Some(view) = &self.settings {
                        view.state().select_page(page);
                    }
                }
            }
            ExecOutcome::OpenClipboardHistory => self.open_clipboard_history(),
            ExecOutcome::OpenFileSearch => self.open_file_search(""),
            ExecOutcome::OpenQuickAi => self.enter_quick_ai(""),
            ExecOutcome::OpenEmojiPicker => self.open_emoji_picker(),
            ExecOutcome::OpenNotes => self.open_notes(),
            ExecOutcome::OpenSnippets => self.open_snippets(),
            // EXT-01 / AI-02 / AI-03 / WINT: open the named view; its state
            // already lives on the shell.
            ExecOutcome::OpenSubView(view) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.open_sub_view(view);
                }
            }
            ExecOutcome::OpenExtension(state) => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.open_extension_view(*state);
                }
            }
            ExecOutcome::OpenWindowSwitcher => self.open_window_switcher(state),
            ExecOutcome::Quit => quit_requested.store(true, Ordering::Relaxed),
            ExecOutcome::Failed(err) => {
                self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
            }
        }
        cx.notify();
    }

    /// Runs one [`desktop_exec::AppAction`] on the selected row's app and
    /// reports the engine's own outcome (including the uninstall confirm).
    #[allow(clippy::too_many_arguments)] // Desktop dispatch splits cloned Arc handles from &mut self.
    fn run_app_action(
        &mut self,
        verb: desktop_exec::AppAction,
        confirmed: bool,
        snapshot: &StateSnapshot,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = snapshot.rows.get(snapshot.selection) else {
            self.show_desktop_toast("Select a row first".to_owned(), hud::ToastKind::Info);
            cx.notify();
            return;
        };
        let outcome = {
            let guard = exec.lock().expect("desktop exec lock poisoned");
            desktop_exec::execute_app_row_action(verb, &row.id, &guard, confirmed)
        };
        if let desktop_exec::ExecOutcome::NeedsConfirm { toast } = &outcome {
            // Arm the confirm scoped to this exact row and bounded by CONFIRM_ARM_WINDOW.
            self.pending_confirm = Some((format!("{}:{}", verb.id(), row.id), Instant::now()));
            self.show_desktop_toast(toast.clone(), hud::ToastKind::Info);
            cx.notify();
            return;
        }
        self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
    }

    /// Runs one Action Panel file verb on the selected row's real path.
    #[allow(clippy::too_many_arguments)] // Desktop dispatch splits cloned Arc handles from &mut self.
    fn run_file_action(
        &mut self,
        action_id: &str,
        snapshot: &StateSnapshot,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let path = selected_row_item(snapshot, exec).and_then(|item| item.path);
        let Some(path) = path else {
            self.show_desktop_toast(
                format!("{} needs a file row", action_id),
                hud::ToastKind::Info,
            );
            cx.notify();
            return;
        };
        let outcome = desktop_exec::execute_file_action(action_id, &path);
        self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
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
        // The dry-run detail lands in the lab transcript and the debug
        // report: record only the length, never the copied text.
        let is_dry_run =
            zug_platform::skip_if_dry_run("clipboard-write", format!("chars={}", text.len()));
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

    // ── Desktop click pump (ui_root / ui_actions / ui_subviews) ─────

    /// Runs every desktop intent queued by a UI click handler, plus every
    /// lab `action` event whose detail starts with `desktop-`.
    ///
    /// This is the one place a renderer's click becomes a real action, and
    /// every token goes through the method the keyboard already uses — so a
    /// click and a key can never drift apart.
    fn pump_desktop_actions(&mut self, snapshot: &StateSnapshot, cx: &mut Context<Self>) {
        // Two sources feed one pump: `ui_root` / `ui_actions` queue through
        // `request_desktop_action` (with the state's `trigger_action` shim),
        // and `ui_subviews` queues through `desktop_shell::emit_ui_action`.
        // Draining both here is what makes every click land.
        let mut actions = take_desktop_actions();
        actions.extend(desktop_shell::take_ui_actions());
        if self.desktop_events_seen < snapshot.events.len() {
            for event in &snapshot.events[self.desktop_events_seen..] {
                if event.kind == "action" && event.detail.starts_with("desktop-") {
                    actions.push(event.detail.clone());
                }
            }
            self.desktop_events_seen = snapshot.events.len();
        }
        if actions.is_empty() {
            return;
        }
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
        for action in actions {
            if let Some(index) = action
                .strip_prefix("desktop-subview-click:")
                .and_then(|index| index.trim().parse::<usize>().ok())
            {
                // WIN-17: a click on a switchable window focuses it, exactly
                // like `Enter` on the highlighted row.
                if self.window_switcher.open {
                    self.window_switcher.selection = index;
                    self.focus_selected_window(&state, &hide_requested, cx);
                    continue;
                }
                self.select_and_activate_subview_row(index, &state, &exec, &hide_requested, cx);
                continue;
            }
            if let Some(kind) = action.strip_prefix("desktop-clip-filter:") {
                // The pill sets the shell's own stateful filter (which also
                // resets the selection): one source of truth for the list, the
                // pills and the `Ctrl+K` verbs. An unknown kind is ignored.
                if zug_clip::view::KindFilter::parse(kind).is_some() {
                    if let Some(desktop) = &mut self.desktop {
                        desktop.clipboard.set_filter(kind);
                    }
                    cx.notify();
                }
                continue;
            }
            // A window verb from the switcher's `Ctrl+K` panel or a footer
            // chip (`switch-focus`, `switch-minimize`, `switch-close`, …).
            if let Some(window_action) = action
                .strip_prefix("desktop-window-action:")
                .and_then(window_action_for)
            {
                self.apply_switcher_window_action(window_action, cx);
                continue;
            }
            if let Some(index) = action
                .strip_prefix("desktop-panel-exec-child:")
                .and_then(|index| index.trim().parse::<usize>().ok())
            {
                // A click on a sub-menu row: highlight it, then run it through
                // the same path `Enter` on that level takes.
                if let Some(submenu) = self.action_submenu.as_mut() {
                    submenu.selection = index;
                }
                self.execute_selected_action(
                    snapshot,
                    &state,
                    &exec,
                    &hide_requested,
                    &quit_requested,
                    &quick_ai,
                    cx,
                );
                continue;
            }
            if let Some(index) = action
                .strip_prefix("desktop-panel-exec:")
                .and_then(|index| index.trim().parse::<usize>().ok())
            {
                self.action_selection = index;
                self.execute_selected_action(
                    snapshot,
                    &state,
                    &exec,
                    &hide_requested,
                    &quit_requested,
                    &quick_ai,
                    cx,
                );
                continue;
            }
            if let Some(index) = action
                .strip_prefix("desktop-subview-verb:")
                .and_then(|index| index.trim().parse::<usize>().ok())
            {
                self.execute_subview_verb(
                    index,
                    &state,
                    &exec,
                    &hide_requested,
                    &quit_requested,
                    cx,
                );
                continue;
            }
            match action.as_str() {
                "desktop-activate" => {
                    if self.window_switcher.open {
                        self.focus_selected_window(&state, &hide_requested, cx);
                    } else {
                        self.activate_selected_row(
                            snapshot,
                            &state,
                            &exec,
                            &hide_requested,
                            &quit_requested,
                            &quick_ai,
                            cx,
                        );
                    }
                }
                "desktop-toggle-actions" => {
                    let _ = state.press_key("ctrl+k");
                    self.action_selection = 0;
                    self.action_query.clear();
                    self.action_submenu = None;
                    // Opening starts the panel at row 0 of a list scrolled to
                    // the top (F25), whichever way it was last left.
                    ui_actions::reset_reveal();
                    cx.notify();
                }
                "desktop-subview-back" => {
                    self.subview_menu = None;
                    self.enter_root();
                    cx.notify();
                }
                "desktop-dismiss-toast" => {
                    self.toast_manager.dismiss_all();
                    cx.notify();
                }
                _ => {}
            }
        }
    }

    /// Selects sub-view row `index` and runs it: the click path for a
    /// Clipboard / File / Emoji / Notes / Snippet row, which is exactly the
    /// `Enter` path once the selection is set.
    fn select_and_activate_subview_row(
        &mut self,
        index: usize,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        match self.active_sub_view() {
            desktop_shell::ActiveSubView::ClipboardHistory => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.clipboard.selection = index;
                }
                self.handle_clipboard_key(
                    &DesktopKeyAction::Activate,
                    state,
                    exec,
                    hide_requested,
                    cx,
                );
            }
            desktop_shell::ActiveSubView::FileSearch => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.files.selection = index;
                }
                self.handle_file_key(&DesktopKeyAction::Activate, state, exec, hide_requested, cx);
            }
            desktop_shell::ActiveSubView::EmojiPicker => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.emoji.selection = index;
                }
                self.handle_emoji_key(&DesktopKeyAction::Activate, state, exec, hide_requested, cx);
            }
            desktop_shell::ActiveSubView::Notes => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.notes.selection = index;
                }
                self.handle_notes_key(&DesktopKeyAction::Activate, state, exec, hide_requested, cx);
            }
            desktop_shell::ActiveSubView::Snippets => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.snippets.selection = index;
                }
                self.handle_snippets_key(
                    &DesktopKeyAction::Activate,
                    state,
                    exec,
                    hide_requested,
                    cx,
                );
            }
            desktop_shell::ActiveSubView::Root | desktop_shell::ActiveSubView::QuickAi => {
                cx.notify();
            }
            // EXT-01 / AI-02 / AI-03 / WINT: row clicks in the newer views
            // land here until Wave 3b-2 routes their keys; repaint only.
            _ => {
                cx.notify();
            }
        }
    }

    /// The Clipboard History kind filter.
    ///
    /// [`desktop_shell::ClipboardHistoryState::filter`] is the single source
    /// of truth: the pills set it, and the list rows, the `Enter` path and the
    /// `Ctrl+K` verbs all read it, so they can never disagree.
    fn clipboard_filter(&self) -> zug_clip::view::KindFilter {
        self.desktop
            .as_ref()
            .map(|desktop| desktop.clipboard.filter)
            .unwrap_or(zug_clip::view::KindFilter::All)
    }

    // ── Switch Windows (WIN-17) ──

    /// Switch Windows keys.
    ///
    /// Typing filters the live window list, Up/Down move the selection,
    /// Home/End jump to the first/last row, `Enter` focuses the window and
    /// hides the launcher, `Esc` returns to root search and `Ctrl+K` opens the
    /// per-window verbs (Focus / Minimize / Close / Fullscreen).
    fn handle_window_switcher_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        action: &desktop_shell::DesktopKeyAction,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        // Home/End live in the sub-view chord table rather than in
        // `DesktopKeyAction`, exactly like every other list view.
        match desktop_shell::map_subview_key(keystroke) {
            Some(desktop_shell::SubviewKeyAction::Home) => {
                self.window_switcher.select_edge(false);
                cx.notify();
                return;
            }
            Some(desktop_shell::SubviewKeyAction::End) => {
                self.window_switcher.select_edge(true);
                cx.notify();
                return;
            }
            _ => {}
        }
        match action {
            DesktopKeyAction::Escape => self.enter_root(),
            DesktopKeyAction::ToggleActions => self.open_subview_menu(cx),
            DesktopKeyAction::Activate => {
                self.focus_selected_window(state, hide_requested, cx);
                return;
            }
            DesktopKeyAction::Backspace => {
                self.window_switcher.pop_char();
            }
            DesktopKeyAction::Up | DesktopKeyAction::ShiftTab => {
                self.window_switcher.move_selection(-1);
            }
            DesktopKeyAction::Down => {
                self.window_switcher.move_selection(1);
            }
            DesktopKeyAction::Type(text) => {
                self.window_switcher.push_text(text);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Focuses the highlighted window and closes the switcher (`Enter`, a row
    /// click or the menu's `Focus` verb): the launcher hides, like Raycast's
    /// switcher. A failure keeps the list open and says why.
    fn focus_selected_window(
        &mut self,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.window_switcher.selected() else {
            self.show_desktop_toast("No window to switch to".to_owned(), hud::ToastKind::Info);
            cx.notify();
            return;
        };
        match self
            .window_switcher
            .apply(zug_wm::switcher::SwitcherAction::Focus)
        {
            Ok(applied) => {
                let toast = if applied.dry_run {
                    format!("Dry run: switch to {}", row.title)
                } else {
                    format!("Switched to {}", row.title)
                };
                self.window_switcher.exit();
                self.request_close(state, hide_requested, cx);
                self.show_desktop_toast(toast, hud::ToastKind::Success);
            }
            Err(err) => {
                self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
            }
        }
        cx.notify();
    }

    /// Runs one per-window verb on the highlighted window and re-enumerates
    /// the MRU list, because the window may have moved, been restored or
    /// vanished. Dry-run records the intent and never touches the host.
    fn apply_switcher_window_action(
        &mut self,
        action: zug_wm::switcher::SwitcherAction,
        cx: &mut Context<Self>,
    ) {
        use zug_wm::switcher::SwitcherAction;
        if !self.window_switcher.open {
            cx.notify();
            return;
        }
        let Some(row) = self.window_switcher.selected() else {
            self.show_desktop_toast("No window selected".to_owned(), hud::ToastKind::Info);
            cx.notify();
            return;
        };
        let verb = match action {
            SwitcherAction::Focus => "Switched to",
            SwitcherAction::Minimize => "Minimized",
            SwitcherAction::Close => "Closed",
            SwitcherAction::Fullscreen => "Fullscreen",
            SwitcherAction::MinimizeToTray => "Sent to tray",
        };
        match self.window_switcher.apply(action) {
            Ok(applied) => {
                let toast = if applied.dry_run {
                    format!("Dry run: {verb} {}", row.title)
                } else {
                    format!("{verb} {}", row.title)
                };
                self.window_switcher.refresh();
                self.show_desktop_toast(toast, hud::ToastKind::Success);
            }
            Err(err) => {
                self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
            }
        }
        cx.notify();
    }

    // ── Inline composers (Ctrl+N) ──

    /// The composer owns every key while it is open: typing edits the focused
    /// field, `Tab`/`Shift+Tab` move the caret, `Enter` commits through
    /// [`desktop_shell::DesktopShell::commit_draft`] and `Esc` cancels.
    ///
    /// Returns whether the key was consumed, so an unmatched one still falls
    /// through to the list.
    fn handle_draft_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        use desktop_shell::DesktopKeyAction;
        // `Ctrl+V` pastes the clipboard's text into the caret's field. The
        // clipboard read is dry-run/lab gated exactly like root search
        // ([`desktop_shell::clipboard_paste_text`]), so a lab instance can
        // never paste the developer's real clipboard into a draft. A body
        // keeps its newlines; a single-line title/keyword flattens them, so a
        // pasted paragraph can never break the composer's layout or commit.
        if desktop_shell::is_clipboard_paste(keystroke) {
            if let Some(text) = desktop_shell::clipboard_paste_text() {
                if let Some(draft) = &mut self.draft {
                    let body_field = draft.field_count().saturating_sub(1);
                    let text = if draft.field == body_field {
                        text.replace("\r\n", "\n")
                    } else {
                        text.replace(['\r', '\n'], " ")
                    };
                    draft.push_text(&text);
                }
            }
            cx.notify();
            return true;
        }
        match desktop_shell::map_key_down(keystroke) {
            DesktopKeyAction::Escape => {
                self.draft = None;
            }
            DesktopKeyAction::Activate => {
                self.commit_draft(cx);
                return true;
            }
            // `Tab` is `QuickAi` in the shell mapping (the root jump into the
            // AI composer); inside a draft it moves the caret instead.
            DesktopKeyAction::QuickAi => {
                if let Some(draft) = &mut self.draft {
                    draft.focus_next();
                }
            }
            DesktopKeyAction::Up | DesktopKeyAction::ShiftTab => {
                if let Some(draft) = &mut self.draft {
                    draft.focus_previous();
                }
            }
            DesktopKeyAction::Down => {
                if let Some(draft) = &mut self.draft {
                    draft.focus_next();
                }
            }
            DesktopKeyAction::Backspace => {
                if let Some(draft) = &mut self.draft {
                    draft.pop_char();
                }
            }
            DesktopKeyAction::Type(text) => {
                if let Some(draft) = &mut self.draft {
                    draft.push_text(&text);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Writes the open composer and closes it on success.
    ///
    /// An invalid or refused draft (dry-run/lab never writes) stays open with
    /// its error line and a footer toast, so the typed text is never lost.
    fn commit_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.clone() else {
            return;
        };
        let Some(desktop) = &mut self.desktop else {
            self.draft = None;
            cx.notify();
            return;
        };
        let outcome = desktop.commit_draft(&draft);
        match outcome {
            Ok(toast) => {
                self.draft = None;
                self.show_desktop_toast(toast, hud::ToastKind::Success);
            }
            Err(err) => {
                if let Some(draft) = &mut self.draft {
                    draft.error = Some(err.clone());
                }
                self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
            }
        }
        cx.notify();
    }

    /// `Ctrl+N` in Notes / Snippets starts the inline composer.
    ///
    /// Returns whether the chord was consumed: every other sub-view chord
    /// falls through to [`desktop_shell::map_key_down`].
    fn handle_subview_chord(
        &mut self,
        chord: desktop_shell::SubviewKeyAction,
        cx: &mut Context<Self>,
    ) -> bool {
        use desktop_shell::{ActiveSubView, SubviewKeyAction};
        if self.settings_open || self.draft.is_some() {
            return false;
        }
        let draft = match (chord, self.active_sub_view()) {
            (SubviewKeyAction::NewItem, ActiveSubView::Notes) => desktop_shell::DraftEditor::note(),
            (SubviewKeyAction::NewItem, ActiveSubView::Snippets) => {
                desktop_shell::DraftEditor::snippet()
            }
            _ => return false,
        };
        self.draft = Some(draft);
        cx.notify();
        true
    }

    // ── Secondary activation (Ctrl+Enter) ──

    /// `Ctrl+Enter` / `Ctrl+Shift+Enter` on a root row: open the app in a new
    /// window ([`desktop_exec::execute_open_new_window`]) or run it elevated
    /// ([`desktop_exec::execute_run_as_admin`]) — the Action Panel's two app
    /// verbs, on the chords Raycast uses. Rows that are not apps say so
    /// instead of dead-ending.
    #[allow(clippy::too_many_arguments)] // Desktop dispatch splits cloned Arc handles from &mut self.
    fn secondary_activate_selected_row(
        &mut self,
        keystroke: &gpui::Keystroke,
        snapshot: &StateSnapshot,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = snapshot.rows.get(snapshot.selection).cloned() else {
            cx.notify();
            return;
        };
        // Only app rows have a second instance / an elevated launch. The
        // switcher row is a view, not a launch, so it is refused too.
        let app = if desktop_exec::is_window_switcher_row(&row.id) {
            None
        } else {
            let guard = exec.lock().expect("desktop exec lock poisoned");
            guard.catalog.app_by_id(&row.id).cloned()
        };
        let Some(app) = app else {
            self.show_desktop_toast(
                format!("{}: press Enter to open it", row.title),
                hud::ToastKind::Info,
            );
            cx.notify();
            return;
        };
        let outcome = if keystroke.modifiers.shift {
            desktop_exec::execute_run_as_admin(&app)
        } else {
            desktop_exec::execute_open_new_window(&app)
        };
        if matches!(outcome, desktop_exec::ExecOutcome::Executed { .. }) {
            // A launch teaches the ranker exactly one pick, like `Enter` does.
            crate::desktop_catalog::record_desktop_pick(&snapshot.query, &row.id);
        }
        self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
    }

    /// Opens the `Ctrl+K` Action Panel of the active sub-view for its
    /// selected row (clipboard pin/delete/plain-paste/clear, file
    /// reveal/recycle/copy-path, note and snippet copy/delete, the Switch
    /// Windows Focus/Minimize/Close verbs).
    fn open_subview_menu(&mut self, cx: &mut Context<Self>) {
        use desktop_shell::ActiveSubView;
        // WIN-17: the switcher is not an `ActiveSubView` variant, so its verbs
        // are built from the highlighted window instead of the sub-view match.
        if self.window_switcher.open {
            let Some(row) = self.window_switcher.selected() else {
                self.show_desktop_toast("No window selected".to_owned(), hud::ToastKind::Info);
                cx.notify();
                return;
            };
            self.subview_menu = Some(SubViewMenu {
                title: row.title,
                verbs: window_switcher_menu_verbs(),
                selection: 0,
            });
            cx.notify();
            return;
        }
        // Values are cloned out of the shell first: the toast / setter paths
        // below need `&mut self`, so no borrow of `self.desktop` may stay live.
        let menu = self.desktop.as_ref().and_then(|desktop| {
            let entries: (String, Vec<SubViewVerb>) = match desktop.sub_view {
                ActiveSubView::ClipboardHistory => {
                    let rows = ui_subviews::clipboard_rows_for_filter(
                        &desktop.exec,
                        &desktop.clipboard.query,
                        desktop.clipboard.filter,
                    );
                    let title = rows
                        .get(desktop.clipboard.selection)
                        .map(|row| row.title.clone())
                        .unwrap_or_else(|| "Clipboard History".to_owned());
                    (title, clipboard_menu_verbs())
                }
                ActiveSubView::FileSearch => {
                    let title = desktop
                        .files
                        .selected()
                        .map(|entry| entry.file_name())
                        .unwrap_or_else(|| "File Search".to_owned());
                    (title, file_menu_verbs())
                }
                ActiveSubView::Notes => {
                    let title = desktop
                        .notes
                        .filtered()
                        .get(desktop.notes.selection)
                        .map(|note| {
                            if note.title.is_empty() {
                                note.file_name.clone()
                            } else {
                                note.title.clone()
                            }
                        })
                        .unwrap_or_else(|| "Notes".to_owned());
                    (title, notes_menu_verbs())
                }
                ActiveSubView::Snippets => {
                    let title = desktop
                        .snippets
                        .filtered()
                        .get(desktop.snippets.selection)
                        .map(|snippet| snippet.name.clone())
                        .unwrap_or_else(|| "Snippets".to_owned());
                    (title, snippets_menu_verbs())
                }
                ActiveSubView::Root | ActiveSubView::QuickAi | ActiveSubView::EmojiPicker => {
                    return None;
                }
                // EXT-01 / AI-02 / AI-03 / WINT: the newer views have no
                // Ctrl+K verbs yet (Wave 3b-2 adds them), so show no menu
                // instead of a panel over an unowned list.
                _ => {
                    return None;
                }
            };
            Some(entries)
        });
        let Some((title, verbs)) = menu else {
            self.show_desktop_toast(
                "Ctrl+K actions: Clipboard, File Search, Notes, Snippets".to_owned(),
                hud::ToastKind::Info,
            );
            cx.notify();
            return;
        };
        self.subview_menu = Some(SubViewMenu {
            title,
            verbs,
            selection: 0,
        });
        cx.notify();
    }

    /// Runs verb `index` of the open sub-view Action Panel.
    fn execute_subview_verb(
        &mut self,
        index: usize,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.subview_menu.take() else {
            return;
        };
        let index = index.min(menu.verbs.len().saturating_sub(1));
        let Some(verb) = menu.verbs.get(index).cloned() else {
            cx.notify();
            return;
        };
        self.run_subview_verb(verb.id, state, exec, hide_requested, quit_requested, cx);
    }

    /// The sub-view verbs themselves. Every one drives a real engine
    /// ([`desktop_exec::toggle_pin_clipboard_item`],
    /// [`desktop_exec::execute_file_action`], the notes/snippet stores) and
    /// reports through [`Self::apply_exec_outcome`].
    fn run_subview_verb(
        &mut self,
        id: &str,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::ActiveSubView;
        // WIN-17: a verb from the switcher's own panel runs on the highlighted
        // window (`Focus` closes the switcher, the rest refresh the list).
        if self.window_switcher.open {
            match id {
                "switch-focus" => self.focus_selected_window(state, hide_requested, cx),
                other => match window_action_for(other) {
                    Some(action) => self.apply_switcher_window_action(action, cx),
                    None => {
                        self.show_desktop_toast(
                            format!("unknown window action {other:?}"),
                            hud::ToastKind::Info,
                        );
                        cx.notify();
                    }
                },
            }
            return;
        }
        match self.active_sub_view() {
            ActiveSubView::ClipboardHistory => {
                // The row id is cloned out first: the toast path below needs
                // `&mut self`, so no borrow of `self.desktop` may stay live.
                let item_id = self.desktop.as_ref().and_then(|desktop| {
                    let rows = ui_subviews::clipboard_rows_for_filter(
                        &desktop.exec,
                        &desktop.clipboard.query,
                        desktop.clipboard.filter,
                    );
                    rows.get(desktop.clipboard.selection)
                        .map(|row| row.id.clone())
                });
                let Some(item_id) = item_id else {
                    self.show_desktop_toast(
                        "No clipboard item selected".to_owned(),
                        hud::ToastKind::Info,
                    );
                    cx.notify();
                    return;
                };
                let outcome = {
                    let guard = exec.lock().expect("desktop exec lock poisoned");
                    match id {
                        "pin" => desktop_exec::toggle_pin_clipboard_item(&item_id, &guard),
                        "delete" => desktop_exec::delete_clipboard_item(&item_id, &guard),
                        "clear" => desktop_exec::clear_clipboard_history(&guard),
                        "plain-paste" => {
                            let item = desktop_exec::clipboard_store(&guard).and_then(|store| {
                                store
                                    .lock()
                                    .ok()
                                    .and_then(|store| store.get(&item_id).ok().flatten())
                            });
                            match item {
                                Some(item) => desktop_exec::paste_clipboard_plain_text(
                                    &item,
                                    guard.target_hwnd,
                                    guard.paste_deps(),
                                ),
                                None => desktop_exec::ExecOutcome::Failed(
                                    "this clipboard item is gone".to_owned(),
                                ),
                            }
                        }
                        other => desktop_exec::ExecOutcome::Failed(format!(
                            "unknown clipboard action {other:?}"
                        )),
                    }
                };
                self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
            }
            ActiveSubView::FileSearch => {
                let entry = self.desktop.as_mut().and_then(|desktop| {
                    desktop.files.poll();
                    desktop.files.selected().cloned()
                });
                let Some(entry) = entry else {
                    self.show_desktop_toast("No file selected".to_owned(), hud::ToastKind::Info);
                    cx.notify();
                    return;
                };
                let path = entry.path.to_string_lossy().into_owned();
                let outcome = match id {
                    "open" => desktop_exec::open_file(&entry),
                    "reveal" => desktop_exec::execute_file_action("reveal", &path),
                    "recycle" => desktop_exec::execute_file_action("move-to-bin", &path),
                    "copy-path" => {
                        self.copy_action_text(&path, exec);
                        cx.notify();
                        return;
                    }
                    other => {
                        desktop_exec::ExecOutcome::Failed(format!("unknown file action {other:?}"))
                    }
                };
                self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
            }
            ActiveSubView::Notes => {
                let picked = self.desktop.as_ref().and_then(|desktop| {
                    let filtered = desktop.notes.filtered();
                    filtered
                        .get(desktop.notes.selection)
                        .map(|note| (*note).clone())
                });
                let Some(note) = picked else {
                    self.show_desktop_toast("No note selected".to_owned(), hud::ToastKind::Info);
                    cx.notify();
                    return;
                };
                let title = if note.title.is_empty() {
                    note.file_name.clone()
                } else {
                    note.title.clone()
                };
                let outcome = match id {
                    "copy" => {
                        let guard = exec.lock().expect("desktop exec lock poisoned");
                        desktop_exec::copy_text_to_clipboard(&note.body, &title, &guard)
                    }
                    "delete" => delete_note_file(&note.file_name),
                    other => {
                        desktop_exec::ExecOutcome::Failed(format!("unknown note action {other:?}"))
                    }
                };
                if id == "delete" {
                    if let Some(desktop) = &mut self.desktop {
                        desktop.notes.reload();
                    }
                }
                self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
            }
            ActiveSubView::Snippets => {
                let picked = self.desktop.as_ref().and_then(|desktop| {
                    let filtered = desktop.snippets.filtered();
                    filtered.get(desktop.snippets.selection).cloned()
                });
                let Some(snippet) = picked else {
                    self.show_desktop_toast("No snippet selected".to_owned(), hud::ToastKind::Info);
                    cx.notify();
                    return;
                };
                let outcome = match id {
                    "copy" => {
                        let mut context = zug_snip::PlaceholderContext::default();
                        let expanded = zug_snip::expand_text(&snippet.body, &mut context)
                            .unwrap_or_else(|_| snippet.body.clone());
                        let guard = exec.lock().expect("desktop exec lock poisoned");
                        desktop_exec::copy_text_to_clipboard(&expanded, &snippet.name, &guard)
                    }
                    "delete" => delete_snippet_record(&snippet.id),
                    other => desktop_exec::ExecOutcome::Failed(format!(
                        "unknown snippet action {other:?}"
                    )),
                };
                if id == "delete" {
                    if let Some(desktop) = &mut self.desktop {
                        desktop.snippets.reload();
                    }
                }
                self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
            }
            ActiveSubView::Root | ActiveSubView::QuickAi | ActiveSubView::EmojiPicker => {
                cx.notify();
            }
            // EXT-01 / AI-02 / AI-03 / WINT: no Ctrl+K verbs yet; repaint.
            _ => {
                cx.notify();
            }
        }
    }

    /// Steps the Settings row focus (`Tab` / `Shift+Tab` behind Settings).
    fn step_settings_focus(&mut self, delta: isize) {
        if let Some(view) = &self.settings {
            view.state().step_focus(delta);
        }
    }

    /// Repaints when the live toast expires, so a finished toast can never
    /// stay painted (the footer only shows the toast that is still running).
    fn schedule_toast_expiry_repaint(&mut self, cx: &mut Context<Self>) {
        let now = self.toast_now_ms();
        let Some(remaining_ms) = self
            .toast_manager
            .current(now)
            .and_then(|toast| toast.remaining_ms(now))
        else {
            return;
        };
        if self.toast_repaint_pending {
            return;
        }
        self.toast_repaint_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(remaining_ms.saturating_add(16)))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.toast_repaint_pending = false;
                cx.notify();
            });
        })
        .detach();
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
        // The same kind-filtered rows the list paints, so `Enter` pastes the
        // row the user sees (never a row a kind pill has hidden).
        let rows =
            ui_subviews::clipboard_rows_for_filter(exec, &clip_query, self.clipboard_filter());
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
                            self.request_close(state, hide_requested, cx);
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
                            self.request_close(state, hide_requested, cx);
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
                    // WINT-09: Enter pastes the glyph into the window the
                    // launcher was opened over when there is a live target;
                    // without one it copies, so the picker is never a no-op.
                    let outcome = {
                        let guard = exec.lock().expect("desktop exec lock poisoned");
                        match (text_clipboard_item(&row.glyph), guard.target_hwnd) {
                            (Some(item), Some(hwnd)) if hwnd > 0 => {
                                desktop_exec::paste_clipboard_item(
                                    &item,
                                    Some(hwnd),
                                    guard.paste_deps(),
                                )
                            }
                            _ => desktop_exec::copy_text_to_clipboard(
                                &row.glyph,
                                &format!("{} {}", row.glyph, row.name),
                                &guard,
                            ),
                        }
                    };
                    if let desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } = outcome
                    {
                        if !toast.is_empty() {
                            self.show_desktop_toast(toast, hud::ToastKind::Success);
                        }
                        if hide_launcher {
                            self.request_close(state, hide_requested, cx);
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
                            self.request_close(state, hide_requested, cx);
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
                    // SNIP-03: Enter pastes the expanded snippet into the
                    // window the launcher was opened over when there is a live
                    // target; without one it stays a copy.
                    let outcome = {
                        let guard = exec.lock().expect("desktop exec lock poisoned");
                        match (text_clipboard_item(&expanded), guard.target_hwnd) {
                            (Some(item), Some(hwnd)) if hwnd > 0 => {
                                desktop_exec::paste_clipboard_item(
                                    &item,
                                    Some(hwnd),
                                    guard.paste_deps(),
                                )
                            }
                            _ => desktop_exec::copy_text_to_clipboard(
                                &expanded,
                                &snippet.name,
                                &guard,
                            ),
                        }
                    };
                    if let desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } = outcome
                    {
                        if !toast.is_empty() {
                            self.show_desktop_toast(toast, hud::ToastKind::Success);
                        }
                        if hide_launcher {
                            self.request_close(state, hide_requested, cx);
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

    // ── Newer sub-views (EXT-01, AI-02/03, WINT tools, media) ──

    /// The AI panels' [`crate::views_ai_notes::ViewKey`] for one shell action.
    ///
    /// `Escape` is deliberately absent: in every sub-view Esc is the shell's
    /// "back to root search" ([`Self::enter_root`]) and is handled before the
    /// view's own key map. `Ctrl`-chords are read off the keystroke because
    /// [`desktop_shell::map_key_down`] folds every unclaimed Ctrl chord into
    /// [`desktop_shell::DesktopKeyAction::Ignore`].
    fn ai_view_key(
        keystroke: &gpui::Keystroke,
        action: &desktop_shell::DesktopKeyAction,
    ) -> Option<crate::views_ai_notes::ViewKey> {
        use crate::views_ai_notes::ViewKey;
        use desktop_shell::DesktopKeyAction as Key;
        let modifiers = &keystroke.modifiers;
        if modifiers.control && !modifiers.alt && !modifiers.platform {
            let key = keystroke.key.to_ascii_lowercase();
            let mut chars = key.chars();
            return match (chars.next(), chars.next()) {
                (Some(ch), None) => Some(ViewKey::Ctrl(ch)),
                _ => None,
            };
        }
        Some(match action {
            Key::Activate => ViewKey::Enter,
            Key::Backspace => ViewKey::Backspace,
            Key::Up | Key::ShiftTab => ViewKey::Up,
            Key::Down => ViewKey::Down,
            Key::QuickAi => ViewKey::Tab,
            _ => return None,
        })
    }

    /// The WINT tools' [`crate::views_win_tools::ToolKey`] for one shell action.
    ///
    /// `space_toggles` is `true` on the panels where Space is a chord (Focus
    /// Session start / pause, Dictation record) and `false` where Space is only
    /// ever a character in a text field (the translator's input).
    fn tool_key(
        keystroke: &gpui::Keystroke,
        action: &desktop_shell::DesktopKeyAction,
        space_toggles: bool,
    ) -> Option<crate::views_win_tools::ToolKey> {
        use crate::views_win_tools::ToolKey;
        use desktop_shell::DesktopKeyAction as Key;
        let modifiers = &keystroke.modifiers;
        if modifiers.control && !modifiers.alt && !modifiers.platform {
            let key = keystroke.key.to_ascii_lowercase();
            let mut chars = key.chars();
            return match (chars.next(), chars.next()) {
                (Some(ch), None) => Some(ToolKey::Ctrl(ch)),
                _ => None,
            };
        }
        Some(match action {
            Key::Activate => ToolKey::Enter,
            Key::Backspace => ToolKey::Backspace,
            Key::Up | Key::ShiftTab => ToolKey::Up,
            Key::Down => ToolKey::Down,
            Key::QuickAi => ToolKey::Tab,
            Key::Type(text) if space_toggles && text.as_str() == " " => ToolKey::Space,
            _ => return None,
        })
    }

    /// The multi-character tail of [`desktop_shell::DesktopKeyAction::Type`].
    ///
    /// A keystroke types at most one composed character in practice, but a
    /// layout (or AltGr chord) can hand over more than one, and every one of
    /// them belongs in the same text field.
    fn typed_chars(action: &desktop_shell::DesktopKeyAction) -> Vec<char> {
        match action {
            desktop_shell::DesktopKeyAction::Type(text) => text.chars().collect(),
            _ => Vec::new(),
        }
    }

    /// Extension command view keys (EXT-01, EXT-03).
    ///
    /// Typing filters the view's rows, Up/Down move the selection, `Enter` runs
    /// the selected row's activation and `Esc` returns to root search.
    fn handle_extension_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::DesktopKeyAction;
        match action {
            DesktopKeyAction::Escape => self.enter_root(),
            DesktopKeyAction::Activate => {
                self.activate_extension_row(state, exec, hide_requested, quit_requested, cx);
                return;
            }
            DesktopKeyAction::Backspace => {
                if let Some(view) = self
                    .desktop
                    .as_mut()
                    .and_then(|desktop| desktop.ext_view.as_mut())
                {
                    let mut query = view.query().to_owned();
                    query.pop();
                    view.set_query(query);
                }
            }
            DesktopKeyAction::Up => {
                if let Some(view) = self
                    .desktop
                    .as_mut()
                    .and_then(|desktop| desktop.ext_view.as_mut())
                {
                    view.move_selection(-1);
                }
            }
            DesktopKeyAction::Down => {
                if let Some(view) = self
                    .desktop
                    .as_mut()
                    .and_then(|desktop| desktop.ext_view.as_mut())
                {
                    view.move_selection(1);
                }
            }
            DesktopKeyAction::Type(text) => {
                if let Some(view) = self
                    .desktop
                    .as_mut()
                    .and_then(|desktop| desktop.ext_view.as_mut())
                {
                    let mut query = view.query().to_owned();
                    query.push_str(text);
                    view.set_query(query);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// `Enter` in an extension view: copy / run / submit the selected row.
    ///
    /// The host exposes no per-row command channel yet, so a run or a form
    /// submit reports what the row is instead of pretending it executed.
    fn activate_extension_row(
        &mut self,
        state: &Arc<LabAppState>,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        hide_requested: &Arc<AtomicBool>,
        quit_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use crate::ext_runtime::ExtensionActivation;
        let activation = self
            .desktop
            .as_ref()
            .and_then(|desktop| desktop.ext_view.as_ref())
            .and_then(|view| view.activate_selected());
        let Some(activation) = activation else {
            self.show_desktop_toast("No extension row selected".to_owned(), hud::ToastKind::Info);
            cx.notify();
            return;
        };
        match activation {
            ExtensionActivation::Copy { title, text } => {
                let outcome = {
                    let guard = exec.lock().expect("desktop exec lock poisoned");
                    desktop_exec::copy_text_to_clipboard(&text, &title, &guard)
                };
                self.apply_exec_outcome(outcome, state, hide_requested, quit_requested, cx);
            }
            ExtensionActivation::Run { title, detail } => {
                let message = if detail.trim().is_empty() {
                    title
                } else {
                    format!("{title} · {detail}")
                };
                self.show_desktop_toast(message, hud::ToastKind::Info);
                cx.notify();
            }
            ExtensionActivation::Submit { title, fields } => {
                self.show_desktop_toast(
                    format!("{title}: {} field(s)", fields.len()),
                    hud::ToastKind::Info,
                );
                cx.notify();
            }
        }
    }

    /// AI Chat keys (AI-02): typing edits the composer, Up/Down walk the
    /// history sidebar, `Ctrl+N` starts a chat, `Ctrl+C` copies the answer.
    fn handle_ai_chat_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        keystroke: &gpui::Keystroke,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        cx: &mut Context<Self>,
    ) {
        use crate::views_ai_notes::ChatOutbound;
        if matches!(action, desktop_shell::DesktopKeyAction::Escape) {
            self.enter_root();
            cx.notify();
            return;
        }
        let mut copied = None;
        let mut notice = None;
        if let Some(desktop) = &mut self.desktop {
            let mut keys: Vec<crate::views_ai_notes::ViewKey> =
                Self::ai_view_key(keystroke, action).into_iter().collect();
            keys.extend(
                Self::typed_chars(action)
                    .into_iter()
                    .map(crate::views_ai_notes::ViewKey::Char),
            );
            for key in keys {
                let Some(chat_action) = desktop.ai_chat.handle_key(key) else {
                    continue;
                };
                match chat_action {
                    // A send / regenerate needs the live provider request path,
                    // which this shell does not carry yet. Nothing is applied,
                    // so the composer and the thread stay intact instead of
                    // showing a request that can never finish.
                    crate::views_ai_notes::ChatAction::Send
                    | crate::views_ai_notes::ChatAction::Regenerate => {
                        notice = Some("Quick AI (Tab) answers prompts on your keys".to_owned());
                    }
                    other => {
                        if let Some(ChatOutbound::Copy(text)) = desktop.ai_chat.apply(other) {
                            copied = Some(text);
                        }
                    }
                }
            }
        }
        if let Some(text) = copied {
            self.copy_action_text(&text, exec);
        }
        if let Some(message) = notice {
            self.show_desktop_toast(message, hud::ToastKind::Info);
        }
        cx.notify();
    }

    /// AI Commands / Quick Fix keys (AI-03, AI-08): typing filters the command
    /// list, Up/Down move the cursor, `Ctrl+F` plans a fix, `Ctrl+R` re-reads
    /// the foreground selection and `Ctrl+C` copies the rendered prompt.
    fn handle_ai_commands_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        keystroke: &gpui::Keystroke,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        cx: &mut Context<Self>,
    ) {
        use crate::views_ai_notes::{CommandsAction, CommandsOutbound, ViewKey};
        if matches!(action, desktop_shell::DesktopKeyAction::Escape) {
            self.enter_root();
            cx.notify();
            return;
        }
        let mut copied = None;
        let mut refresh = false;
        let mut notice = None;
        if let Some(desktop) = &mut self.desktop {
            let mut keys: Vec<ViewKey> = Self::ai_view_key(keystroke, action).into_iter().collect();
            keys.extend(Self::typed_chars(action).into_iter().map(ViewKey::Char));
            for key in keys {
                let Some(commands_action) = desktop.ai_commands.handle_key(key) else {
                    continue;
                };
                match commands_action {
                    // Run / Quick Fix need the live model path; the rendered
                    // prompt stays on screen so nothing is lost.
                    CommandsAction::Run | CommandsAction::QuickFix => {
                        notice = Some("Quick AI (Tab) runs prompts on your keys".to_owned());
                    }
                    other => match desktop.ai_commands.apply(other) {
                        Some(CommandsOutbound::Copy(text)) => copied = Some(text),
                        Some(CommandsOutbound::RefreshSelection) => refresh = true,
                        _ => {}
                    },
                }
            }
            if refresh {
                // Dry-run gated inside the provider, so a lab instance never
                // reads the developer's real selection.
                desktop
                    .ai_commands
                    .capture_selection(&zug_win::selection::UiaTextSelection);
            }
        }
        if let Some(text) = copied {
            self.copy_action_text(&text, exec);
        }
        if let Some(message) = notice {
            self.show_desktop_toast(message, hud::ToastKind::Info);
        }
        cx.notify();
    }

    /// Translator keys (WINT-10): typing edits the source text, `Enter`
    /// translates (or copies an existing translation), `Ctrl+S` swaps the
    /// direction, `Ctrl+P` pins it, `Ctrl+C` copies the result and `Tab`
    /// applies the highlighted pinned pair.
    fn handle_translator_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        keystroke: &gpui::Keystroke,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        cx: &mut Context<Self>,
    ) {
        use crate::views_win_tools::{ToolKey, TranslatorAction};
        if matches!(action, desktop_shell::DesktopKeyAction::Escape) {
            self.enter_root();
            cx.notify();
            return;
        }
        let mut copied = None;
        if let Some(desktop) = &mut self.desktop {
            let mut keys: Vec<ToolKey> = Self::tool_key(keystroke, action, false)
                .into_iter()
                .collect();
            keys.extend(Self::typed_chars(action).into_iter().map(ToolKey::Char));
            for key in keys {
                match key {
                    // The panel maps `ToolKey::Backspace` for the views that
                    // own a text field; here the input string is the field.
                    ToolKey::Char(ch) => {
                        let mut input = desktop.translator.input().to_owned();
                        input.push(ch);
                        desktop.translator.set_input(input);
                    }
                    ToolKey::Backspace => {
                        let mut input = desktop.translator.input().to_owned();
                        input.pop();
                        desktop.translator.set_input(input);
                    }
                    other => {
                        if let Some(TranslatorAction::CopyOutput) =
                            desktop.translator.handle_key(other)
                        {
                            copied = desktop.translator.last_copied().map(str::to_owned);
                        }
                    }
                }
            }
        }
        if let Some(text) = copied {
            self.copy_action_text(&text, exec);
        }
        cx.notify();
    }

    /// Calendar keys (WINT-12): Up/Down walk the events, `Enter` opens the
    /// selected join link, `Ctrl+C` copies it and `Ctrl+R` re-reads the feed.
    fn handle_calendar_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        keystroke: &gpui::Keystroke,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use crate::views_win_tools::CalendarAction;
        if matches!(action, desktop_shell::DesktopKeyAction::Escape) {
            self.enter_root();
            cx.notify();
            return;
        }
        let mut open_url = None;
        let mut copied = None;
        let mut refresh = false;
        if let Some(desktop) = &mut self.desktop {
            // The panel compares against its own clock: advance it to now so
            // "next event" is what the user sees, not what it was at open.
            desktop
                .calendar
                .set_now(crate::desktop_catalog::now_unix_millis());
            let keys: Vec<crate::views_win_tools::ToolKey> =
                Self::tool_key(keystroke, action, false)
                    .into_iter()
                    .collect();
            for key in keys {
                match desktop.calendar.handle_key(key) {
                    Some(CalendarAction::OpenJoin) => open_url = desktop.calendar.join_url(),
                    Some(CalendarAction::CopyLink) => {
                        copied = desktop.calendar.last_copied().map(str::to_owned);
                    }
                    Some(CalendarAction::Refresh) => refresh = true,
                    _ => {}
                }
            }
        }
        if let Some(text) = copied {
            self.copy_action_text(&text, exec);
        }
        if let Some(url) = open_url {
            self.open_web_url(&url, state, hide_requested, cx);
            return;
        }
        if refresh {
            self.show_desktop_toast(
                "Calendar: no provider feed attached".to_owned(),
                hud::ToastKind::Info,
            );
        }
        cx.notify();
    }

    /// Focus Session keys (WINT-11): Space starts / pauses / resumes, `Enter`
    /// stops, Up/Down walk the presets. The panel's clock is advanced to now
    /// first, so a running session measures real elapsed time.
    fn handle_focus_session_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) {
        if matches!(action, desktop_shell::DesktopKeyAction::Escape) {
            self.enter_root();
            cx.notify();
            return;
        }
        if let Some(desktop) = &mut self.desktop {
            let now_ms = u64::try_from(crate::desktop_catalog::now_unix_millis()).unwrap_or(0);
            desktop.focus_session.tick(now_ms);
            if let Some(key) = Self::tool_key(keystroke, action, true) {
                desktop.focus_session.handle_key(key);
            }
        }
        cx.notify();
    }

    /// Dictation keys (WINT-15): Space starts / stops recording, `Enter` pastes
    /// the transcript into the window the launcher was opened over and `Ctrl+C`
    /// copies it.
    fn handle_dictation_key(
        &mut self,
        action: &desktop_shell::DesktopKeyAction,
        keystroke: &gpui::Keystroke,
        exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use crate::views_win_tools::DictationAction;
        if matches!(action, desktop_shell::DesktopKeyAction::Escape) {
            self.enter_root();
            cx.notify();
            return;
        }
        let mut copied = None;
        let mut pasted = None;
        if let Some(desktop) = &mut self.desktop {
            desktop
                .dictation
                .set_now(u64::try_from(crate::desktop_catalog::now_unix_millis()).unwrap_or(0));
            if let Some(key) = Self::tool_key(keystroke, action, true) {
                match desktop.dictation.handle_key(key) {
                    Some(DictationAction::CopyTranscript) => {
                        copied = desktop.dictation.last_copied().map(str::to_owned);
                    }
                    Some(DictationAction::PasteTranscript) => {
                        pasted = desktop.dictation.last_pasted().map(str::to_owned);
                    }
                    _ => {}
                }
            }
        }
        if let Some(text) = copied {
            self.copy_action_text(&text, exec);
        }
        if let Some(text) = pasted {
            // Same rule as the Emoji picker: paste into the window the launcher
            // was opened over, and copy when there is no live target, so Enter
            // is never a no-op.
            let outcome = {
                let guard = exec.lock().expect("desktop exec lock poisoned");
                match (text_clipboard_item(&text), guard.target_hwnd) {
                    (Some(item), Some(hwnd)) if hwnd > 0 => {
                        desktop_exec::paste_clipboard_item(&item, Some(hwnd), guard.paste_deps())
                    }
                    _ => desktop_exec::copy_text_to_clipboard(&text, "transcript", &guard),
                }
            };
            if let desktop_exec::ExecOutcome::Executed {
                toast,
                hide_launcher,
            } = outcome
            {
                if !toast.is_empty() {
                    self.show_desktop_toast(toast, hud::ToastKind::Success);
                }
                if hide_launcher {
                    self.request_close(state, hide_requested, cx);
                }
            }
        }
        cx.notify();
    }

    /// Browser / Games / Screenshots keys.
    ///
    /// Those views read raw keystrokes through their own tested key map (mode
    /// tabs on `←`/`→`, Home/End/PageUp/PageDown, typing, `Ctrl+Enter`), and
    /// hand back one action to run. `Esc` comes back as their `Back`.
    fn handle_media_key(
        &mut self,
        view: desktop_shell::ActiveSubView,
        keystroke: &gpui::Keystroke,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        use crate::views_media_browser::{BrowserAction, GamesAction, ScreenshotsAction};
        use desktop_shell::ActiveSubView;
        let mut back = false;
        let mut ran: Option<(String, bool)> = None;
        let mut failed = None;
        if let Some(desktop) = &mut self.desktop {
            match view {
                ActiveSubView::Browser => match desktop.browser.handle_key(keystroke) {
                    None => {}
                    Some(action) => match &action {
                        BrowserAction::Back => back = true,
                        BrowserAction::Open { entry, focus } => {
                            let toast = if *focus {
                                format!("Focused {}", entry.title)
                            } else {
                                format!("Opened {}", entry.title)
                            };
                            match action.execute() {
                                Ok(()) => ran = Some((toast, !*focus)),
                                Err(err) => failed = Some(err.to_string()),
                            }
                        }
                    },
                },
                ActiveSubView::Games => match desktop.games.handle_key(keystroke) {
                    None => {}
                    Some(action) => match &action {
                        GamesAction::Back => back = true,
                        GamesAction::Launch(game) => match action.execute() {
                            Ok(()) => ran = Some((format!("Launched {}", game.title), true)),
                            Err(err) => failed = Some(err.to_string()),
                        },
                    },
                },
                ActiveSubView::Screenshots => match desktop.screenshots.handle_key(keystroke) {
                    None => {}
                    Some(action) => match &action {
                        ScreenshotsAction::Back => back = true,
                        ScreenshotsAction::CopyText { name, .. } => match action.execute() {
                            Ok(()) => ran = Some((format!("Copied text from {name}"), true)),
                            Err(err) => failed = Some(err),
                        },
                        ScreenshotsAction::Reveal { path } => match action.execute() {
                            Ok(()) => ran = Some((format!("Revealed {path}"), true)),
                            Err(err) => failed = Some(err),
                        },
                    },
                },
                _ => {}
            }
        }
        if let Some((toast, hide)) = ran {
            self.show_desktop_toast(toast, hud::ToastKind::Success);
            if hide {
                self.request_close(state, hide_requested, cx);
            }
        }
        if let Some(err) = failed {
            self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
        }
        if back {
            self.enter_root();
        }
        cx.notify();
    }

    /// `Ctrl+Y`: the FILE-07 Quick Look toggle.
    fn is_quick_look_chord(keystroke: &gpui::Keystroke) -> bool {
        let modifiers = &keystroke.modifiers;
        modifiers.control
            && !modifiers.alt
            && !modifiers.shift
            && !modifiers.platform
            && keystroke.key.eq_ignore_ascii_case("y")
    }

    /// `Ctrl+Y` in File Search: opens / closes Quick Look on the highlighted
    /// hit (`Esc` and the close chip close it again).
    fn toggle_quick_look(&mut self, cx: &mut Context<Self>) {
        let entry = self.desktop.as_mut().and_then(|desktop| {
            // A result that landed since the last frame must be the row that
            // previews, exactly like `Enter` opens the visible row.
            desktop.files.poll();
            desktop.files.selected().cloned()
        });
        let Some(entry) = entry else {
            self.show_desktop_toast("No file selected".to_owned(), hud::ToastKind::Info);
            cx.notify();
            return;
        };
        let path = entry.path_string();
        if let Some(desktop) = &mut self.desktop {
            if desktop.quick_look.is_open() && desktop.quick_look.path == path {
                desktop.quick_look.close();
            } else {
                desktop.quick_look.open_entry(&entry);
            }
        }
        cx.notify();
    }

    /// The open Quick Look overlay owns `Esc` / `Enter` / `Ctrl+Enter`.
    ///
    /// Returns `true` when it consumed the key, so File Search never also acts
    /// on the same press: Esc closes the preview before a second Esc leaves the
    /// list. Any other key (typing, Up/Down) falls through to the list behind
    /// the overlay.
    fn handle_quick_look_key(
        &mut self,
        keystroke: &gpui::Keystroke,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::views_media_browser::QuickLookAction;
        let action = self
            .desktop
            .as_mut()
            .and_then(|desktop| desktop.quick_look.handle_key(keystroke));
        let Some(action) = action else {
            return false;
        };
        match action {
            // `QuickLookState::handle_key` already closed the overlay.
            QuickLookAction::Close => cx.notify(),
            QuickLookAction::OpenInApp { path } => {
                match desktop_exec::execute_file_action("open", &path) {
                    desktop_exec::ExecOutcome::Executed {
                        toast,
                        hide_launcher,
                    } => {
                        if !toast.is_empty() {
                            self.show_desktop_toast(toast, hud::ToastKind::Success);
                        }
                        if hide_launcher {
                            self.request_close(state, hide_requested, cx);
                        }
                    }
                    desktop_exec::ExecOutcome::Failed(err) => {
                        self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
                    }
                    _ => {}
                }
            }
            QuickLookAction::BeginDrag { payload } => {
                match zug_index::drag::begin_drag(&payload) {
                    Ok(()) => {
                        self.show_desktop_toast("Drag started".to_owned(), hud::ToastKind::Info);
                    }
                    Err(err) => {
                        self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
                    }
                }
                cx.notify();
            }
        }
        true
    }

    /// Opens `url` in the user's browser and reports through the footer.
    ///
    /// Only `http(s)` links are launched: a provider feed (or an extension)
    /// must never make the shell hand an arbitrary scheme to the OS.
    fn open_web_url(
        &mut self,
        url: &str,
        state: &Arc<LabAppState>,
        hide_requested: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            self.show_desktop_toast(
                format!("Refused a non-web link: {trimmed}"),
                hud::ToastKind::Failure,
            );
            cx.notify();
            return;
        }
        match zug_links::launch_url(
            &zug_links::PlatformRunner,
            trimmed,
            &zug_links::LaunchTarget::SystemUrl,
        ) {
            Ok(zug_links::LaunchOutcome::DryRun) => {
                self.show_desktop_toast(format!("Dry run: open {trimmed}"), hud::ToastKind::Info);
            }
            Ok(zug_links::LaunchOutcome::Started) => {
                self.show_desktop_toast(format!("Opened {trimmed}"), hud::ToastKind::Success);
                self.request_close(state, hide_requested, cx);
            }
            Err(err) => {
                self.show_desktop_toast(format!("Error: {err}"), hud::ToastKind::Failure);
            }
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
        // Coyote-time / hitstop guard: OS key auto-repeat (`event.is_held`)
        // may repeat text editing and list navigation, never commit/toggle/
        // destructive actions (holding Enter must not bypass Uninstall confirm
        // or spam Run-as-admin / Quit).
        if event.is_held
            && !matches!(
                action,
                DesktopKeyAction::Backspace
                    | DesktopKeyAction::Up
                    | DesktopKeyAction::Down
                    | DesktopKeyAction::Type(_)
            )
        {
            return;
        }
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
            self.clear_panel_menus();
            // Alt+Space fades the launcher out where it stands (80 ms) and
            // finalises the hide on the frame that reports it finished.
            self.request_close(&state, &hide_requested, cx);
            cx.notify();
            return;
        }
        // Settings is reachable from every surface (`Ctrl+,`), including
        // inline Quick AI and the Clipboard History / File Search sub-views.
        // Routing it before those surfaces own the key means Settings can
        // never be painted behind the view the user was in, and
        // `open_settings_route` leaves that view as part of the switch.
        if matches!(action, DesktopKeyAction::OpenSettings) {
            // Settings is a full window over the shell: leaving the switcher
            // first means it is never painted behind the Settings page.
            self.window_switcher.exit();
            self.open_settings_route();
            cx.notify();
            return;
        }
        // An open Action Panel sub-menu level (`Copy ›`) owns the arrows,
        // Enter and Esc even though the parent panel is closed: Enter runs
        // the highlighted child, Esc returns to the parent level.
        if self.action_submenu.is_some() {
            // `Ctrl+C` while a sub-menu level is open (`Copy ›`) runs that
            // level's copy chip directly — the chip is on the children, so
            // the chord must work without a trip back to the parent panel.
            if is_copy_shortcut(&event.keystroke) {
                let snapshot = state.snapshot();
                if let Some(action) = self.copy_chip_action(&snapshot) {
                    self.execute_action_verb(
                        &action,
                        &snapshot,
                        &state,
                        &exec,
                        &hide_requested,
                        &quit_requested,
                        &quick_ai,
                        cx,
                    );
                }
                cx.notify();
                return;
            }
            match &action {
                DesktopKeyAction::Up | DesktopKeyAction::ShiftTab => {
                    if let Some(submenu) = self.action_submenu.as_mut() {
                        submenu.selection = submenu.selection.saturating_sub(1);
                    }
                    cx.notify();
                }
                DesktopKeyAction::Down => {
                    if let Some(submenu) = self.action_submenu.as_mut() {
                        submenu.selection =
                            (submenu.selection + 1).min(submenu.children.len().saturating_sub(1));
                    }
                    cx.notify();
                }
                DesktopKeyAction::Activate => {
                    let snapshot = state.snapshot();
                    self.execute_selected_action(
                        &snapshot,
                        &state,
                        &exec,
                        &hide_requested,
                        &quit_requested,
                        &quick_ai,
                        cx,
                    );
                }
                DesktopKeyAction::Escape => {
                    // Back to the parent level: reopen the panel with the
                    // parent row highlighted.
                    let parent_id = self
                        .action_submenu
                        .take()
                        .map(|submenu| submenu.parent_id)
                        .unwrap_or_default();
                    let parent_snapshot = state.snapshot();
                    let _ = state.press_key("ctrl+k");
                    let actions = ui_actions::actions_for_snapshot_filtered(&parent_snapshot, "");
                    self.action_selection = actions
                        .iter()
                        .position(|candidate| candidate.id == parent_id)
                        .unwrap_or(0);
                    self.action_query.clear();
                    cx.notify();
                }
                _ => {}
            }
            return;
        }
        // The `Ctrl+K` panel of a sub-view owns the arrows, Enter and Esc
        // while it is open (`desktop-subview-verb:<idx>` runs a verb).
        if self.subview_menu.is_some() {
            let activate = matches!(action, DesktopKeyAction::Activate);
            let escape = matches!(action, DesktopKeyAction::Escape);
            if let Some(menu) = self.subview_menu.as_mut() {
                match &action {
                    DesktopKeyAction::Up | DesktopKeyAction::ShiftTab => {
                        menu.selection = menu.selection.saturating_sub(1);
                    }
                    DesktopKeyAction::Down => {
                        menu.selection =
                            (menu.selection + 1).min(menu.verbs.len().saturating_sub(1));
                    }
                    _ => {}
                }
            }
            if escape {
                self.subview_menu = None;
                cx.notify();
                return;
            }
            if activate {
                let index = self
                    .subview_menu
                    .as_ref()
                    .map(|menu| menu.selection)
                    .unwrap_or(0);
                self.execute_subview_verb(
                    index,
                    &state,
                    &exec,
                    &hide_requested,
                    &quit_requested,
                    cx,
                );
                return;
            }
            cx.notify();
            return;
        }
        // WIN-17: the Switch Windows sub-view owns every key while it is open
        // (its own filter, its own selection, its own `Ctrl+K` panel).
        if self.window_switcher.open {
            self.handle_window_switcher_key(&event.keystroke, &action, &state, &hide_requested, cx);
            return;
        }
        // `Ctrl+K` inside a sub-view opens *that view's* Action Panel
        // (clipboard pin/delete/plain-paste/clear, file reveal/recycle/
        // copy-path, note and snippet copy/delete) instead of doing nothing.
        if matches!(action, DesktopKeyAction::ToggleActions) && !self.settings_open {
            let has_view_menu = matches!(
                self.active_sub_view(),
                desktop_shell::ActiveSubView::ClipboardHistory
                    | desktop_shell::ActiveSubView::FileSearch
                    | desktop_shell::ActiveSubView::Notes
                    | desktop_shell::ActiveSubView::Snippets
            );
            if has_view_menu {
                self.open_subview_menu(cx);
                return;
            }
        }
        // The inline composer (`Ctrl+N`) owns every key while it is open, so a
        // draft keystroke can never leak into the list's filter query.
        if self.draft.is_some() && self.handle_draft_key(&event.keystroke, cx) {
            return;
        }
        // The sub-view chords `map_key_down` deliberately leaves as `Ignore`:
        // only `Ctrl+N` (a new note / snippet) is consumed here, everything
        // else falls through unchanged.
        let subview_chord = desktop_shell::map_subview_key(&event.keystroke);
        if subview_chord.is_some_and(|chord| self.handle_subview_chord(chord, cx)) {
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
            // FILE-07: `Ctrl+Y` toggles the Quick Look overlay on the
            // highlighted hit, and an open overlay owns Esc / Enter /
            // `Ctrl+Enter` before the list does (Esc closes the preview first,
            // a second Esc leaves File Search).
            if Self::is_quick_look_chord(&event.keystroke) {
                self.toggle_quick_look(cx);
                return;
            }
            if self.handle_quick_look_key(&event.keystroke, &state, &hide_requested, cx) {
                return;
            }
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
        // EXT-01 / AI-02 / AI-03 / WINT tools / media: every newer sub-view
        // owns its keys through its own tested key map, so a keystroke can
        // never filter root search from behind a full-window view.
        let sub_view = self.active_sub_view();
        match sub_view {
            desktop_shell::ActiveSubView::Extension => {
                self.handle_extension_key(
                    &action,
                    &state,
                    &exec,
                    &hide_requested,
                    &quit_requested,
                    cx,
                );
                return;
            }
            desktop_shell::ActiveSubView::AiChat => {
                self.handle_ai_chat_key(&action, &event.keystroke, &exec, cx);
                return;
            }
            desktop_shell::ActiveSubView::AiCommands => {
                self.handle_ai_commands_key(&action, &event.keystroke, &exec, cx);
                return;
            }
            desktop_shell::ActiveSubView::Translator => {
                self.handle_translator_key(&action, &event.keystroke, &exec, cx);
                return;
            }
            desktop_shell::ActiveSubView::Calendar => {
                self.handle_calendar_key(
                    &action,
                    &event.keystroke,
                    &exec,
                    &state,
                    &hide_requested,
                    cx,
                );
                return;
            }
            desktop_shell::ActiveSubView::FocusSession => {
                self.handle_focus_session_key(&action, &event.keystroke, cx);
                return;
            }
            desktop_shell::ActiveSubView::Dictation => {
                self.handle_dictation_key(
                    &action,
                    &event.keystroke,
                    &exec,
                    &state,
                    &hide_requested,
                    cx,
                );
                return;
            }
            desktop_shell::ActiveSubView::Browser
            | desktop_shell::ActiveSubView::Games
            | desktop_shell::ActiveSubView::Screenshots => {
                self.handle_media_key(sub_view, &event.keystroke, &state, &hide_requested, cx);
                return;
            }
            _ => {}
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
        // Action Panel `Ctrl+C`: every copy verb advertises the `Ctrl+C` chip,
        // so the chord runs that entry on the selected row instead of being
        // dropped by the `Ignore` arm. The panel stays open (copy verbs only
        // toast), so the list is never lost to a copy.
        if snapshot.actions_open && !self.settings_open && is_copy_shortcut(&event.keystroke) {
            if let Some(action) = self.copy_chip_action(&snapshot) {
                self.execute_action_verb(
                    &action,
                    &snapshot,
                    &state,
                    &exec,
                    &hide_requested,
                    &quit_requested,
                    &quick_ai,
                    cx,
                );
            }
            cx.notify();
            return;
        }
        // `Ctrl+Enter` / `Ctrl+Shift+Enter` on a root row: open the selected
        // app in a new window / run it elevated. Checked before the plain
        // `Activate` arm, because `map_key_down` reports both as `Activate`.
        if desktop_shell::is_secondary_activate(&event.keystroke) {
            if self.settings_open {
                // Settings has no secondary action: keep Enter's plain meaning.
                if let Some(view) = &self.settings {
                    let _ = view.state().activate_focused();
                }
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
            self.secondary_activate_selected_row(
                &event.keystroke,
                &snapshot,
                &state,
                &exec,
                &hide_requested,
                &quit_requested,
                cx,
            );
            return;
        }
        match action {
            DesktopKeyAction::QuickAi => {
                if self.settings_open {
                    // Settings is a full window over the shell: Tab moves the
                    // Settings row focus instead of opening Quick AI behind it.
                    self.step_settings_focus(1);
                    cx.notify();
                    return;
                }
                if snapshot.actions_open {
                    // The Action Panel owns `Tab` while it is open, exactly
                    // like `Down`: Raycast's panel steps its highlight, and
                    // hijacking into Quick AI behind the panel used to strand
                    // the list (the panel stayed open over the AI composer).
                    let count =
                        ui_actions::actions_for_snapshot_filtered(&snapshot, &self.action_query)
                            .len();
                    self.action_selection =
                        ui_actions::move_action_selection(self.action_selection, 1, count);
                    cx.notify();
                    return;
                }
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
                    self.request_close(&state, &hide_requested, cx);
                    cx.notify();
                }
            }
            DesktopKeyAction::Activate => {
                if self.settings_open {
                    // Enter activates the keyboard-focused Settings row: the
                    // toggle flips, the choice pill cycles, the percentage
                    // steps, or a search hit jumps to its page.
                    if let Some(view) = &self.settings {
                        let _ = view.state().activate_focused();
                    }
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
                        // Tab / Shift+Tab walk the page's rows; Up/Down keep
                        // switching the sidebar page (the Raycast muscle
                        // memory for a settings rail).
                        DesktopKeyAction::ShiftTab => {
                            self.step_settings_focus(-1);
                        }
                        DesktopKeyAction::Up => {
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
                if !self.settings_open {
                    let _ = state.press_key("ctrl+k");
                    // Opening or closing the panel always restarts the
                    // highlight on the primary action and clears any prior filter.
                    self.action_selection = 0;
                    self.action_query.clear();
                    self.action_submenu = None;
                    cx.notify();
                }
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
        // the transparent container in that mode. The Switch Windows list is
        // an expanded surface, so it never starts inside the compact clip.
        let compact = !self.window_switcher.open
            && window_mode::effective_mode(&self.window_mode, snapshot.query.is_empty())
                == window_mode::WindowMode::Compact;
        // CORE-09: motion needs BOTH the in-app setting off and Windows
        // client-area animations on. Both are read at construction (and
        // refreshed on a config reload), never hard-coded.
        let animate = self.animate_motion();
        let now_ms = self.motion_now_ms();
        // A show starts the open fade and the one-time rim sweep, and the same
        // call drops a close glide a previous hide left behind — a reopen can
        // therefore never paint a half-faded shell.
        if snapshot.visible && animate && !self.last_visible {
            self.opened_at = Some(Instant::now());
            self.motion.begin_open(now_ms, animate);
        }
        // The height the effective window mode wants right now: the target the
        // compact ↔ expanded travel runs toward.
        let target_height = if compact {
            window_mode::compact_height()
        } else {
            window_mode::expanded_height()
        };
        // The root result list is the only surface whose highlight slides: a
        // sub-view, the Settings route and the Switch Windows list pass `0`
        // rows, which snaps the pill instead of sliding it over a list that is
        // not painted (`0` also covers an empty result list).
        let root_list = !self.settings_open
            && !self.window_switcher.open
            && self
                .desktop
                .as_ref()
                .is_none_or(|desktop| desktop.sub_view == desktop_shell::ActiveSubView::Root);
        // One advance of every live-motion clock per render. `animate == false`
        // (lab, reduced motion) snaps all of them, which is what keeps a lab
        // capture and `ui-lint` on the settled frame.
        let frame = self.motion.frame(animations::FrameRequest {
            now_ms,
            animate,
            selection: snapshot.selection,
            rows: if root_list { snapshot.rows.len() } else { 0 },
            target_height,
        });
        // Zero idle frames: the motion clocks ask for the next frame only while
        // something is actually moving (open fade, rim sweep, height travel,
        // row reveal, selection slide, close glide).
        if frame.wants_frame {
            window.request_animation_frame();
        }
        // A compact ↔ expanded travel needs the glass canvas behind it, so the
        // transparent compact root waits for the travel to settle.
        let expanded_canvas = !compact || frame.height.is_some();
        let root = if expanded_canvas {
            glass::glass_root()
        } else {
            glass::glass_root_compact()
        };
        let root = if let Some(desktop) = &self.desktop {
            let listener = cx.listener(Self::handle_desktop_key_down);
            root.track_focus(&desktop.focus).on_key_down(listener)
        } else {
            root
        };
        // The close glide finished on this frame: finalise the hide exactly like
        // the immediate close always did, so the poll loop restores focus on its
        // next tick.
        if frame.close_finished {
            if let Some(desktop) = &self.desktop {
                Self::hide_now(&desktop.state, &desktop.hide_requested);
            }
        }
        if !snapshot.visible || frame.close_finished {
            // Closed launcher: the bare window (the dump does the same).
            // Closing also exits the Settings route, so the next open
            // always starts on the root shell.
            self.settings_open = false;
            self.last_visible = false;
            self.last_actions_open = false;
            self.opened_at = None;
            self.view_transition_at = None;
            self.actions_opened_at = None;
            self.action_submenu = None;
            self.subview_menu = None;
            self.pending_confirm = None;
            self.last_activation = None;
            self.draft = None;
            self.window_switcher.exit();
            // Snap every clock to the height the next open starts from, so a
            // glide cut short by an outside hide can never leak into it.
            self.motion.reset(target_height);
            // A click queued for the closed window must not fire on reopen.
            desktop_shell::clear_ui_actions();
            let _ = take_desktop_actions();
            ui_actions::set_open_progress(1.0);
            return if frame.close_finished {
                // The finished glide paints one fully transparent frame, so the
                // shell never flashes back at full opacity before the Win32
                // hide lands.
                root.opacity(frame.opacity).mt(px(frame.glide))
            } else {
                root
            };
        }
        self.last_visible = true;
        self.sync_shell_state(&snapshot, window);
        // Clicks queued by `ui_root` / `ui_actions` / `ui_subviews` run here,
        // through the same methods the keyboard uses.
        self.pump_desktop_actions(&snapshot, cx);
        let current_view_tag: u8 = if let Some(desktop) = &self.desktop {
            if desktop
                .quick_ai
                .lock()
                .expect("quick ai lock poisoned")
                .is_active()
            {
                1
            } else {
                // One tag per surface via `SubViewMeta`: a tag change restarts
                // the 90 ms view cross-fade, so two different sub-views never share one.
                if desktop.sub_view == desktop_shell::ActiveSubView::Root && self.settings_open {
                    4
                } else {
                    crate::views::subview::SubViewMeta::view_tag(desktop.sub_view)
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

        // Open fade and view-transition progress (0 % idle GPU once settled).
        //
        // Both curves are the `[motion]` token curves themselves
        // ([`animations::open_alpha`] / [`animations::open_glide`]): the fade is
        // the alpha GPUI can paint directly, and because gpui 0.2.2 has no
        // `div` transform, the 0.98 → 1.0 scale is applied as the same eased
        // inset glide (`open_scale_from` → 6 px at t=0, 0 px at t=1). Reduced
        // motion (the in-app flag or Windows client-area animations off) snaps
        // both to their settled values, which is why `animate` gates the clock.
        //
        // The open curve rides the live-motion frame loop rather than asking for
        // frames itself: it can never outlive the clocks, so a fade that would
        // otherwise freeze half-painted snaps to settled instead.
        let open_elapsed_ms = self
            .opened_at
            .map(|started| u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        let open_alpha = match open_elapsed_ms {
            Some(elapsed) if animate && frame.wants_frame => {
                let alpha = animations::open_alpha(elapsed);
                if alpha < 1.0 {
                    alpha
                } else {
                    self.opened_at = None;
                    1.0
                }
            }
            _ => {
                self.opened_at = None;
                1.0
            }
        };
        let open_glide = match open_elapsed_ms {
            Some(elapsed) if animate && open_alpha < 1.0 => animations::open_glide(elapsed),
            _ => 0.0,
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
        // CORE-09: one root paint for every clock. The open fade (110 ms) and
        // the close glide (80 ms) are mutually exclusive, so the lower opacity
        // and the larger glide are the curve that is actually moving. A settled
        // frame adds neither, which keeps lab, reduced motion and the idle
        // shell pixel-identical to the pre-animation window.
        let opacity = open_alpha.min(frame.opacity);
        let glide = open_glide.max(frame.glide);
        let root = if animate && (opacity < 1.0 || glide > 0.0) {
            root.opacity(opacity).mt(px(glide))
        } else {
            root
        };
        // The specular rim sweep paints only while it is actually running, and
        // only over the expanded glass canvas: `rim_ms` is `None` once it
        // finished (or in lab / reduced motion) and `rim_sweep_layer` answers
        // `None` then, so a settled shell paints no strip at all.
        let root = match frame.rim_ms {
            Some(elapsed) if expanded_canvas => {
                let progress = animations::rim_sweep_progress(elapsed, false, false);
                match glass::rim_sweep_layer(progress, animations::rim_sweep_opacity()) {
                    Some(sweep) => root.child(sweep),
                    None => root,
                }
            }
            _ => root,
        };
        let wrap_content = |child: gpui::AnyElement| -> gpui::AnyElement {
            if animate && (open_alpha < 1.0 || view_eased < 1.0) {
                let alpha = (0.45 + 0.55 * view_eased).min(1.0);
                gpui::div()
                    .size_full()
                    .opacity(alpha)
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
        //
        // The floating panel cards (a `Ctrl+K` sub-view panel) ride on top of
        // whichever surface is active, so they are cloned out before the
        // mutable borrow of the desktop shell below.
        let submenu_card = self.action_submenu.clone();
        let subview_card = self.subview_menu.clone();
        // WIN-17: Switch Windows paints over the shell like Quick AI. It is a
        // flag on the view (there is no `ActiveSubView` variant for it), so it
        // is checked before the sub-view match instead of inside it.
        if self.window_switcher.open {
            if let Some(desktop) = &self.desktop {
                let rows = self.window_switcher.rows();
                let query = self.window_switcher.query.clone();
                let selection = self.window_switcher.selection;
                let state = Some(Arc::clone(&desktop.state));
                return with_menu_cards(
                    root.child(wrap_content(
                        window_switcher_view(&rows, &query, selection, state).into_any_element(),
                    )),
                    None,
                    subview_card.as_ref(),
                );
            }
        }
        if let Some(desktop) = &mut self.desktop {
            match desktop.sub_view {
                desktop_shell::ActiveSubView::ClipboardHistory => {
                    // CLIP-04: the pills set the shell's own kind filter
                    // (`desktop-clip-filter:<kind>`), so the rows, the
                    // selection and the painted pill can never disagree.
                    let query = desktop.clipboard.query.clone();
                    let rows = ui_subviews::clipboard_rows_for_filter(
                        &desktop.exec,
                        &query,
                        desktop.clipboard.filter,
                    );
                    let selection = desktop.clipboard.selection;
                    let filter_kind = desktop.clipboard.filter_label();
                    let state = Some(Arc::clone(&desktop.state));
                    return with_menu_cards(
                        root.child(wrap_content(
                            clipboard_shell_interactive(
                                rows,
                                &query,
                                selection,
                                filter_kind,
                                state,
                            )
                            .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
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
                    let state = Some(Arc::clone(&desktop.state));
                    return with_menu_cards(
                        root.child(wrap_content(
                            file_shell_with_quick_look(
                                hits,
                                &query,
                                selection,
                                pending,
                                &desktop.quick_look,
                                state,
                            )
                            .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                desktop_shell::ActiveSubView::EmojiPicker => {
                    let rows = desktop.emoji.rows();
                    let query = desktop.emoji.query.clone();
                    let selection = desktop.emoji.selection;
                    let state = Some(Arc::clone(&desktop.state));
                    return with_menu_cards(
                        root.child(wrap_content(
                            emoji_shell_interactive(&rows, &query, selection, state)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                desktop_shell::ActiveSubView::Notes => {
                    let filtered = desktop.notes.filtered();
                    let query = desktop.notes.query.clone();
                    let selection = desktop.notes.selection;
                    // The `Ctrl+N` composer paints above the list.
                    let draft = self.draft.as_ref();
                    let state = Some(Arc::clone(&desktop.state));
                    return with_menu_cards(
                        root.child(wrap_content(
                            notes_shell_interactive(&filtered, &query, selection, draft, state)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                desktop_shell::ActiveSubView::Snippets => {
                    let filtered = desktop.snippets.filtered();
                    let query = desktop.snippets.query.clone();
                    let selection = desktop.snippets.selection;
                    // The `Ctrl+N` composer paints above the list.
                    let draft = self.draft.as_ref();
                    let state = Some(Arc::clone(&desktop.state));
                    return with_menu_cards(
                        root.child(wrap_content(
                            snippets_shell_interactive(&filtered, &query, selection, draft, state)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // EXT-01 / EXT-03: the extension view the host produced for
                // an `ext:…` / `script:…` row. `open_extension_view` always
                // stores the state together with the sub-view, so a missing
                // one falls back to root search instead of an empty pane.
                desktop_shell::ActiveSubView::Extension => {
                    if let Some(view) = desktop.ext_view.as_ref() {
                        return with_menu_cards(
                            root.child(wrap_content(
                                ui_subviews::render_extension_view(view).into_any_element(),
                            )),
                            None,
                            subview_card.as_ref(),
                        );
                    }
                    desktop.sub_view = desktop_shell::ActiveSubView::Root;
                }
                // AI-02: standalone AI Chat (history sidebar, thread, composer).
                desktop_shell::ActiveSubView::AiChat => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_ai_notes::render_ai_chat_view(&desktop.ai_chat)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // AI-03 / AI-08: command picker with the rendered prompt preview.
                desktop_shell::ActiveSubView::AiCommands => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_ai_notes::render_ai_commands_view(&desktop.ai_commands)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // WINT-10: Translate Text (input, direction, result).
                desktop_shell::ActiveSubView::Translator => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_win_tools::render_translator_view(&desktop.translator)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // WINT-12: My Schedule / Calendar.
                desktop_shell::ActiveSubView::Calendar => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_win_tools::render_calendar_view(&desktop.calendar)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // WINT-11: Focus Session (presets, timer, blocklist).
                desktop_shell::ActiveSubView::FocusSession => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_win_tools::render_focus_session_view(
                                &desktop.focus_session,
                            )
                            .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // WINT-15: Dictation (live buffer, transcript ring).
                desktop_shell::ActiveSubView::Dictation => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_win_tools::render_dictation_view(&desktop.dictation)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // Browser tabs / bookmarks / history.
                desktop_shell::ActiveSubView::Browser => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_media_browser::render_browser_view(&desktop.browser)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // Games launcher (platform tabs, installed library).
                desktop_shell::ActiveSubView::Games => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_media_browser::render_games_view(&desktop.games)
                                .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
                }
                // Screenshots OCR search.
                desktop_shell::ActiveSubView::Screenshots => {
                    return with_menu_cards(
                        root.child(wrap_content(
                            crate::views_media_browser::render_screenshots_view(
                                &desktop.screenshots,
                            )
                            .into_any_element(),
                        )),
                        None,
                        subview_card.as_ref(),
                    );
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
        if compact && !snapshot.actions_open && frame.height.is_none() {
            // The bar-only surface has no room for a floating panel: close any
            // open level so the next expansion never resurrects it.
            self.action_submenu = None;
            self.subview_menu = None;
            return root.child(wrap_content(
                compact_shell_with_favorites(
                    &snapshot,
                    window_mode::shows_favorites_strip(&self.window_mode),
                )
                .into_any_element(),
            ));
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
        // A toast that expires between frames would otherwise stay painted
        // until the next input: repaint exactly when it runs out.
        self.schedule_toast_expiry_repaint(cx);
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
        // The motion-aware root shell: the sliding selection pill
        // (`frame.selection_y`) and the compact → expanded row reveal
        // (`frame.list_fade_ms`) are the only two things it adds, and both are
        // `None` on a settled frame — which is exactly what lab and reduced
        // motion pass, so their tree is the one `ui_root` tests pin.
        let shell = root_shell_motion(
            &snapshot,
            &toast_text,
            desktop_state,
            &self.root_scroll,
            &frame,
        );
        // A compact ↔ expanded travel paints that shell clipped to the
        // travelling height, so it grows out of (and collapses back into) the
        // bar instead of snapping between two heights. A settled frame paints
        // the full-height shell with no wrapper at all.
        let shell: gpui::AnyElement = match frame.height {
            Some(height) => gpui::div()
                .w_full()
                .h(px(height))
                .overflow_hidden()
                .child(shell)
                .into_any_element(),
            None => shell.into_any_element(),
        };
        with_menu_cards(
            root.child(wrap_content(shell)),
            submenu_card.as_ref(),
            subview_card.as_ref(),
        )
    }
}

// ── Action Panel / sub-view menu plumbing ──────────────────────────

/// The selected row as a catalog item, so an Action Panel verb can read the
/// real `path` / `exe` behind it.
///
/// The desktop catalog is the source of truth; a fixture row (legacy lab,
/// tests) falls back to a kind-only item built from its tag.
fn selected_row_item(
    snapshot: &StateSnapshot,
    exec: &Arc<Mutex<desktop_exec::DesktopExecContext>>,
) -> Option<zug_search::SearchItem> {
    let row = snapshot.rows.get(snapshot.selection)?;
    let catalog_item = {
        let guard = exec.lock().expect("desktop exec lock poisoned");
        guard
            .catalog
            .items()
            .iter()
            .find(|item| item.id == row.id)
            .cloned()
    };
    Some(catalog_item.unwrap_or_else(|| {
        zug_search::SearchItem::new(
            row.id.clone(),
            row.title.clone(),
            search::kind_for_tag(&row.tag),
        )
        .subtitle(row.subtitle.clone())
    }))
}

/// `Ctrl+C` with no other modifier: the chip every copy action advertises.
///
/// `/` root search keeps its plain meaning (nothing is selected there), so
/// the caller only reads this while the Action Panel is open.
fn is_copy_shortcut(keystroke: &gpui::Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    modifiers.control
        && !modifiers.alt
        && !modifiers.shift
        && !modifiers.platform
        && keystroke.key.eq_ignore_ascii_case("c")
}

/// `query` re-targeted to `target` (`100 eur` → `100 eur in USD`) and
/// formatted by the calculator's own currency engine.
///
/// Pure, so the `Convert To… ›` verbs are unit-testable without touching the
/// clipboard.
fn converted_copy_text(query: &str, target: &str) -> Option<String> {
    if target.is_empty() {
        return None;
    }
    // Drop an existing `in …` / `to …` clause so re-targeting never builds
    // `100 eur in usd in gbp`.
    let base: String = query
        .split_whitespace()
        .take_while(|word| !word.eq_ignore_ascii_case("in") && !word.eq_ignore_ascii_case("to"))
        .collect::<Vec<_>>()
        .join(" ");
    if base.is_empty() {
        return None;
    }
    let rewritten = format!("{base} in {target}");
    zug_calc::currency::convert_query(&rewritten, zug_calc::currency::bundled_rates())
        .map(|result| result.copy_text)
}

/// The [`SwitcherAction`](zug_wm::switcher::SwitcherAction) behind a
/// `desktop-window-action:<id>` token (`switch-focus`, `switch-minimize`,
/// `switch-close`, `switch-fullscreen`, `switch-minimize-to-tray`).
fn window_action_for(id: &str) -> Option<zug_wm::switcher::SwitcherAction> {
    use zug_wm::switcher::SwitcherAction;
    match id.trim() {
        "switch-focus" => Some(SwitcherAction::Focus),
        "switch-minimize" => Some(SwitcherAction::Minimize),
        "switch-close" => Some(SwitcherAction::Close),
        "switch-fullscreen" => Some(SwitcherAction::Fullscreen),
        "switch-minimize-to-tray" => Some(SwitcherAction::MinimizeToTray),
        _ => None,
    }
}

/// Verbs of the Switch Windows `Ctrl+K` panel (WIN-17).
fn window_switcher_menu_verbs() -> Vec<SubViewVerb> {
    vec![
        SubViewVerb {
            id: "switch-focus",
            title: "Focus Window",
            destructive: false,
        },
        SubViewVerb {
            id: "switch-minimize",
            title: "Minimize Window",
            destructive: false,
        },
        SubViewVerb {
            id: "switch-fullscreen",
            title: "Toggle Fullscreen",
            destructive: false,
        },
        SubViewVerb {
            id: "switch-minimize-to-tray",
            title: "Minimize to Tray",
            destructive: false,
        },
        SubViewVerb {
            id: "switch-close",
            title: "Close Window",
            destructive: true,
        },
    ]
}

/// Verbs of the Clipboard History `Ctrl+K` panel (CLIP-04/05/08).
fn clipboard_menu_verbs() -> Vec<SubViewVerb> {
    vec![
        SubViewVerb {
            id: "pin",
            title: "Pin / Unpin",
            destructive: false,
        },
        SubViewVerb {
            id: "plain-paste",
            title: "Paste as Plain Text",
            destructive: false,
        },
        SubViewVerb {
            id: "delete",
            title: "Delete from History",
            destructive: true,
        },
        SubViewVerb {
            id: "clear",
            title: "Clear History (pinned kept)",
            destructive: true,
        },
    ]
}

/// Verbs of the File Search `Ctrl+K` panel (FILE-01..10).
fn file_menu_verbs() -> Vec<SubViewVerb> {
    vec![
        SubViewVerb {
            id: "open",
            title: "Open",
            destructive: false,
        },
        SubViewVerb {
            id: "reveal",
            title: "Reveal in Explorer",
            destructive: false,
        },
        SubViewVerb {
            id: "copy-path",
            title: "Copy Path",
            destructive: false,
        },
        SubViewVerb {
            id: "recycle",
            title: "Move to Recycle Bin",
            destructive: true,
        },
    ]
}

/// Verbs of the Notes `Ctrl+K` panel (WINT-13).
fn notes_menu_verbs() -> Vec<SubViewVerb> {
    vec![
        SubViewVerb {
            id: "copy",
            title: "Copy Note",
            destructive: false,
        },
        SubViewVerb {
            id: "delete",
            title: "Delete Note",
            destructive: true,
        },
    ]
}

/// Verbs of the Snippets `Ctrl+K` panel (SNIP-03).
fn snippets_menu_verbs() -> Vec<SubViewVerb> {
    vec![
        SubViewVerb {
            id: "copy",
            title: "Copy Snippet",
            destructive: false,
        },
        SubViewVerb {
            id: "delete",
            title: "Delete Snippet",
            destructive: true,
        },
    ]
}

/// A one-format `CF_UNICODETEXT` clipboard item for text Zug owns (an emoji
/// glyph, an expanded snippet), so [`desktop_exec::paste_clipboard_item`]
/// can paste it into the previous window.
fn text_clipboard_item(text: &str) -> Option<zug_clip::ClipboardItem> {
    let mut data: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    data.extend_from_slice(&[0, 0]);
    zug_clip::build_item(
        vec![zug_clip::FormatBlob::new(
            zug_clip::item::FORMAT_UNICODE_TEXT,
            data,
        )],
        "Zug",
        0,
    )
}

/// Notes folder (`%LOCALAPPDATA%\Zug\notes`), the one `NotesViewState` reads.
fn notes_folder() -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())?;
    Some(std::path::PathBuf::from(local).join("Zug").join("notes"))
}

/// Deletes one Markdown note (dry-run gated) and reports the outcome.
fn delete_note_file(file_name: &str) -> desktop_exec::ExecOutcome {
    let Some(folder) = notes_folder() else {
        return desktop_exec::ExecOutcome::Failed("notes folder is unavailable".to_owned());
    };
    // No file name or folder path in the evidence log: both are user
    // content / account-identifying, and the toast still names the file.
    if zug_platform::skip_if_dry_run("delete-note", format!("chars={}", file_name.len())) {
        return desktop_exec::ExecOutcome::Executed {
            toast: format!("Dry run: Deleted {file_name}"),
            hide_launcher: false,
        };
    }
    match desktop_shell::remove_note(&folder, &folder.join(file_name)) {
        Ok(()) => desktop_exec::ExecOutcome::Executed {
            toast: format!("Deleted {file_name}"),
            hide_launcher: false,
        },
        Err(err) => desktop_exec::ExecOutcome::Failed(err),
    }
}

/// Deletes one snippet from `snippets.db` (dry-run gated) and reports it.
fn delete_snippet_record(id: &str) -> desktop_exec::ExecOutcome {
    let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) else {
        return desktop_exec::ExecOutcome::Failed("snippets folder is unavailable".to_owned());
    };
    let path = std::path::PathBuf::from(local)
        .join("Zug")
        .join("snippets.db");
    if zug_platform::skip_if_dry_run("delete-snippet", format!("id_chars={}", id.len())) {
        return desktop_exec::ExecOutcome::Executed {
            toast: format!("Dry run: Deleted snippet {id}"),
            hide_launcher: false,
        };
    }
    match zug_snip::SnippetStore::open(&path) {
        Ok(store) => match store.delete(id) {
            Ok(true) => desktop_exec::ExecOutcome::Executed {
                toast: format!("Deleted snippet {id}"),
                hide_launcher: false,
            },
            Ok(false) => desktop_exec::ExecOutcome::Failed("snippet is already gone".to_owned()),
            Err(err) => desktop_exec::ExecOutcome::Failed(format!("delete failed: {err}")),
        },
        Err(err) => desktop_exec::ExecOutcome::Failed(format!("snippets.db is unavailable: {err}")),
    }
}

/// One floating card of verbs in the Action Panel's own slot (bottom-right).
///
/// Used for two surfaces that share the same look: an Action Panel sub-menu
/// level (`Copy ›` → Copy Name / Copy Exe) and a sub-view's `Ctrl+K` panel
/// (Clipboard / File Search / Notes / Snippets). Rows are real hit targets:
/// a click queues `action_prefix<index>` through [`desktop_action`], the same
/// dispatcher the keyboard uses.
fn floating_menu_card(
    title: &str,
    rows: &[(String, bool)],
    selected: usize,
    id_prefix: &'static str,
    action_prefix: &'static str,
) -> gpui::Div {
    let palette = zug_ui::active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let mut card = gpui::div()
        .absolute()
        .bottom(px(layout.footer_height + layout.spacing[1]))
        .right(px(layout.spacing[2]))
        .w(px(320.0))
        .flex()
        .flex_col()
        .rounded(px(tokens.radii.modal))
        .bg(gpui_color(palette.card))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.border))
        .overflow_hidden()
        .child(
            gpui::div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(layout.spacing[2]))
                .px(px(layout.spacing[2]))
                .py(px(layout.spacing[1]))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w(px(0.0))
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight(600.0))
                        .text_color(gpui_color(palette.ink))
                        .truncate()
                        .child(title.to_owned()),
                )
                .child(
                    gpui::div()
                        .flex_shrink_0()
                        .font_family(tokens.type_.family.clone())
                        .text_size(px(tokens.type_.type_tag.size))
                        .font_weight(gpui::FontWeight(500.0))
                        .text_color(gpui_color(palette.muted))
                        .child("Actions"),
                ),
        )
        .child(
            gpui::div()
                .h(px(glass::hairline_thickness()))
                .bg(gpui_color(palette.divider)),
        );
    for (index, (label, destructive)) in rows.iter().enumerate() {
        let is_selected = index == selected;
        let text_color = if *destructive {
            palette.danger
        } else {
            palette.ink
        };
        let mut row = gpui::div()
            .id((id_prefix, index))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout.spacing[1]))
            .h(px(28.0))
            .mx(px(layout.spacing[1]))
            .px(px(layout.spacing[1]))
            .rounded(px(tokens.radii.card))
            .font_family(tokens.type_.family.clone())
            .text_size(px(12.5))
            .font_weight(gpui::FontWeight(500.0))
            .text_color(gpui_color(text_color))
            .child(gpui::div().min_w(px(0.0)).truncate().child(label.clone()));
        row = if is_selected {
            row.bg(gpui_color(palette.accent_soft))
        } else {
            row.hover(|state| state.bg(gpui_color(palette.row_hover)))
        };
        let token = format!("{action_prefix}{index}");
        use gpui::StatefulInteractiveElement as _;
        card = card.child(row.on_click(move |_, window, _| {
            desktop_action(window, token.clone());
        }));
    }
    card.child(
        gpui::div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout.spacing[2]))
            .px(px(layout.spacing[2]))
            .py(px(layout.spacing[1]))
            .font_family(tokens.type_.family.clone())
            .text_size(px(tokens.type_.type_tag.size))
            .font_weight(gpui::FontWeight(500.0))
            .text_color(gpui_color(palette.muted))
            .child("Enter to run")
            .child("Esc to go back"),
    )
}

/// Appends the floating panel cards (an Action Panel sub-menu level and/or a
/// sub-view `Ctrl+K` panel) on top of `container`, so every surface — root,
/// Clipboard, Files, Emoji, Notes, Snippets — can show them.
fn with_menu_cards(
    container: gpui::Div,
    submenu: Option<&ActionSubmenu>,
    menu: Option<&SubViewMenu>,
) -> gpui::Div {
    let mut container = container;
    if let Some(submenu) = submenu {
        let rows: Vec<(String, bool)> = submenu
            .children
            .iter()
            .map(|child| {
                (
                    child.title.clone(),
                    ui_actions::is_destructive_action(child),
                )
            })
            .collect();
        container = container.child(floating_menu_card(
            &submenu.parent_title,
            &rows,
            submenu.selection,
            "action-submenu-row",
            "desktop-panel-exec-child:",
        ));
    }
    if let Some(menu) = menu {
        let rows: Vec<(String, bool)> = menu
            .verbs
            .iter()
            .map(|verb| (verb.title.to_owned(), verb.destructive))
            .collect();
        container = container.child(floating_menu_card(
            &menu.title,
            &rows,
            menu.selection,
            "subview-menu-row",
            "desktop-subview-verb:",
        ));
    }
    container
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

    /// Like [`desktop_harness`], but root search ranks the six lab fixtures
    /// instead of an (empty) test catalog, so the Action Panel has real rows to
    /// step through.
    fn fixture_harness() -> DesktopHarness {
        let cx = TestAppContext::single();
        let options = cx.update(|cx| window_options(cx));
        let state = Arc::new(LabAppState::new());
        state.open();
        let exec = Arc::new(Mutex::new(crate::desktop_exec::DesktopExecContext::new(
            Arc::new(crate::desktop_catalog::DesktopCatalog::empty_catalog_for_test()),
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

    /// A bare keystroke (no modifiers), as GPUI delivers it.
    fn plain(key: &str) -> gpui::KeyDownEvent {
        gpui::KeyDownEvent {
            keystroke: gpui::Keystroke {
                modifiers: gpui::Modifiers::none(),
                key: key.to_owned(),
                key_char: None,
            },
            is_held: false,
        }
    }

    /// `Shift` + `key` (the `Shift+Tab` the shell maps to `Up`).
    fn shift(key: &str) -> gpui::KeyDownEvent {
        gpui::KeyDownEvent {
            keystroke: gpui::Keystroke {
                modifiers: gpui::Modifiers {
                    shift: true,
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
    fn startup_theme_prefers_the_env_then_the_pinned_config_then_the_system() {
        // `ZUG_THEME` pins the palette: that is how a lab capture picks a
        // theme, whatever the isolated lab config.toml says.
        assert_eq!(
            startup_theme(Some("dark"), "light", true, false),
            ThemeMode::Dark
        );
        assert_eq!(
            startup_theme(Some("light"), "system", true, true),
            ThemeMode::Light
        );
        // An unknown env value falls through to the config string.
        assert_eq!(
            startup_theme(Some("sepia"), "dark", true, false),
            ThemeMode::Dark
        );
        // A pinned `theme` always wins over the system preference, so the
        // picker's persisted value can never be overridden on reload.
        assert_eq!(startup_theme(None, "dark", false, false), ThemeMode::Dark);
        assert_eq!(startup_theme(None, " DARK ", true, false), ThemeMode::Dark);
        assert_eq!(startup_theme(None, "light", false, true), ThemeMode::Light);
        assert_eq!(startup_theme(None, " LIGHT ", true, true), ThemeMode::Light);
        // `system` (and an unknown/empty string, which is the same
        // preference) follows Windows while `follow_system_appearance` is on.
        assert_eq!(startup_theme(None, "system", true, true), ThemeMode::Dark);
        assert_eq!(
            startup_theme(None, "system", true, false),
            ThemeMode::Light,
            "follow system + a light Windows theme is Crisp Ice"
        );
        assert_eq!(startup_theme(None, "", true, false), ThemeMode::Light);
        assert_eq!(startup_theme(None, "nonsense", true, true), ThemeMode::Dark);
        // With the toggle off and no pinned theme, keep the default look.
        assert_eq!(startup_theme(None, "system", false, false), ThemeMode::Dark);
        assert_eq!(startup_theme(None, "", false, false), ThemeMode::Dark);
    }

    /// Clears the platform appearance override on drop, so a panicking
    /// assertion cannot pin the OS answer for the rest of the test binary.
    struct AppearanceOverrideGuard;

    impl Drop for AppearanceOverrideGuard {
        fn drop(&mut self) {
            zug_platform::appearance::clear_test_override();
        }
    }

    #[test]
    fn theme_for_startup_reads_the_system_preference_for_a_system_theme() {
        // The lab guard makes the platform query deterministic: dry-run returns
        // the override (never the registry) and logs the query intent.
        let _env = LabConfigGuard::new("theme-system");
        let _override = AppearanceOverrideGuard;
        zug_platform::appearance::set_test_override(Some(false));
        assert!(!system_prefers_dark(), "the override says Windows is light");
        assert_eq!(theme_for_startup(None, "system"), ThemeMode::Light);
        assert_eq!(theme_for_startup(None, "nonsense"), ThemeMode::Light);
        // A pinned theme never consults the system.
        assert_eq!(theme_for_startup(None, "dark"), ThemeMode::Dark);
        zug_platform::appearance::set_test_override(Some(true));
        assert_eq!(theme_for_startup(None, "system"), ThemeMode::Dark);
    }

    #[test]
    fn startup_theme_config_honours_follow_system_appearance() {
        let _env = LabConfigGuard::new("theme-follow");
        let _override = AppearanceOverrideGuard;
        let _theme = zug_ui::ThemeTestGuard::lock();
        zug_platform::appearance::set_test_override(Some(false)); // Windows: light

        let following = zug_config::AppConfig {
            theme: "system".to_owned(),
            follow_system_appearance: true,
            ..zug_config::AppConfig::default()
        };
        assert_eq!(
            theme_for_startup_config(None, &following),
            ThemeMode::Light,
            "the toggle follows a light Windows theme"
        );

        let not_following = zug_config::AppConfig {
            follow_system_appearance: false,
            ..following.clone()
        };
        assert_eq!(
            theme_for_startup_config(None, &not_following),
            ThemeMode::Dark,
            "the toggle off keeps the shipped Midnight Blue look"
        );

        // What the Appearance picker persists: `theme = light|dark` beats the
        // system and the toggle, which is how a reload cannot snap back.
        zug_platform::appearance::set_test_override(Some(true)); // Windows: dark
        let picked_light = zug_config::AppConfig {
            theme: "light".to_owned(),
            follow_system_appearance: false,
            ..zug_config::AppConfig::default()
        };
        assert_eq!(
            theme_for_startup_config(None, &picked_light),
            ThemeMode::Light
        );
        assert_eq!(
            apply_startup_theme_config(Some("dark"), &picked_light),
            ThemeMode::Dark,
            "ZUG_THEME still pins a lab capture"
        );
        assert_eq!(zug_ui::active_theme(), ThemeMode::Dark);
        assert_eq!(
            apply_startup_theme_config(None, &picked_light),
            ThemeMode::Light
        );
        assert_eq!(zug_ui::active_theme(), ThemeMode::Light);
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
    fn action_panel_tab_steps_the_highlight_instead_of_opening_quick_ai() {
        // `Tab` maps to `QuickAi`, but the Action Panel owns the keyboard while
        // it is open: Tab steps the highlight down exactly like `Down` instead
        // of jumping into the AI composer behind the panel (which stranded the
        // panel over the composer).
        let mut harness = fixture_harness();
        harness
            .handle
            .update(&mut harness.cx, |view, window, cx| {
                let state = Arc::clone(&harness.state);
                assert!(view.desktop.is_some(), "the desktop shell backs the view");
                state.press_key("ctrl+k").expect("open the action panel");
                let opened = state.snapshot();
                assert!(opened.actions_open, "the action panel is open");
                let count = ui_actions::actions_for_snapshot_filtered(&opened, "").len();
                assert!(
                    count >= 2,
                    "the panel needs a second row for Tab to reach: {count}"
                );
                assert_eq!(view.action_selection, 0, "the panel opens on its primary");

                view.handle_desktop_key_down(&plain("tab"), window, cx);
                assert_eq!(view.action_selection, 1, "Tab steps the panel down");
                assert!(
                    state.snapshot().actions_open,
                    "Tab must not close the panel"
                );
                assert_eq!(
                    view.active_sub_view(),
                    desktop_shell::ActiveSubView::Root,
                    "Tab must not switch the sub-view behind the panel"
                );
                assert!(
                    !view
                        .desktop
                        .as_ref()
                        .expect("desktop")
                        .quick_ai
                        .lock()
                        .expect("quick ai")
                        .is_active(),
                    "Tab must never enter Quick AI while the panel is open"
                );
                assert!(
                    state.snapshot().query.is_empty(),
                    "the root query is untouched"
                );

                // Shift+Tab keeps its `Up` meaning: back to the primary action.
                view.handle_desktop_key_down(&shift("tab"), window, cx);
                assert_eq!(view.action_selection, 0, "Shift+Tab steps back up");

                // With the panel closed the same chord still opens Quick AI.
                state.press_key("ctrl+k").expect("close the action panel");
                assert!(!state.snapshot().actions_open);
                view.handle_desktop_key_down(&plain("tab"), window, cx);
                assert_eq!(
                    view.active_sub_view(),
                    desktop_shell::ActiveSubView::QuickAi,
                    "a closed panel leaves Tab to Quick AI"
                );
            })
            .expect("Tab in the action panel");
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
    fn compact_clip_height_accepts_the_launcher_view_and_ignores_the_action_panel() {
        // CORE-07: the snapshot view reads `launcher` (not `root`), which is
        // why the compact clip used to never apply. It must clip the bar only,
        // and never while the Action Panel / Settings covers the window.
        let state = Arc::new(LabAppState::new());
        let mut view = LauncherView::with_app_state(Arc::clone(&state));
        view.window_mode = window_mode::WindowModeConfig::compact();
        state.open();
        assert_eq!(state.snapshot().view, "launcher");
        assert!(
            view.visible_clip_height().is_some(),
            "a compact launcher with an empty query clips to the bar"
        );
        state.press_key("ctrl+k").expect("open the action panel");
        assert_eq!(
            view.visible_clip_height(),
            None,
            "the Action Panel hangs below the bar: keep the full window live"
        );
        state.press_key("ctrl+k").expect("close the action panel");
        state.type_text("hdr").expect("type a query");
        assert_eq!(
            view.visible_clip_height(),
            None,
            "a typed query expands the list, so nothing is clipped"
        );
        view.settings_open = true;
        assert_eq!(view.visible_clip_height(), None, "Settings owns the window");
    }

    #[test]
    fn compact_mode_starts_without_forcing_the_favorites_strip() {
        let view = LauncherView::with_config(true, false);
        assert_eq!(view.window_mode.mode, window_mode::WindowMode::Compact);
        assert!(
            !view.show_favorites_in_compact(),
            "Show Favorites in Compact Mode is opt-in, never forced"
        );
        let mut view = view;
        view.set_show_favorites_in_compact(true);
        assert!(view.show_favorites_in_compact());
        view.refresh_window_mode(true);
        assert!(
            view.show_favorites_in_compact(),
            "a config reload keeps the strip choice"
        );
        view.refresh_window_mode(false);
        assert_eq!(view.window_mode.mode, window_mode::WindowMode::Expanded);
    }

    #[test]
    fn convert_to_verbs_re_target_the_calculator_query() {
        // `Convert To… ›` copies the same amount in another currency.
        let eur = converted_copy_text("100 usd", "EUR").expect("bundled rates convert usd");
        assert!(eur.contains('\u{20AC}') || eur.contains("EUR"), "{eur}");
        // Re-targeting an existing clause never builds `… in usd in gbp`.
        assert_eq!(
            converted_copy_text("100 usd in gbp", "EUR"),
            converted_copy_text("100 usd", "EUR")
        );
        assert_eq!(converted_copy_text("", "EUR"), None);
        assert_eq!(converted_copy_text("100 usd", ""), None);
    }

    #[test]
    fn every_switcher_menu_verb_maps_to_a_window_action() {
        // The `Ctrl+K` panel of the switcher dispatches by verb id, and the
        // pump's `desktop-window-action:<id>` tokens use the same table: a verb
        // without an action would be a dead row.
        for verb in window_switcher_menu_verbs() {
            assert!(
                window_action_for(verb.id).is_some(),
                "menu verb {} has no switcher action",
                verb.id
            );
        }
        assert_eq!(
            window_action_for("switch-close"),
            Some(zug_wm::switcher::SwitcherAction::Close)
        );
        assert_eq!(
            window_action_for(" switch-focus "),
            Some(zug_wm::switcher::SwitcherAction::Focus),
            "ids are trimmed before matching"
        );
        assert_eq!(window_action_for("switch-nope"), None);
        // The destructive verb paints in the danger colour, never silently.
        assert!(window_switcher_menu_verbs()
            .iter()
            .any(|verb| verb.id == "switch-close" && verb.destructive));
    }

    #[test]
    fn a_view_switch_drops_the_composer_and_the_switcher() {
        // Both live on the view (the shell has no field for them), so a view
        // switch is the only thing that can reset them: a stale composer or a
        // switcher left open would paint over the next surface.
        let mut view = LauncherView::new();
        view.draft = Some(desktop_shell::DraftEditor::note());
        view.window_switcher.open = true;
        view.window_switcher.query = "arc".to_owned();
        view.enter_root();
        assert!(view.draft.is_none());
        assert!(!view.window_switcher.open);
        assert!(view.window_switcher.query.is_empty());
    }

    #[test]
    fn sub_view_menus_offer_real_verbs() {
        assert!(clipboard_menu_verbs().iter().any(|verb| verb.id == "pin"));
        assert!(clipboard_menu_verbs().iter().any(|verb| verb.id == "clear"));
        assert!(file_menu_verbs().iter().any(|verb| verb.id == "recycle"));
        assert!(notes_menu_verbs().iter().any(|verb| verb.id == "delete"));
        assert!(snippets_menu_verbs().iter().any(|verb| verb.id == "copy"));
        // A destructive verb paints in the danger colour, never silently.
        assert!(clipboard_menu_verbs()
            .iter()
            .any(|verb| verb.id == "delete" && verb.destructive));
    }

    #[test]
    fn uninstall_confirmation_is_scoped_to_the_armed_app() {
        // P0 guard: the two-press Uninstall confirm is keyed on the exact row
        // id, so arming App A can never confirm App B (Ctrl+K > Uninstall on
        // A, then Ctrl+K > Uninstall on B used to uninstall B unconfirmed).
        let mut view = LauncherView::new();
        assert!(!view.press_uninstall(Some("app-a")), "the first press arms");
        assert_eq!(view.pending_confirm_key(), Some("uninstall:app-a"));
        // A press on another row only arms that row: it is never a confirm.
        assert!(
            !view.press_uninstall(Some("app-b")),
            "arming A must not confirm B"
        );
        assert_eq!(view.pending_confirm_key(), Some("uninstall:app-b"));
        // Coming back to A needs its own arming press before it can confirm.
        assert!(!view.press_uninstall(Some("app-a")));
        assert!(view.press_uninstall(Some("app-a")));
        assert_eq!(
            view.pending_confirm_key(),
            None,
            "the confirming press clears the guard"
        );
        // No selection (empty list) can never confirm something.
        assert!(!view.press_uninstall(None));
        assert_eq!(view.pending_confirm_key(), None);
    }

    #[test]
    fn floating_cards_paint_a_submenu_level_and_a_subview_menu() {
        use zug_search::actions::{ActionItem, ActionSlot};
        let submenu = ActionSubmenu {
            parent_id: "copy".to_owned(),
            parent_title: "Copy".to_owned(),
            children: vec![
                ActionItem::new("copy-name", "Copy Name", ActionSlot::Secondary),
                ActionItem::new("copy-exe", "Copy Exe Name", ActionSlot::Secondary),
            ],
            selection: 1,
        };
        let menu = SubViewMenu {
            title: "Clipboard item".to_owned(),
            verbs: clipboard_menu_verbs(),
            selection: 0,
        };
        // Building the cards touches every palette/token lookup they use; a
        // panic or a missing token is a render bug.
        let _ = with_menu_cards(gpui::div(), Some(&submenu), Some(&menu)).into_any_element();
        let _ = with_menu_cards(gpui::div(), None, None).into_any_element();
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
            "Toggle HDR"
        );
        assert_eq!(
            primary_action_label(Some(&row("search-files", "Command"))),
            "Search Files"
        );
        assert_eq!(
            primary_action_label(Some(&row("open-settings", "Command"))),
            "Open Settings"
        );
        assert_eq!(
            primary_action_label(Some(&row("mystery-cmd", "Command"))),
            "Run Command"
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

    /// BUG-01 + Coyote time / Hitstop: exhaustive + seeded state-machine
    /// property test for row-scoped Uninstall confirmation, 4 s arm expiry,
    /// and 250 ms double-activation debounce.
    #[test]
    fn prop_uninstall_confirm_state_machine_and_coyote_time() {
        let base = Instant::now();
        // 1. Exact expiry boundary test.
        let mut view = LauncherView::new();
        assert!(!view.press_uninstall_at(Some("app-a"), base));
        // Still armed at exact boundary.
        assert!(view.press_uninstall_at(Some("app-a"), base + LauncherView::CONFIRM_ARM_WINDOW));
        // Re-arm and expire past window: must NOT confirm, must re-arm instead.
        assert!(!view.press_uninstall_at(Some("app-a"), base));
        let expired = base + LauncherView::CONFIRM_ARM_WINDOW + Duration::from_millis(1);
        assert!(!view.press_uninstall_at(Some("app-a"), expired));
        assert_eq!(view.pending_confirm_key(), Some("uninstall:app-a"));

        // 2. Randomized differential state machine (500 cases × 12 ops).
        let ids = [Some("app-a"), Some("app-b"), Some("app-c"), None];
        let mut seed: u64 = 0xB001_0001;
        let mut next = || -> u64 {
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        for _case in 0..500 {
            let mut v = LauncherView::new();
            let mut model_armed: Option<(String, Instant)> = None;
            let mut now = base;
            for _step in 0..12 {
                now += Duration::from_millis(next() % 5_000);
                match next() % 5 {
                    0..=2 => {
                        let target = ids[(next() as usize) % ids.len()];
                        let got = v.press_uninstall_at(target, now);
                        let expected = match target {
                            None => {
                                model_armed = None;
                                false
                            }
                            Some(id) => {
                                let key = format!("uninstall:{id}");
                                let valid = model_armed.as_ref().is_some_and(|(k, at)| {
                                    k == &key
                                        && now.saturating_duration_since(*at)
                                            <= LauncherView::CONFIRM_ARM_WINDOW
                                });
                                if valid {
                                    model_armed = None;
                                    true
                                } else {
                                    model_armed = Some((key, now));
                                    false
                                }
                            }
                        };
                        assert_eq!(got, expected);
                    }
                    _ => {
                        v.clear_panel_menus();
                        model_armed = None;
                    }
                }
                assert_eq!(
                    v.pending_confirm_key(),
                    model_armed.as_ref().map(|(k, _)| k.as_str())
                );
            }
        }

        // 3. Coyote-time double-activation debounce.
        let mut v = LauncherView::new();
        assert!(!v.is_duplicate_activation("arc", base));
        assert!(v.is_duplicate_activation("arc", base + Duration::from_millis(50)));
        assert!(!v.is_duplicate_activation("vscode", base + Duration::from_millis(50)));
        assert!(!v.is_duplicate_activation("vscode", base + Duration::from_millis(400)));
    }
}
