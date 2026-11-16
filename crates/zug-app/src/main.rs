//! `zug.exe` — the Zug Launcher binary.
//!
//! Bootstrap shell only: create the window and hand control to GPUI. There is
//! deliberately no hotkey registration, no keyboard hook and no COM/Win32 code
//! here yet; CORE-01 adds the Alt+Space hotkey behind lab-mode guards.

use gpui::{App, AppContext, Application};
use zug_app::{window_options, LauncherView};

fn main() {
    Application::new().run(|cx: &mut App| {
        cx.open_window(window_options(cx), |_, cx| cx.new(|_| LauncherView::new()))
            .expect("failed to open the Zug launcher window");
        cx.activate(true);
    });
}
