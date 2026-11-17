//! `zug.exe` — the Zug Launcher binary.
//!
//! Two launch modes:
//!
//! * normal — one pre-warmed hidden glass window (CORE-03): created hidden at
//!   boot and painted once, then shown synchronously on the Alt+Space hotkey
//!   (CORE-01) and hidden again on the next trigger, never destroyed;
//! * **lab** (`zug.exe --lab <name>`, AGENTS.md §4) — an isolated instance that
//!   owns `%LOCALAPPDATA%\ZugLab\<name>`, runs dry-run, owns no hotkey and no
//!   keyboard hook, and never takes focus. See [`zug_app::lab`].

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{px, size, App, AppContext, Application, AsyncApp};
use zug_app::{
    assets::ZugAssets,
    desktop_catalog::DesktopCatalog,
    desktop_exec::DesktopExecContext,
    desktop_hooks::DesktopHooks,
    game_mode,
    hotkey::{AppHotkey, HotkeyStatus},
    lab::LabRuntime,
    placement,
    restore_focus::PreviousFocusTracker,
    taskbar, tray, update, window_lifecycle, LauncherView,
};
use zug_lab::LabAppState;

/// Places the pre-warmed popup on the cursor screen at token size.
///
/// Why this exists (DESK-03): with `show: false`, GPUI defers
/// `SetWindowPlacement`, so raw `ShowWindow(SW_SHOW)` left the window
/// at `CW_USEDEFAULT` — the giant 1536×864 OS window with the native
/// titlebar. Placing + resizing immediately after `open_window` and
/// right before every show pins the exact 750×474 floating popup.
fn place_and_resize(hwnd: isize, handle: &gpui::WindowHandle<LauncherView>, cx: &mut App) {
    let _ = placement::place_on_target(hwnd, zug_platform::monitor::MonitorTarget::Cursor);
    let layout = &zug_ui::Tokens::get().layout;
    let target = size(px(layout.window_width), px(layout.window_height));
    let _ = handle.update(cx, |_, window, _| {
        window.resize(target);
    });
}

fn main() -> ExitCode {
    let lab = match LabRuntime::detect() {
        Ok(lab) => lab.map(Arc::new),
        Err(err) => {
            eprintln!("zug: {err}");
            return ExitCode::from(2);
        }
    };

    // CORE-19: crash-at-start marker must bracket startup before GPUI/window creation.
    let rollback_guard = if lab.is_none() {
        let guard = update::RollbackGuard::with_default_path();
        if guard.begin_startup() {
            eprintln!("zug: previous start crashed at start; update rollback check wanted");
        }
        Some(guard)
    } else {
        None
    };

    let runner = lab.clone();
    Application::new()
        .with_assets(ZugAssets)
        .run(move |cx: &mut App| {
            if let Some(lab) = runner.as_ref() {
                if !lab.open_window(cx) {
                    eprintln!(
                        "zug: lab instance {} could not open its window",
                        lab.instance().config().name
                    );
                    std::process::exit(1);
                }
                // No `cx.activate(true)`: a lab window must never take focus.
                return;
            }

            // DESK-02: live desktop backend. The catalog is built once,
            // the shared state ranks through it, and the executor rows are
            // dispatched from the view. Lab mode returned above, so none of
            // this ever runs in lab.
            let show_requested = std::env::args().any(|arg| arg == "--show");
            let catalog = Arc::new(DesktopCatalog::build());
            let desktop_state = Arc::new(LabAppState::new());
            desktop_state.set_search_evaluator(DesktopCatalog::evaluator(Arc::clone(&catalog)));
            let exec_ctx = Arc::new(Mutex::new(DesktopExecContext::new(Arc::clone(&catalog))));
            // DESK-04B: live desktop hooks (clipboard capture, Start
            // Menu / Win+V / Hyper / snippets, command hotkeys).
            // Non-lab only — lab returned above, so none of this
            // installs while testing (AGENTS.md §2.2).
            let desktop_hooks = Arc::new(Mutex::new(DesktopHooks::start()));
            if let Ok(mut guard) = exec_ctx.lock() {
                guard.desktop_hooks = Some(Arc::clone(&desktop_hooks));
            }
            let hide_requested = Arc::new(AtomicBool::new(false));
            let quit_requested = Arc::new(AtomicBool::new(false));

            // CORE-03: pre-warmed hidden window. `open_window` with
            // `show: false` allocates the swapchain and paints the first frame
            // during creation — the frame is ready, the OS window never appears —
            // and `warm_up()` parks it hidden for the first hotkey show. The
            // window is never activated at boot: showing happens on the hotkey
            // trigger via `PreWarmWindow::toggle`, which performs the synchronous
            // `ShowWindow` + `SetForegroundWindow` + `DwmFlush` sequence.
            // Lab mode returns before this branch, so no hotkey or hook is ever
            // installed while testing (AGENTS.md §2.2).
            let handle = cx
                .open_window(window_lifecycle::prewarm_window_options(cx), {
                    let desktop_state = Arc::clone(&desktop_state);
                    let exec_ctx = Arc::clone(&exec_ctx);
                    let hide_requested = Arc::clone(&hide_requested);
                    let quit_requested = Arc::clone(&quit_requested);
                    move |_, cx| {
                        cx.new(move |cx| {
                            LauncherView::desktop(
                                desktop_state,
                                exec_ctx,
                                hide_requested,
                                quit_requested,
                                cx,
                            )
                        })
                    }
                })
                .expect("failed to open the pre-warmed Zug launcher window");
            let hwnd = window_lifecycle::discover_main_hwnd().unwrap_or(0);
            // DESK-04B: register the launcher window for clipboard
            // updates (CLIP-01) once the HWND is known.
            if let Ok(hooks) = desktop_hooks.lock() {
                hooks.set_clipboard_window(hwnd);
            }
            // DESK-03: pin the 750x474 popup (see `place_and_resize` note).
            place_and_resize(hwnd, &handle, cx);
            let hotkey = AppHotkey::try_install();
            // CORE-15: foreground game detection. The WinEvent hook is installed
            // here (non-lab only) and polled on foreground-change events in the
            // loop below; the monitor itself is dry-run gated, so even a caller
            // mistake in lab could not install it.
            let mut game_monitor =
                game_mode::ForegroundGameMonitor::new(game_mode::GameModeStateMachine::default());
            game_monitor.install_foreground_hook();
            game_monitor.poll();
            // CORE-14: auto-show the taskbar while the launcher is open
            // (Raycast parity). Non-lab only — lab returns before this branch
            // and the controller's queries are dry-run-aware regardless.
            let mut taskbar_controller = taskbar::TaskbarController::new(true);
            let mut warm = window_lifecycle::PreWarmWindow::new(hwnd);
            let mut previous_focus = PreviousFocusTracker::new(hwnd);
            // GPUI already drew one frame inside `open_window`, so the swapchain
            // is warm before the window is parked hidden.
            warm.mark_painted();
            let _ = warm.warm_up();
            // Tray icon (CORE-13): dry-run safe — lab never reaches this
            // branch and live runs use the platform wrapper.
            let _ = tray::show_tray_icon(hwnd, 0);
            // Hotkey status: Conflict/Failed must not strand the user
            // without a window, so they force an immediate show below.
            let hotkey_conflict: Option<String> = match hotkey.status() {
                HotkeyStatus::Conflict(detail) => Some(format!(
                    "zug: Alt+Space conflict ({detail}) — showing launcher"
                )),
                HotkeyStatus::Failed(msg) => {
                    Some(format!("zug: Alt+Space failed ({msg}) — showing launcher"))
                }
                _ => None,
            };
            if let Some(message) = &hotkey_conflict {
                eprintln!("{message}");
            }
            let show_immediately = show_requested || hotkey_conflict.is_some();
            if show_immediately {
                previous_focus.capture_before_show();
                if let Ok(mut guard) = exec_ctx.lock() {
                    guard.target_hwnd = previous_focus.previous();
                }
                desktop_state.open();
                place_and_resize(hwnd, &handle, cx);
                let _ = warm.toggle();
                let _ = taskbar_controller.on_launcher_open();
                let _ = handle.update(cx, |view, window, cx| {
                    view.focus_desktop(window);
                    cx.notify();
                });
            } else {
                eprintln!("zug: ready (Alt+Space to toggle)");
            }
            // Kept alive by the App registry; held here across the poll loop so
            // the handle outlives every toggle.
            if let Some(guard) = rollback_guard.as_ref() {
                guard.mark_healthy();
            }
            cx.spawn(move |cx: &mut AsyncApp| {
                // Clone the async context so the future owns it ('static).
                // `mut` is needed for `handle.update(&mut cx, …)` focus calls.
                let mut cx = cx.clone();
                async move {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(5))
                            .await;
                        if game_monitor.take_foreground_event() {
                            game_monitor.poll();
                        }
                        if quit_requested.swap(false, Ordering::Relaxed) {
                            let _ = tray::hide_tray_icon(hwnd, tray::TRAY_UID);
                            let _ = cx.update(|cx| cx.quit());
                            break;
                        }
                        // Esc / Enter set `hide_requested` in the view;
                        // hide + restore focus here so the Win32 hide stays
                        // on the poll thread. Guarded to visible so a stale
                        // flag can never re-show the window via `toggle`.
                        if hide_requested.swap(false, Ordering::Relaxed)
                            && warm.state().is_visible()
                        {
                            let _ = warm.toggle();
                            let _ = previous_focus.restore_on_hide();
                            let _ = taskbar_controller.on_launcher_close();
                        }
                        let manual_paused = exec_ctx
                            .lock()
                            .map(|guard| guard.game_mode_paused)
                            .unwrap_or(false);
                        if hotkey.try_recv().is_some()
                            && !manual_paused
                            && !game_monitor.should_pause_hotkey(true)
                        {
                            if !warm.state().is_visible() {
                                previous_focus.capture_before_show();
                                if let Ok(mut guard) = exec_ctx.lock() {
                                    guard.target_hwnd = previous_focus.previous();
                                }
                                desktop_state.open();
                                // DESK-03: re-pin before every show (see note).
                                let _ = placement::place_on_target(
                                    hwnd,
                                    zug_platform::monitor::MonitorTarget::Cursor,
                                );
                                let layout = &zug_ui::Tokens::get().layout;
                                let target =
                                    size(px(layout.window_width), px(layout.window_height));
                                let _ = handle.update(&mut cx, |_, window, _| {
                                    window.resize(target);
                                });
                                let _ = warm.toggle();
                                let _ = taskbar_controller.on_launcher_open();
                                let _ = handle.update(&mut cx, |view, window, cx| {
                                    view.focus_desktop(window);
                                    cx.notify();
                                });
                            } else {
                                desktop_state.close();
                                let _ = warm.toggle();
                                let _ = previous_focus.restore_on_hide();
                                let _ = taskbar_controller.on_launcher_close();
                            }
                        }
                        // DESK-04B: desktop hook triggers. A bare-Win
                        // tap toggles Zug (Start Menu replacement);
                        // Win+V opens Zug directly to Clipboard
                        // History; a per-command hotkey opens Zug on
                        // its command's sub-view when it has one.
                        // All three are no-ops unless the matching
                        // hook is live (never in lab: lab returned
                        // before this branch).
                        let start_menu_tap = desktop_hooks
                            .lock()
                            .map(|hooks| hooks.poll_start_menu_tap())
                            .unwrap_or(false);
                        if start_menu_tap {
                            if warm.state().is_visible() {
                                desktop_state.close();
                                let _ = warm.toggle();
                                let _ = previous_focus.restore_on_hide();
                                let _ = taskbar_controller.on_launcher_close();
                            } else {
                                previous_focus.capture_before_show();
                                if let Ok(mut guard) = exec_ctx.lock() {
                                    guard.target_hwnd = previous_focus.previous();
                                }
                                desktop_state.open();
                                let _ = placement::place_on_target(
                                    hwnd,
                                    zug_platform::monitor::MonitorTarget::Cursor,
                                );
                                let layout = &zug_ui::Tokens::get().layout;
                                let target =
                                    size(px(layout.window_width), px(layout.window_height));
                                let _ = handle.update(&mut cx, |_, window, _| {
                                    window.resize(target);
                                });
                                let _ = warm.toggle();
                                let _ = taskbar_controller.on_launcher_open();
                                let _ = handle.update(&mut cx, |view, window, cx| {
                                    view.enter_root();
                                    view.focus_desktop(window);
                                    cx.notify();
                                });
                            }
                        }
                        let winv_triggered = desktop_hooks
                            .lock()
                            .map(|hooks| hooks.poll_winv())
                            .unwrap_or(false);
                        if winv_triggered {
                            if !warm.state().is_visible() {
                                previous_focus.capture_before_show();
                                if let Ok(mut guard) = exec_ctx.lock() {
                                    guard.target_hwnd = previous_focus.previous();
                                }
                                desktop_state.open();
                                let _ = placement::place_on_target(
                                    hwnd,
                                    zug_platform::monitor::MonitorTarget::Cursor,
                                );
                                let layout = &zug_ui::Tokens::get().layout;
                                let target =
                                    size(px(layout.window_width), px(layout.window_height));
                                let _ = handle.update(&mut cx, |_, window, _| {
                                    window.resize(target);
                                });
                                let _ = warm.toggle();
                                let _ = taskbar_controller.on_launcher_open();
                            }
                            let _ = handle.update(&mut cx, |view, window, cx| {
                                view.open_clipboard_history();
                                view.focus_desktop(window);
                                cx.notify();
                            });
                        }
                        let command_hotkey = desktop_hooks
                            .lock()
                            .map(|hooks| hooks.poll_command_hotkey())
                            .ok()
                            .flatten();
                        if let Some(command_id) = command_hotkey {
                            if !warm.state().is_visible() {
                                previous_focus.capture_before_show();
                                if let Ok(mut guard) = exec_ctx.lock() {
                                    guard.target_hwnd = previous_focus.previous();
                                }
                                desktop_state.open();
                                let _ = placement::place_on_target(
                                    hwnd,
                                    zug_platform::monitor::MonitorTarget::Cursor,
                                );
                                let layout = &zug_ui::Tokens::get().layout;
                                let target =
                                    size(px(layout.window_width), px(layout.window_height));
                                let _ = handle.update(&mut cx, |_, window, _| {
                                    window.resize(target);
                                });
                                let _ = warm.toggle();
                                let _ = taskbar_controller.on_launcher_open();
                            }
                            let _ = handle.update(&mut cx, |view, window, cx| {
                                match command_id.as_str() {
                                    "clipboard-history" => view.open_clipboard_history(),
                                    "search-files" => view.open_file_search(""),
                                    _ => view.enter_root(),
                                }
                                view.focus_desktop(window);
                                cx.notify();
                            });
                        }
                    }
                }
            })
            .detach();
        });

    if let Some(lab) = lab.as_ref() {
        lab.finish();
    }
    ExitCode::SUCCESS
}
