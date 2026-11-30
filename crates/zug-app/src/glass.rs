//! CORE-08 — flat paper/pine window surface (Birch Paper / Moonlit Pine).
//!
//! DESIGN.md is explicit: **no blur, no bokeh, no fake glass**. The window is
//! one solid canvas (`palette.bg`) inside a clean `1px` `palette.border` with
//! the `radii.modal` corner (10 px). There is no sheen, no noise veil, no
//! gradient rim and no clipped outer `BoxShadow`: every ornament from the old
//! liquid-glass build was removed rather than tuned.
//!
//! Colours come from [`zug_ui::active_palette`] and radii from
//! [`Tokens::get`] at render time, so switching Birch Paper ↔ Moonlit Pine
//! repaints this surface with no branch here.
//!
//! **Two roots.** [`glass_root`] paints the expanded launcher (solid canvas +
//! hairline + modal radius). [`glass_root_compact`] paints nothing at all —
//! the compact card (`ui_root::compact_shell`) is the only visible surface, so
//! compact mode never shows a 474 px tinted rectangle behind a 64 px bar.
//!
//! [`try_apply_glass`] still connects the window to DWM: it finds this
//! process's `Zug` window (the same `process_windows` + title match
//! `lab::attach_lab_window` uses) and calls
//! [`zug_platform::glass::apply_glass`] with the [`glass_config`] derived from
//! the tokens. `LauncherView` calls it once on first render. The opaque
//! canvas covers whatever the OS backdrop does, so no desktop pixels are ever
//! sampled and lab stays deterministic.

use gpui::{div, px, Div, Styled};
use zug_platform::glass as platform_glass;
use zug_ui::{active_palette, ResolvedPalette, Rgba, Tokens};

use crate::{gpui_color, WINDOW_TITLE};

// ── Token accessors (the only way to read a value) ──

/// Expanded-window canvas from the active palette (`palette.bg`).
pub fn window_tint() -> Rgba {
    active_palette().bg
}

/// Outer 1 px hairline from the active palette (`palette.border`).
pub fn glass_border() -> Rgba {
    active_palette().border
}

/// Corner radius from `[radii].modal` (10 px, == `layout.window_radius`).
pub fn window_radius() -> f32 {
    Tokens::get().radii.modal
}

/// Fraction of the window height a rim gradient would fade over.
///
/// Always `0.0`: the paper/pine surface has one crisp hairline, no gradient
/// rim. Kept as a token accessor so a future look change is a token edit.
pub fn rim_fade_fraction() -> f32 {
    Tokens::get().glass.rim_fade_fraction
}

/// Sheen angle in degrees. Always `0.0` (the sheen is removed).
pub fn sheen_angle_deg() -> f32 {
    Tokens::get().glass.sheen_angle_deg
}

/// Banding/grain veil opacity. Always `0.0` (no noise).
pub fn noise_opacity() -> f32 {
    Tokens::get().glass.noise_opacity
}

/// Hairline thickness in logical px: the 1 px canvas border and every
/// hairline separator. Derived from the token grid as
/// `layout.spacing[0] / lint.grid` (4 px / 4 px = 1.0 at 100%) so no bare
/// `1.0` literal remains — if the grid ever changes, the hairline follows.
pub fn hairline_thickness() -> f32 {
    let tokens = Tokens::get();
    tokens
        .layout
        .spacing
        .first()
        .copied()
        .unwrap_or(tokens.lint.grid)
        / tokens.lint.grid
}

/// Whether the one-time specular sweep on open runs. Always `false` in the
/// flat design: there is no specular highlight to sweep.
pub fn rim_sweep_enabled() -> bool {
    false
}

// ── Surface description ──

/// The flat expanded-window surface: solid canvas, `1px` hairline, modal
/// radius. Pure data so tests can pin both themes without moving the
/// process-wide theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSurface {
    /// Solid canvas fill (`palette.bg`, opaque).
    pub bg: Rgba,
    /// `1px` composer rim (`palette.border`).
    pub border: Rgba,
    /// Corner radius (`radii.modal`, 10 px).
    pub radius: f32,
    /// Border width in logical px (1 px, token-derived).
    pub border_width: f32,
}

/// The surface for an explicit palette.
pub fn glass_surface_for(palette: &ResolvedPalette) -> GlassSurface {
    GlassSurface {
        bg: palette.bg,
        border: palette.border,
        radius: window_radius(),
        border_width: hairline_thickness(),
    }
}

/// The surface for the active theme.
pub fn glass_surface() -> GlassSurface {
    glass_surface_for(&active_palette())
}

// ── Root surfaces ──

/// The expanded launcher surface: solid `palette.bg` inside a crisp `1px`
/// `palette.border`, `radii.modal` corners, clipped so nothing paints outside
/// the rounded window. No shadow, no sheen, no rim gradient, no noise layer.
pub fn glass_root() -> Div {
    let surface = glass_surface();
    let tokens = Tokens::get();
    div()
        .relative()
        .size_full()
        .font_family(tokens.type_.family.clone())
        .bg(gpui_color(surface.bg))
        .border(px(surface.border_width))
        .border_color(gpui_color(surface.border))
        .rounded(px(surface.radius))
        .overflow_hidden()
}

/// The compact-mode root: a full-size, fully transparent container.
///
/// Compact mode must paint **only** the compact card
/// ([`crate::ui_root::compact_shell`]); painting the expanded canvas here
/// would leave a 474 px tinted rectangle behind the 64 px bar. The OS window
/// keeps its fixed 750×474 footprint, so this root simply stays empty and the
/// desktop shows through around the card.
pub fn glass_root_compact() -> Div {
    let tokens = Tokens::get();
    div()
        .relative()
        .size_full()
        .font_family(tokens.type_.family.clone())
}

// ── DWM wiring ──

/// Win32 colours for [`platform_glass::apply_glass`], from the tokens:
/// suppress the solid Win11 DWM border (`DWMWA_COLOR_NONE`) so GPUI's own
/// `palette.border` hairline paints cleanly, and pass `palette.bg` as the
/// Win10 fallback `ABGR` gradient. The canvas is opaque, so the DWM
/// backdrop underneath never shows through.
pub fn glass_config() -> platform_glass::GlassConfig {
    let bg = active_palette().bg;
    platform_glass::GlassConfig::new(
        platform_glass::DWMWA_COLOR_NONE,
        platform_glass::abgr_from_rgba(bg.r, bg.g, bg.b, bg.a),
    )
}

/// Finds this process's `Zug` window (`None` in headless tests).
///
/// The same title match `lab::attach_lab_window` uses, falling back to
/// the first window this process owns. Returns the raw HWND so
/// `LauncherView` can tell "no window yet, retry next frame" apart from
/// "window present but `apply_glass` failed, latch and do not spin".
pub fn find_glass_window() -> Option<isize> {
    #[cfg(windows)]
    {
        find_glass_window_windows()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn find_glass_window_windows() -> Option<isize> {
    let hwnds = zug_platform::process_windows(std::process::id());
    let mut main = None;
    for hwnd in &hwnds {
        if zug_platform::window_title(*hwnd).as_deref() == Some(WINDOW_TITLE) {
            main = Some(*hwnd);
            break;
        }
    }
    main.or_else(|| hwnds.first().copied())
}

/// Applies the DWM backdrop attributes to this process's `Zug` window, once.
///
/// Returns the outcome on success, or `None` when no window exists
/// yet (headless tests) or [`platform_glass::apply_glass`] failed. The
/// caller (`LauncherView`) uses [`find_glass_window`] to latch: retry
/// only while no HWND exists, never spin DWM/WCA calls on a failed
/// attempt once an HWND was present.
///
/// In lab mode the platform call is suppressed and logged, so the exact
/// `DwmSetWindowAttribute` / `DwmExtendFrameIntoClientArea` calls land in
/// `lab.log` as dry-run evidence.
pub fn try_apply_glass() -> Option<platform_glass::GlassOutcome> {
    #[cfg(windows)]
    {
        let hwnd = find_glass_window_windows()?;
        platform_glass::apply_glass(hwnd, glass_config()).ok()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        px, AppContext as _, Bounds, IntoElement, Render, TestAppContext, Window, WindowBounds,
        WindowOptions,
    };
    use zug_ui::{ThemeMode, Tokens};

    use super::*;

    fn light() -> ResolvedPalette {
        Tokens::get().palette(ThemeMode::Light)
    }

    fn dark() -> ResolvedPalette {
        Tokens::get().palette(ThemeMode::Dark)
    }

    #[test]
    fn surface_colours_come_from_the_active_palette() {
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Light);
        let palette = active_palette();
        assert_eq!(window_tint(), palette.bg);
        assert_eq!(glass_border(), palette.border);
        assert_eq!(window_radius(), Tokens::get().radii.modal);
        // Birch Paper is the default theme: paper canvas, sage hairline, 10 px.
        assert_eq!(gpui_color(window_tint()), gpui::rgba(0xF5F7_F3FF));
        assert_eq!(gpui_color(glass_border()), gpui::rgba(0xD5DF_D5FF));
        assert_eq!(window_radius(), 10.0);
    }

    #[test]
    fn surface_is_pinned_for_both_themes() {
        let light_surface = glass_surface_for(&light());
        assert_eq!(light_surface.bg, Rgba::new(0xF5, 0xF7, 0xF3, 0xFF));
        assert_eq!(light_surface.border, Rgba::new(0xD5, 0xDF, 0xD5, 0xFF));
        assert_eq!(light_surface.radius, 10.0);
        assert_eq!(light_surface.border_width, 1.0);

        let dark_surface = glass_surface_for(&dark());
        assert_eq!(dark_surface.bg, Rgba::new(0x0B, 0x11, 0x10, 0xFF));
        assert_eq!(dark_surface.border, Rgba::new(0x1E, 0x2E, 0x2A, 0xFF));
        assert_eq!(dark_surface.radius, 10.0);
        // Both canvases are opaque: no desktop pixels show through.
        assert_eq!(light_surface.bg.a, 0xFF);
        assert_eq!(dark_surface.bg.a, 0xFF);
    }

    #[test]
    fn hairline_is_token_derived_not_a_bare_literal() {
        let tokens = Tokens::get();
        // `spacing[0] / lint.grid` = 4 / 4 = 1.0: the crisp 1 px rim,
        // following the grid if it ever changes.
        assert_eq!(
            hairline_thickness(),
            tokens.layout.spacing[0] / tokens.lint.grid
        );
        assert_eq!(hairline_thickness(), 1.0);
        assert_eq!(tokens.lint.grid, 4.0);
    }

    #[test]
    fn flat_design_has_no_sheen_noise_or_rim_gradient() {
        assert_eq!(rim_fade_fraction(), 0.0);
        assert_eq!(sheen_angle_deg(), 0.0);
        assert_eq!(noise_opacity(), 0.0);
        // Off by default and structurally: there is no sweep layer at all.
        assert!(!rim_sweep_enabled());
        // The token file itself carries the flat values.
        let glass = &Tokens::get().glass;
        assert_eq!(glass.blur_px, 0.0);
        assert_eq!(glass.rim_fade_fraction, 0.0);
        assert_eq!(glass.sheen_angle_deg, 0.0);
        assert_eq!(glass.noise_opacity, 0.0);
    }

    #[test]
    fn no_glass_window_headlessly() {
        // The test binary owns no `Zug` window, so both probes are `None`;
        // `LauncherView` must keep retrying while this is the case.
        assert!(find_glass_window().is_none());
        assert!(try_apply_glass().is_none());
    }

    #[test]
    fn glass_config_converts_the_token_canvas_to_win32() {
        let config = glass_config();
        // DWMWA_COLOR_NONE suppresses the opaque Win11 OS border;
        // light canvas #F5F7F3FF → ABGR 0xFFF3F7F5.
        assert_eq!(config.border_color, platform_glass::DWMWA_COLOR_NONE);
        assert_eq!(config.gradient_color, 0xFFF3_F7F5);
        assert_eq!(
            config.gradient_color,
            platform_glass::abgr_from_rgba(0xF5, 0xF7, 0xF3, 0xFF)
        );
    }

    // Headless GPUI smoke: both roots paint in the fixed 750×474 container.

    fn open_root(root: fn() -> Div) -> (f32, f32) {
        struct Surface {
            root: fn() -> Div,
        }

        impl Render for Surface {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                (self.root)()
            }
        }

        let mut cx = TestAppContext::single();
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                gpui::size(px(750.0), px(474.0)),
                cx,
            ))),
            ..crate::window_options(cx)
        });
        let handle = cx
            .update(|cx| cx.open_window(options, |_, cx| cx.new(|_| Surface { root })))
            .expect("open the surface headlessly");
        let bounds = handle
            .update(&mut cx, |_, window, _| window.bounds())
            .expect("read the opened window bounds");
        (f32::from(bounds.size.width), f32::from(bounds.size.height))
    }

    #[test]
    fn expanded_root_renders_headlessly_at_the_token_size() {
        assert_eq!(open_root(glass_root), (750.0, 474.0));
    }

    #[test]
    fn compact_root_renders_headlessly_at_the_token_size() {
        // Same fixed container, but the root paints nothing: only the
        // compact card inside `ui_root::compact_shell` is visible.
        assert_eq!(open_root(glass_root_compact), (750.0, 474.0));
    }
}
