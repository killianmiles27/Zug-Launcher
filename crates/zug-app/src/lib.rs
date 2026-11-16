//! `zug-app` — the `zug.exe` launcher shell.
//!
//! **Bootstrap:** one empty, fixed-size glass window whose geometry and colours
//! come from [`zug_ui::Tokens`]. The search bar, result list and footer arrive
//! with CORE-*/SRCH-* features. `hotkey` exposes the Alt+Space registration
//! API but installs nothing on its own: lab mode never installs a hotkey or
//! hook, so running `zug` during development cannot fight the user's real
//! launcher (AGENTS.md §2.2).

pub mod capture;
pub mod deeplink;
pub mod focus;
pub mod glass;
pub mod hotkey;
pub mod lab;
pub mod placement;
pub mod restore_focus;
pub mod window_lifecycle;
pub mod window_mode;

use gpui::{
    px, size, App, Bounds, Context, IntoElement, Render, SharedString, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions,
};
use zug_ui::{Rgba, Tokens};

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
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from(WINDOW_TITLE)),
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
/// It is intentionally empty for now: every colour and size below comes from
/// [`Tokens`] through [`glass`], so ui-lint can trust it once LAB-* adds the
/// linter. The view paints the CORE-08 glass surface ([`glass::glass_root`])
/// and applies the DWM backdrop once per window ([`glass::try_apply_glass`]):
/// it retries only while no HWND exists yet, and latches once an attempt
/// succeeded or an HWND was present but failed, so DWM/WCA calls never
/// spin on every render frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct LauncherView {
    glass_applied: bool,
    glass_attempted: bool,
}

impl LauncherView {
    pub fn new() -> Self {
        Self {
            glass_applied: false,
            glass_attempted: false,
        }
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
}

impl Render for LauncherView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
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
        glass::glass_root()
    }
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
        assert_eq!(view.background(), glass::window_tint());
        assert_eq!(view.border(), glass::glass_border());
        assert_eq!(view.radius(), glass::window_radius());
        // The hairline is token-derived: spacing[0] / lint.grid.
        assert_eq!(
            glass::hairline_thickness(),
            Tokens::get().layout.spacing[0] / Tokens::get().lint.grid
        );
    }
}
