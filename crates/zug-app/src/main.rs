//! `zug.exe` — the Zug Launcher binary.
//!
//! Two launch modes:
//!
//! * normal — one fixed-size glass window, focused, ready for the Alt+Space
//!   hotkey that CORE-01 adds;
//! * **lab** (`zug.exe --lab <name>`, AGENTS.md §4) — an isolated instance that
//!   owns `%LOCALAPPDATA%\ZugLab\<name>`, runs dry-run, owns no hotkey and no
//!   keyboard hook, and never takes focus. See [`zug_app::lab`].

use std::process::ExitCode;
use std::sync::Arc;

use gpui::{App, AppContext, Application};
use zug_app::{lab::LabRuntime, window_options, LauncherView};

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

        cx.open_window(window_options(cx), |_, cx| cx.new(|_| LauncherView::new()))
            .expect("failed to open the Zug launcher window");
        cx.activate(true);
    });

    if let Some(lab) = lab.as_ref() {
        lab.finish();
    }
    ExitCode::SUCCESS
}
