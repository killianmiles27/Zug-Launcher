//! Lab mode wiring for `zug.exe` (LAB-01 + LAB-02, layout in LAB-04).
//!
//! `zug.exe --lab <name>` (or `ZUG_LAB=<name>`) starts an instance that is safe
//! to run next to the real launcher:
//!
//! * isolated data dir (`%LOCALAPPDATA%\ZugLab\<name>`), own transcript and own
//!   `status.json`;
//! * dry-run forced on, no global hotkey, no keyboard hook;
//! * the window is created hidden and then shown with `SW_SHOWNOACTIVATE` after
//!   `WS_EX_NOACTIVATE` is applied, so it never takes focus;
//! * the layout is the token geometry at a fixed 100% scale;
//! * the font family is pinned to the design token, no enumerated fallback;
//! * a [`FakeClock`](zug_lab::FakeClock) owns animation time;
//! * the automation pipe (LAB-02) serves `zugctl` from a
//!   [`LabAppState`](zug_lab::LabAppState) shared with the view;
//! * `status.json` is written on every state change, and `<data_dir>\quit` ends
//!   the instance so `cargo xtask lab --selftest` never has to kill it.
//!
//! The layout module (`src/layout.rs`) is attached here as
//! [`lab::layout`] so LAB-04 needs no edit to `lib.rs` (outside its
//! owned paths); the pipe already serves the same trees.

use std::sync::Arc;
use std::time::Duration;

#[path = "perf.rs"]
pub mod perf;

use gpui::{div, App, AppContext, Bounds, IntoElement, Pixels, Styled, Window, WindowOptions};
use zug_lab::{
    spawn_pipe_server, LabAppState, LabConfig, LabError, LabFontPolicy, LabInstance, WindowReport,
};
use zug_platform::windows_ext::WS_EX_NOACTIVATE;
use zug_ui::Tokens;

use crate::{gpui_color, window_options, LauncherView};

#[path = "layout.rs"]
pub mod layout;

/// Whether `name` gets the unified `zug-search` evaluator.
///
/// Search-family labs (`srch-01`, …) rank live; the shell-feature labs
/// whose assertions read the unified catalog surface (`core-14`,
/// `core-18`, `core-24`) do too — their rows (app catalog, Settings
/// deep links) do not exist in the legacy 6-fixture shape. Every other
/// name keeps the 6-fixture shape so LAB-02/04/05/08 behaviour is
/// unchanged.
pub fn should_install_unified_search(name: &str) -> bool {
    name.starts_with("srch-")
        || name.starts_with("app-")
        || matches!(
            name,
            "core-14" | "core-15" | "core-18" | "core-19" | "core-24"
        )
}

/// A running lab instance plus the app-side handles it needs.
#[derive(Debug)]
pub struct LabRuntime {
    instance: Arc<LabInstance>,
    app_state: Arc<LabAppState>,
    freshness: Arc<crate::capture::Freshness>,
}

impl LabRuntime {
    /// Starts lab mode when the process was launched with `--lab`/`ZUG_LAB`.
    ///
    /// `Ok(None)` means "normal launcher run"; an invalid `--lab` argument is an
    /// error, never a silent fall back to the hotkey-owning app.
    pub fn detect() -> Result<Option<Self>, LabError> {
        let config = match LabConfig::from_args(std::env::args())? {
            Some(config) => Some(config),
            None => LabConfig::from_env()?,
        };
        match config {
            Some(config) => Self::start(config).map(Some),
            None => Ok(None),
        }
    }

    /// Starts an instance for `config`.
    pub fn start(config: LabConfig) -> Result<Self, LabError> {
        // LAB-08: latch the process-start instant before any window work so
        // cold start (process start -> ready) is measurable at `ready`.
        perf::start_probe();
        let instance = LabInstance::start(config)?;
        crate::app_icons::set_lab_name(&instance.config().name);
        // The instance name is known from the `--lab` arg alone (the
        // harness sets no `ZUG_LAB` env), so pin it here: every
        // `ConfigPaths::from_env` in this process — including the
        // Settings window and the window-mode config — then resolves
        // into this instance's isolated lab dir instead of the real
        // user config. Lab isolation (AGENTS.md §2.3) depends on it.
        std::env::set_var("ZUG_LAB", instance.config().name.clone());
        let tokens = Tokens::get();
        // W1: the binary embeds Archivo / Newsreader / JetBrains Mono
        // (`assets/fonts/`) and registers them before the window opens, so the
        // lab renders the repo's own faces, never an installed look-alike.
        instance.set_font(
            LabFontPolicy::pinned(
                tokens.type_.family.clone(),
                tokens.type_.family_fallback.clone(),
            )
            .with_bundled(true),
        )?;
        instance.log().info(
            "layout",
            &[
                (
                    "logical",
                    format!(
                        "{}x{}",
                        tokens.layout.window_width, tokens.layout.window_height
                    ),
                ),
                ("scale", "1.00".to_owned()),
                ("source", "design-tokens.toml".to_owned()),
            ],
        );
        // LAB-02: the `zugctl` automation pipe. Started before the window so
        // the pipe is already listening when `status.json` reports `ready`
        // and `cargo xtask lab` can drive it immediately. The state is
        // shared (Arc) so the GPUI view and the pipe read the same model.
        let app_state = Arc::new(LabAppState::new());
        // SRCH-01: the unified catalog replaces fixture ranking only for
        // the search-family lab instances, so the legacy fixture
        // scenarios (`lab-05-smoke` expects `row_count = 1` for `hdr`)
        // keep exact parity until they are migrated. The real window
        // renders the unified catalog directly (no lab state needed).
        if should_install_unified_search(&instance.config().name) {
            app_state.set_search_evaluator(crate::search::evaluator());
            instance.log().info(
                "search",
                &[
                    ("evaluator", "zug-search".to_owned()),
                    (
                        "catalog",
                        format!("{} items", crate::search::catalog_arc().len()),
                    ),
                ],
            );
        }
        let instance = Arc::new(instance);
        // LAB-03 freshness: the shot path and this watcher share one
        // `Freshness` so a capture can never answer with the frame of a
        // previous UI state (see `crate::capture::Freshness`).
        let freshness = Arc::new(crate::capture::Freshness::new(app_state.clone()));
        crate::capture::install_hook(&instance, freshness.clone());
        let _pipe_thread = spawn_pipe_server(instance.clone(), app_state.clone());
        instance
            .log()
            .info("pipe", &[("name", instance.config().pipe_name.clone())]);
        Ok(Self {
            instance,
            app_state,
            freshness,
        })
    }

    /// The underlying instance (paths, log, clock).
    pub fn instance(&self) -> &Arc<LabInstance> {
        &self.instance
    }

    /// The automation state the pipe and the view share (LAB-02).
    pub fn app_state(&self) -> &Arc<LabAppState> {
        &self.app_state
    }

    /// Window options for lab mode.
    ///
    /// Same token geometry as the real launcher, but created *hidden*
    /// (`show: false`): GPUI's show path activates the window, and lab mode has
    /// to apply `WS_EX_NOACTIVATE` before anything can become visible.
    pub fn window_options(cx: &App) -> WindowOptions {
        WindowOptions {
            show: false,
            focus: false,
            ..window_options(cx)
        }
    }

    /// Creates the lab window, applies the no-activate guarantees and publishes
    /// `status.json`.
    ///
    /// Returns `false` when the window could not be created (the instance keeps
    /// running; `status.json` stays `starting`).
    pub fn open_window(&self, cx: &mut App) -> bool {
        // Read before the window exists so `status.json` can prove that the
        // user's foreground window never changed.
        let foreground_before = zug_platform::foreground_window();
        let options = Self::window_options(cx);
        // `show: false` skips GPUI's own placement call, so lab mode applies the
        // token bounds itself (without activation) once the window exists.
        let desired = options
            .window_bounds
            .as_ref()
            .map(|bounds| bounds.get_bounds());
        let view_state = self.app_state.clone();
        let handle = match cx.open_window(options, move |_, cx| {
            cx.new(|_| LauncherView::with_app_state(view_state))
        }) {
            Ok(handle) => handle,
            Err(err) => {
                self.instance
                    .log()
                    .error("open_window", &[("error", format!("{err:#}"))]);
                return false;
            }
        };

        // Defer placement + attach to the first UI-thread task (`cx.spawn`):
        // `Application::run` holds `&mut App`, so any synchronous `SetWindowPos`
        // inside `run()` causes GPUI's `on_resize` `AsyncApp::update` to fail
        // re-borrowing `App`, leaving `viewport_size` at `CW_USEDEFAULT`.
        // After attaching, the same task polls the state version and
        // refreshes the window on mutation, so pipe-driven typing and
        // keys repaint live (the view only re-snapshots on change).
        let instance = self.instance.clone();
        let watcher_state = self.app_state.clone();
        let watcher_freshness = self.freshness.clone();
        cx.spawn(move |cx: &mut gpui::AsyncApp| {
            let mut cx = cx.clone();
            async move {
                if let Some(bounds) = desired {
                    let scale = handle
                        .update(&mut cx, |_view, window, _cx| window.scale_factor())
                        .unwrap_or(1.0);
                    place_lab_window(bounds, scale);
                }
                let attached = handle
                    .update(&mut cx, move |_view, window, _cx| {
                        attach_lab_window(&instance, window, foreground_before, None);
                    })
                    .is_ok();
                if !attached {
                    eprintln!("zug: attach_window failed in deferred spawn");
                }
                let mut last_version = watcher_state.version();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
                    let version = watcher_state.version();
                    if version != last_version {
                        last_version = version;
                        // Mark the capture generation before the repaint: the
                        // frame this refresh presents is then guaranteed to
                        // be new enough for a `shot` requested after the
                        // state change, so it can never return the previous
                        // UI state with ok: true.
                        watcher_freshness.sync();
                        let refreshed = handle
                            .update(&mut cx, |_view, window, _cx| {
                                window.refresh();
                            })
                            .is_ok();
                        if !refreshed {
                            eprintln!("zug: window refresh failed (window gone)");
                            break;
                        }
                    }
                }
            }
        })
        .detach();

        LabInstance::spawn_quit_watcher(self.instance.clone());
        true
    }

    /// Ends the instance: final status write and transcript footer.
    pub fn finish(&self) {
        self.instance.finish();
    }
}

/// Applies `WS_EX_NOACTIVATE` and sizes the lab window before `Window` is
/// borrowed by `handle.update`, so GPUI's synchronous `WM_SIZE` -> `bounds_changed`
/// updates `viewport_size` and `content_mask`.
fn place_lab_window(bounds: Bounds<Pixels>, scale: f32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let hwnds = zug_platform::process_windows(std::process::id());
    let mut main = None;
    for hwnd in &hwnds {
        let _ = zug_platform::apply_no_activate(*hwnd);
        if main.is_none()
            && zug_platform::window_title(*hwnd).as_deref() == Some(crate::WINDOW_TITLE)
        {
            main = Some(*hwnd);
        }
    }
    let Some(hwnd) = main.or_else(|| hwnds.first().copied()) else {
        return;
    };
    let (x, y, width, height) = (
        (f32::from(bounds.origin.x) * scale).round() as i32,
        (f32::from(bounds.origin.y) * scale).round() as i32,
        (f32::from(bounds.size.width) * scale).round() as i32,
        (f32::from(bounds.size.height) * scale).round() as i32,
    );
    zug_platform::place_no_activate(hwnd, x, y, width, height);
    let (mut outer_w, mut outer_h) = (width, height);
    let (mut outer_x, mut outer_y) = (x, y);
    if let Some((frame_width, frame_height)) = zug_platform::frame_delta(hwnd) {
        if frame_width != 0 || frame_height != 0 {
            outer_x = x - frame_width / 2;
            outer_y = y - frame_height / 2;
            outer_w = width + frame_width;
            outer_h = height + frame_height;
            zug_platform::place_no_activate(hwnd, outer_x, outer_y, outer_w, outer_h);
        }
    }
    for _ in 0..2 {
        if let Some((cw, ch)) = zug_platform::client_rect(hwnd) {
            let dx = width - cw;
            let dy = height - ch;
            if dx.abs() <= 1 && dy.abs() <= 1 {
                break;
            }
            outer_w += dx;
            outer_h += dy;
            zug_platform::place_no_activate(hwnd, outer_x, outer_y, outer_w, outer_h);
        } else {
            break;
        }
    }
}

/// Applies the lab window guarantees and records the result.
///
/// Order matters: `WS_EX_NOACTIVATE` first, then `ShowWindow(SW_SHOWNOACTIVATE)`
/// and `SetWindowPos(SW_NOACTIVATE | SWP_SHOWWINDOW)`. Nothing here can move the
/// foreground window away from the user.
pub fn attach_lab_window(
    instance: &Arc<LabInstance>,
    window: &mut Window,
    foreground_before: Option<isize>,
    desired: Option<Bounds<Pixels>>,
) {
    let scale = window.scale_factor();
    // Logical `(x, y, width, height)` requested by the token geometry.
    let requested = desired.map(|bounds| {
        (
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        )
    });
    instance.log().info(
        "window_create",
        &[
            (
                "requested",
                requested
                    .map(|(_, _, width, height)| format!("{width}x{height}"))
                    .unwrap_or_else(|| "unset".to_owned()),
            ),
            ("scale", format!("{scale:.2}")),
        ],
    );

    // Every top-level window of this process stops being a focus candidate.
    let hwnds = zug_platform::process_windows(std::process::id());
    let mut main = None;
    for hwnd in &hwnds {
        let outcome = zug_platform::apply_no_activate(*hwnd);
        if main.is_none()
            && zug_platform::window_title(*hwnd).as_deref() == Some(crate::WINDOW_TITLE)
        {
            main = Some((*hwnd, outcome));
        }
    }
    // Fall back to the first window when no title matched (caption-less window).
    let main = main.or_else(|| {
        hwnds
            .first()
            .map(|hwnd| (*hwnd, zug_platform::apply_no_activate(*hwnd)))
    });

    if let Some((hwnd, _)) = main {
        crate::capture::set_window_handle(hwnd);
    }

    let scale = window.scale_factor();
    if let (Some((hwnd, _)), Some((x, y, width, height))) = (main, requested) {
        let (left, top) = ((x * scale).round() as i32, (y * scale).round() as i32);
        let (client_width, client_height) = (
            (width * scale).round() as i32,
            (height * scale).round() as i32,
        );
        // First place at the token geometry, then grow by the native frame:
        // GPUI renders the *client* area, so 750x474 must be the client size,
        // exactly like the real launcher.
        zug_platform::place_no_activate(hwnd, left, top, client_width, client_height);
        let (mut outer_w, mut outer_h) = (client_width, client_height);
        if let Some((frame_width, frame_height)) = zug_platform::frame_delta(hwnd) {
            outer_w += frame_width;
            outer_h += frame_height;
            zug_platform::place_no_activate(
                hwnd,
                left - frame_width / 2,
                top - frame_height / 2,
                outer_w,
                outer_h,
            );
        }
        // Bounded residual pass so mixed-DPI monitors converge to exact client_width/height.
        for _ in 0..2 {
            if let Some((cw, ch)) = zug_platform::client_rect(hwnd) {
                let dx = client_width - cw;
                let dy = client_height - ch;
                if dx.abs() <= 1 && dy.abs() <= 1 {
                    break;
                }
                outer_w += dx;
                outer_h += dy;
                zug_platform::place_no_activate(hwnd, left, top, outer_w, outer_h);
            } else {
                break;
            }
        }
    }

    // What GPUI itself believes after the placement calls: if the WM_SIZE from
    // `SetWindowPos` reached the view layer, this matches the measured size.
    let gpui_bounds = window.bounds();
    instance.log().info(
        "gpui_bounds",
        &[
            (
                "logical",
                format!(
                    "{}x{}",
                    f32::from(gpui_bounds.size.width),
                    f32::from(gpui_bounds.size.height)
                ),
            ),
            (
                "origin",
                format!(
                    "{},{}",
                    f32::from(gpui_bounds.origin.x),
                    f32::from(gpui_bounds.origin.y)
                ),
            ),
        ],
    );

    // Measured truth: the client area in physical pixels, back in logical px.
    let measured = main
        .and_then(|(hwnd, _)| zug_platform::client_rect(hwnd))
        .map(|(width, height)| (width as f32 / scale, height as f32 / scale))
        .filter(|(width, height)| *width > 0.0 && *height > 0.0)
        .unwrap_or_else(|| {
            let bounds = window.bounds();
            (f32::from(bounds.size.width), f32::from(bounds.size.height))
        });

    let report = match main {
        Some((hwnd, outcome)) => WindowReport {
            hwnd: format!("0x{hwnd:X}"),
            logical_width: measured.0,
            logical_height: measured.1,
            scale,
            no_activate: outcome.is_no_activate()
                || outcome.ex_style & WS_EX_NOACTIVATE == WS_EX_NOACTIVATE,
            ex_style: outcome.ex_style as u64,
            visible: zug_platform::is_visible(hwnd),
            rect: zug_platform::window_rect(hwnd)
                .map(|rect| (rect.left, rect.top, rect.width, rect.height)),
        },
        None => {
            // Headless `TestAppContext` windows have no `HWND`, so there is
            // nothing to style. The real guarantee is asserted on a real window
            // by `cargo xtask lab --selftest`.
            instance.log().warn(
                "window_create",
                &[(
                    "note",
                    "headless: this process owns no top-level window".to_owned(),
                )],
            );
            WindowReport {
                hwnd: "headless".to_owned(),
                logical_width: measured.0,
                logical_height: measured.1,
                scale,
                no_activate: false,
                ex_style: 0,
                visible: false,
                rect: None,
            }
        }
    };

    let foreground_after = zug_platform::foreground_window();
    let mut preserved = foreground_before == foreground_after;
    if !preserved {
        // Last resort: give focus back to whatever the user was using. Lab
        // windows are never foreground candidates, so this only runs when the
        // initial show raced the user switching windows.
        if let Some(previous) = foreground_before {
            preserved = zug_platform::restore_foreground(previous);
        }
        instance.log().warn(
            "focus",
            &[
                ("foreground_before", format!("{foreground_before:?}")),
                ("foreground_after", format!("{foreground_after:?}")),
                ("restored", preserved.to_string()),
            ],
        );
    }

    if let Err(err) = instance.window_ready(report, preserved) {
        instance
            .log()
            .error("status", &[("error", err.message().to_owned())]);
    }

    // LAB-08: cold start ends here — the window is up, so process start ->
    // now is the `cold_start_ms` the perf snapshot grades.
    perf::record_cold_start();
    instance.log().info(
        "perf",
        &[("cold_start_ms", perf::cold_start_ms().to_string())],
    );

    // LAB-08: the frame clock starts with the window, so the first
    // interval measures first-present latency rather than process start.
    perf::prime_frame_clock();

    // One deterministic clock step: lab animations never read wall time.
    instance.clock().advance_frame();
    if let Err(err) = instance.touch() {
        instance
            .log()
            .error("status", &[("error", err.message().to_owned())]);
    }

    // Proof that the render loop ran and presented a frame: `xtask` waits for
    // this line before it trusts the window (LAB-03 replaces it with a capture).
    let frame_instance = instance.clone();
    window.on_next_frame(move |_window, _cx| {
        perf::record_frame_present();
        frame_instance.log().info(
            "first_frame",
            &[("note", "GPUI presented the lab window".to_owned())],
        );
        if let Err(err) = frame_instance.touch() {
            frame_instance
                .log()
                .error("status", &[("error", err.message().to_owned())]);
        }
    });
    // LAB-08: keep recording inter-frame intervals after the first frame.
    // Unlike the `first_frame` callback above this never logs or touches
    // `status.json`, so a 60 Hz vsync cannot spam the transcript.
    arm_frame_probe(window);
    crate::capture::mark_dirty();
    window.refresh();
}

/// Re-arms an `on_next_frame` probe that records each interval and re-queues
/// itself for the next frame, without logging or status writes.
fn arm_frame_probe(window: &mut Window) {
    window.on_next_frame(move |window, _cx| {
        perf::record_frame_present();
        window.refresh();
        arm_frame_probe(window);
    });
}

/// The shell's root fill, used while the search UI is being built (SRCH-*).
///
/// Kept here so lab mode and the real app render the exact same root view.
pub fn root_view(window: &Window) -> impl IntoElement {
    let tokens = Tokens::get();
    div()
        .w(window.bounds().size.width)
        .h(window.bounds().size.height)
        .bg(gpui_color(tokens.color.window_tint))
        .border_1()
        .border_color(gpui_color(tokens.color.glass_border))
}

#[cfg(test)]
pub(crate) fn lab_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn scratch(name: &str) -> LabConfig {
        let root = std::env::temp_dir().join(format!("zug-app-lab-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&root).expect("scratch root");
        LabConfig::with_data_dir(name, root.join("ZugLab").join(name)).expect("valid name")
    }

    fn read_status(config: &LabConfig) -> serde_json::Value {
        let raw = std::fs::read_to_string(config.status_path()).expect("status.json exists");
        serde_json::from_str(&raw).expect("status.json parses")
    }

    #[test]
    fn lab_window_options_are_hidden_but_keep_the_token_geometry() {
        let cx = TestAppContext::single();
        let normal = cx.update(|cx| window_options(cx));
        let lab = cx.update(|cx| LabRuntime::window_options(cx));

        assert!(normal.show);
        assert!(!lab.show, "lab windows must be created hidden");
        assert!(!lab.focus, "lab windows must never ask for focus");
        assert_eq!(lab.window_bounds, normal.window_bounds);
        assert!(!lab.is_resizable);
    }

    #[test]
    fn start_pins_the_token_font_and_scale() {
        let _guard = lab_test_guard();
        let config = scratch("font");
        let runtime = LabRuntime::start(config.clone()).expect("lab starts");
        let status = read_status(&config);

        assert_eq!(status["scale"], 1.0);
        assert_eq!(status["font"]["family"], Tokens::get().type_.family);
        assert_eq!(
            status["font"]["fallback"],
            Tokens::get().type_.family_fallback
        );
        assert_eq!(status["clock"]["fake"], true);

        let log = std::fs::read_to_string(config.log_path()).expect("log");
        assert!(log.contains("source=design-tokens.toml"), "{log}");
        runtime.finish();
    }

    #[test]
    fn attach_records_a_window_report_and_ready_state() {
        let _guard = lab_test_guard();
        let config = scratch("attach");
        let runtime = LabRuntime::start(config.clone()).expect("lab starts");

        let mut cx = TestAppContext::single();
        let opened = cx.update(|cx| {
            let options = LabRuntime::window_options(cx);
            cx.open_window(options, |_, cx| cx.new(|_| LauncherView::new()))
        });
        let handle = opened.expect("headless window");
        let instance = runtime.instance().clone();
        handle
            .update(&mut cx, move |_view, window, _cx| {
                attach_lab_window(&instance, window, None, None);
            })
            .expect("window updated");

        let status = read_status(&config);
        assert_eq!(status["state"], "ready");
        assert_eq!(status["window"]["logical_width"], 750.0);
        assert_eq!(status["window"]["logical_height"], 474.0);
        // Headless test windows are not real HWNDs; the `WS_EX_NOACTIVATE`
        // guarantee is proven on a real window by `cargo xtask lab --selftest`.
        assert!(status["window"]["hwnd"].is_string());

        runtime.finish();
    }
}
