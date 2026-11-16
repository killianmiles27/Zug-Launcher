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
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext, Application, AsyncApp};
use zug_app::{hotkey::AppHotkey, lab::LabRuntime, taskbar, window_lifecycle, LauncherView};

fn main() -> ExitCode {
    let lab = match LabRuntime::detect() {
        Ok(lab) => lab.map(Arc::new),
        Err(err) => {
            eprintln!("zug: {err}");
            return ExitCode::from(2);
        }
    };

    let runner = lab.clone();
    Application::new().run(move |cx: &mut App| {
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
            .open_window(window_lifecycle::prewarm_window_options(cx), |_, cx| {
                cx.new(|_| LauncherView::new())
            })
            .expect("failed to open the pre-warmed Zug launcher window");
        let hotkey = AppHotkey::try_install();
        // CORE-14: auto-show the taskbar while the launcher is open
        // (Raycast parity). Non-lab only — lab returns before this branch
        // and the controller's queries are dry-run-aware regardless.
        let mut taskbar_controller = taskbar::TaskbarController::new(true);
        let mut warm = window_lifecycle::PreWarmWindow::new(
            window_lifecycle::discover_main_hwnd().unwrap_or(0),
        );
        // GPUI already drew one frame inside `open_window`, so the swapchain
        // is warm before the window is parked hidden.
        warm.mark_painted();
        let _ = warm.warm_up();
        // Kept alive by the App registry; held here across the poll loop so
        // the handle outlives every toggle.
        let _handle = handle;
        cx.spawn(move |cx: &mut AsyncApp| {
            // Clone the async context so the future owns it ('static).
            let cx = cx.clone();
            async move {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(5))
                        .await;
                    if hotkey.try_recv().is_some() {
                        let report = warm.toggle();
                        if report.visible {
                            let _ = taskbar_controller.on_launcher_open();
                        } else {
                            let _ = taskbar_controller.on_launcher_close();
                        }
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
