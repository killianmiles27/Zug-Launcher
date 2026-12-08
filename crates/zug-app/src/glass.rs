//! CORE-08 — translucent blue-glass window surface (Zug Midnight Blue / Zug
//! Crisp Ice).
//!
//! DESIGN.md describes the window as Raycast-grade glass: a Win11 DWM
//! Acrylic/Mica backdrop (`DWMSBT_TRANSIENTWINDOW`, `[glass].blur_px` = 24 px,
//! applied by [`glass_config`]) seen *through* a translucent canvas tint
//! ([`window_tint_translucent`]) instead of an opaque fill. On top of the tint
//! sits one crisp `1 px` `palette.border` hairline and the
//! `[glass]` `shadow_outer` / `shadow_inner` drop shadows ([`glass_shadows`]).
//!
//! Colours come from [`zug_ui::active_palette`] and radii/shadows from
//! [`Tokens::get`] at render time, so switching Zug Midnight Blue ↔ Zug
//! Crisp Ice repaints this surface with no branch here.
//!
//! **Two roots.** [`glass_root`] paints the expanded launcher (translucent
//! canvas + hairline + drop shadow). [`glass_root_compact`]
//! paints nothing at all — the compact card (`ui_root::compact_shell`) is the
//! only visible surface, so compact mode never shows a 474 px tinted rectangle
//! behind a 64 px bar.
//!
//! [`try_apply_glass`] connects the window to DWM: it finds this process's
//! `Zug` window (the same `process_windows` + title match
//! `lab::attach_lab_window` uses) and calls
//! [`zug_platform::glass::apply_glass`] with the [`glass_config`] derived from
//! the tokens. `LauncherView` calls it once on first render. Because the canvas
//! tint is translucent, the desktop that DWM blurs shows through in real runs;
//! nothing in this module samples desktop pixels, so lab stays deterministic.

use gpui::{div, point, px, BoxShadow, Div, Styled};
use zug_platform::glass as platform_glass;
use zug_ui::{active_palette, ResolvedPalette, Rgba, ShadowTokens, ThemeMode, Tokens};

use crate::{gpui_color, WINDOW_TITLE};

// ── Token accessors (the only way to read a value) ──

/// Alpha of the Zug Midnight Blue canvas tint.
///
/// `209/255 ≈ 0.82`: translucent enough for Win11 Acrylic to modulate the
/// glass, opaque enough that `palette.ink` keeps its `>= 4.5:1` contrast over
/// the darkest and the brightest desktop behind it.
pub const WINDOW_TINT_ALPHA_DARK: u8 = 0xD1;

/// Alpha of the Zug Crisp Ice canvas tint. `224/255 ≈ 0.88`: frosted
/// alabaster keeps a little of the desktop blur without losing its light,
/// crisp read.
pub const WINDOW_TINT_ALPHA_LIGHT: u8 = 0xE0;

/// Fraction of the `[glass]` shadow alpha the in-window copy keeps.
///
/// GPUI paints only inside the client area, and this launcher's window *is*
/// the card, so DWM owns the crisp shadow outside the frame. The token shadow
/// is re-drawn here for the glass's own edge depth at a fraction of its alpha —
/// at full strength a 64 px blur would wash the whole 750×474 surface in black.
const SHADOW_ALPHA_OUTER: f32 = 0.18;
const SHADOW_ALPHA_INNER: f32 = 0.10;

/// Expanded-window canvas from the active palette (`palette.bg`, opaque).
///
/// Kept opaque for the tests and callers that pin the raw token colour;
/// [`window_tint_translucent`] is what the glass actually paints.
pub fn window_tint() -> Rgba {
    active_palette().bg
}

/// The canvas tint the window paints: `palette.window_tint` with its alpha
/// lowered so the DWM Acrylic/Mica backdrop shows through.
pub fn window_tint_translucent(palette: &ResolvedPalette) -> Rgba {
    let tint = palette.bg;
    Rgba::new(tint.r, tint.g, tint.b, window_tint_alpha(palette))
}

/// Alpha byte for `palette`, from the per-theme tint constants.
pub fn window_tint_alpha(palette: &ResolvedPalette) -> u8 {
    match palette.mode {
        ThemeMode::Dark => WINDOW_TINT_ALPHA_DARK,
        ThemeMode::Light => WINDOW_TINT_ALPHA_LIGHT,
    }
}

/// Outer 1 px hairline from the active palette (`palette.border`).
pub fn glass_border() -> Rgba {
    active_palette().border
}

/// Corner radius from `[radii].modal` (12 px, == `layout.window_radius`).
pub fn window_radius() -> f32 {
    Tokens::get().radii.modal
}

/// Fraction of the window height the rim gradient fades over (`0.25`).
pub fn rim_fade_fraction() -> f32 {
    Tokens::get().glass.rim_fade_fraction
}

/// Sheen angle in degrees (`135.0`, from `[glass]`).
pub fn sheen_angle_deg() -> f32 {
    Tokens::get().glass.sheen_angle_deg
}

/// Banding/grain veil opacity (`0.02`, from `[glass]`).
pub fn noise_opacity() -> f32 {
    Tokens::get().glass.noise_opacity
}

/// Hairline thickness in logical px for the canvas border and separators.
/// Derived from the token grid as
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

/// Whether the one-time specular sweep on open runs. Enabled when `rim_fade_fraction > 0`.
pub fn rim_sweep_enabled() -> bool {
    Tokens::get().glass.rim_fade_fraction > 0.0
}

// ── Specular rim sweep (CORE-09) ──

/// Whether the sweep paints on this frame: a live progress strictly inside
/// the travel and a positive peak opacity.
///
/// Settled (`progress >= 1.0`), not started (`progress < 0.0`, NaN) and off
/// (`opacity <= 0.0`) all answer `false`, which is what keeps a settled shell
/// from painting a static blue strip along the top edge.
pub fn rim_sweep_paints(progress: f32, opacity: f32) -> bool {
    progress.is_finite() && (0.0..1.0).contains(&progress) && opacity > 0.0
}

/// The specular rim sweep layer: one hairline-thin band of `palette.accent`
/// travelling down the `[glass].rim_fade_fraction` of the surface the rim
/// gradient fades over.
///
/// Driven by `[motion].rim_sweep_ms` / `rim_sweep_opacity` through
/// [`crate::animations::rim_sweep_progress`]: `progress` is where the band is
/// (0 = the top edge, 1 = the end of the rim) and `opacity` its peak alpha.
/// `None` whenever the sweep is off or finished — the settled shell, lab
/// captures and reduced motion paint nothing at all, never a static strip.
/// Absolutely positioned, so the caller must sit it in a `relative` root.
pub fn rim_sweep_layer(progress: f32, opacity: f32) -> Option<Div> {
    if !rim_sweep_paints(progress, opacity) {
        return None;
    }
    let palette = active_palette();
    let tint = palette.accent;
    let alpha = (opacity.clamp(0.0, 1.0) * f32::from(u8::MAX)).round() as u8;
    let travel = window_height() * rim_fade_fraction() - hairline_thickness();
    Some(
        div()
            .absolute()
            .top(px(progress * travel))
            .left_0()
            .right_0()
            .h(px(hairline_thickness()))
            .bg(gpui_color(Rgba::new(tint.r, tint.g, tint.b, alpha))),
    )
}

/// Canvas height the sweep travels over (`[layout].window_height`, 474 px).
fn window_height() -> f32 {
    Tokens::get().layout.window_height
}

// ── Drop shadow ──

/// One `[glass]` shadow, with its token alpha scaled for an in-window draw.
fn scaled_shadow(shadow: &ShadowTokens, alpha_scale: f32) -> BoxShadow {
    let alpha = (f32::from(shadow.color.a) * alpha_scale)
        .round()
        .clamp(0.0, 255.0) as u8;
    let scaled = Rgba::new(shadow.color.r, shadow.color.g, shadow.color.b, alpha);
    BoxShadow {
        color: gpui_color(scaled).into(),
        offset: point(px(0.0), px(shadow.y)),
        blur_radius: px(shadow.blur),
        spread_radius: px(0.0),
    }
}

/// The `[glass]` drop shadows: the floating pane's outer falloff, then the
/// crisp inner edge that keeps the card from looking pasted onto the desktop.
///
/// Both are token-driven (`shadow_outer` / `shadow_inner`); see
/// `SHADOW_ALPHA_OUTER` / `SHADOW_ALPHA_INNER` for why the alpha is scaled
/// rather than used raw.
pub fn glass_shadows() -> Vec<BoxShadow> {
    let glass = &Tokens::get().glass;
    vec![
        scaled_shadow(&glass.shadow_outer, SHADOW_ALPHA_OUTER),
        scaled_shadow(&glass.shadow_inner, SHADOW_ALPHA_INNER),
    ]
}

// ── Surface description ──

/// The expanded-window surface: translucent canvas tint, `1px` hairline,
/// modal radius. Pure data so tests can pin both themes without moving the
/// process-wide theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSurface {
    /// Raw, opaque token canvas (`palette.bg`) — what the theme declares.
    pub bg: Rgba,
    /// The tint the window actually paints (`bg` with a lower alpha, so the
    /// DWM Acrylic/Mica backdrop shows through).
    pub tint: Rgba,
    /// `1px` composer rim (`palette.border`).
    pub border: Rgba,
    /// Corner radius (`radii.modal`, 12 px).
    pub radius: f32,
    /// Border width in logical px (1 px, token-derived).
    pub border_width: f32,
}

/// The surface for an explicit palette.
pub fn glass_surface_for(palette: &ResolvedPalette) -> GlassSurface {
    GlassSurface {
        bg: palette.bg,
        tint: window_tint_translucent(palette),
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

/// The expanded launcher surface: translucent `window_tint` over the DWM
/// backdrop, a crisp `1px` `palette.border`, `radii.modal` corners clipped so
/// nothing paints outside the rounded window, and the `[glass]` drop shadows.
pub fn glass_root() -> Div {
    let surface = glass_surface();
    let tokens = Tokens::get();
    div()
        .relative()
        .size_full()
        .font_family(tokens.type_.family.clone())
        .bg(gpui_color(surface.tint))
        .border(px(surface.border_width))
        .border_color(gpui_color(surface.border))
        .rounded(px(surface.radius))
        .overflow_hidden()
        .shadow(glass_shadows())
}

/// The compact-mode root: a full-size, fully transparent container.
///
/// Compact mode must paint **only** the compact card
/// ([`crate::ui_root::compact_shell`]); painting the expanded canvas here
/// would leave a 474 px tinted rectangle behind the 64 px bar. The OS window
/// keeps its fixed 750×474 footprint, so this root simply stays empty and the
/// desktop (or the DWM backdrop) shows through around the card.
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
/// translucent `palette.border` hairline paints cleanly, and pass the same
/// translucent canvas tint as the Win10 fallback `ABGR` gradient, so the
/// acrylic fallback is tinted like the Win11 backdrop instead of opaque.
pub fn glass_config() -> platform_glass::GlassConfig {
    let tint = window_tint_translucent(&active_palette());
    platform_glass::GlassConfig::new(
        platform_glass::DWMWA_COLOR_NONE,
        platform_glass::abgr_from_rgba(tint.r, tint.g, tint.b, tint.a),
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
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Dark);
        let palette = active_palette();
        assert_eq!(window_tint(), palette.bg);
        assert_eq!(glass_border(), palette.border);
        assert_eq!(window_radius(), Tokens::get().radii.modal);
        // Zug Midnight Blue is the default theme: deep obsidian-navy canvas, blue hairline, 12 px.
        assert_eq!(gpui_color(window_tint()), gpui::rgba(0x0B12_20FF));
        assert_eq!(gpui_color(glass_border()), gpui::rgba(0x2233_52FF));
        assert_eq!(window_radius(), 12.0);
    }

    #[test]
    fn surface_is_pinned_for_both_themes() {
        let light_surface = glass_surface_for(&light());
        assert_eq!(light_surface.bg, Rgba::new(0xF4, 0xF7, 0xFC, 0xFF));
        assert_eq!(light_surface.tint, Rgba::new(0xF4, 0xF7, 0xFC, 0xE0));
        assert_eq!(light_surface.border, Rgba::new(0xD3, 0xDF, 0xEE, 0xFF));
        assert_eq!(light_surface.radius, 12.0);
        assert_eq!(light_surface.border_width, 1.0);

        let dark_surface = glass_surface_for(&dark());
        assert_eq!(dark_surface.bg, Rgba::new(0x0B, 0x12, 0x20, 0xFF));
        assert_eq!(dark_surface.tint, Rgba::new(0x0B, 0x12, 0x20, 0xD1));
        assert_eq!(dark_surface.border, Rgba::new(0x22, 0x33, 0x52, 0xFF));
        assert_eq!(dark_surface.radius, 12.0);
        assert_eq!(light_surface.bg.a, 0xFF);
        assert_eq!(dark_surface.bg.a, 0xFF);
    }

    #[test]
    fn canvas_tint_is_translucent_so_the_dwm_backdrop_shows_through() {
        for palette in [light(), dark()] {
            let tint = window_tint_translucent(&palette);
            // Same RGB as the token canvas: only the alpha changes.
            assert_eq!(
                (tint.r, tint.g, tint.b),
                (palette.bg.r, palette.bg.g, palette.bg.b)
            );
            assert!(tint.a < 0xFF, "the canvas must not be opaque");
            assert!(
                f32::from(tint.a) / 255.0 >= 0.8,
                "the tint stays readable, not a clear window"
            );
            assert_eq!(tint.a, window_tint_alpha(&palette));
            assert_eq!(glass_surface_for(&palette).tint, tint);
        }
        // Zug Midnight Blue lets a little more backdrop through than Crisp Ice.
        assert!(window_tint_alpha(&dark()) < window_tint_alpha(&light()));
    }

    #[test]
    fn shadows_come_from_the_glass_tokens_at_a_scaled_alpha() {
        let shadows = glass_shadows();
        assert_eq!(shadows.len(), 2, "outer falloff + inner edge");
        let glass = &Tokens::get().glass;
        assert_eq!(shadows[0].offset.y, px(glass.shadow_outer.y));
        assert_eq!(shadows[0].blur_radius, px(glass.shadow_outer.blur));
        assert_eq!(shadows[1].offset.y, px(glass.shadow_inner.y));
        assert_eq!(shadows[1].blur_radius, px(glass.shadow_inner.blur));
        assert_eq!(shadows[0].spread_radius, px(0.0));
        for (shadow, token) in shadows
            .iter()
            .zip([&glass.shadow_outer, &glass.shadow_inner])
        {
            assert!(
                shadow.color.a < token.color.alpha_f32(),
                "the in-window copy is lighter than the token shadow"
            );
            assert!(shadow.color.a > 0.0, "but it is still painted");
        }
    }

    #[test]
    fn hairline_is_token_derived_not_a_bare_literal() {
        let tokens = Tokens::get();
        assert_eq!(
            hairline_thickness(),
            tokens.layout.spacing[0] / tokens.lint.grid
        );
        assert_eq!(hairline_thickness(), 1.0);
        assert_eq!(tokens.lint.grid, 4.0);
    }

    #[test]
    fn blue_glass_tokens_enable_backdrop_and_specular_rim() {
        assert_eq!(rim_fade_fraction(), 0.25);
        assert_eq!(sheen_angle_deg(), 135.0);
        assert_eq!(noise_opacity(), 0.02);
        assert!(rim_sweep_enabled());
        let glass = &Tokens::get().glass;
        assert_eq!(glass.blur_px, 24.0);
        assert_eq!(glass.rim_fade_fraction, 0.25);
        assert_eq!(glass.sheen_angle_deg, 135.0);
        assert_eq!(glass.noise_opacity, 0.02);
    }

    #[test]
    fn the_rim_sweep_paints_only_while_it_is_actually_running() {
        // Start, middle: a band exists and its alpha comes from the token.
        assert!(rim_sweep_paints(0.0, 0.08));
        assert!(rim_sweep_paints(0.5, 0.08));
        let layer = rim_sweep_layer(0.5, 0.08).expect("mid-sweep paints one band");
        let _ = layer;
        // Settled / finished / off / not started: nothing at all is painted.
        assert!(
            !rim_sweep_paints(1.0, 0.08),
            "a finished sweep is invisible"
        );
        assert!(!rim_sweep_paints(1.5, 0.08));
        assert!(!rim_sweep_paints(0.5, 0.0), "the setting is off");
        assert!(!rim_sweep_paints(-0.1, 0.08));
        assert!(!rim_sweep_paints(f32::NAN, 0.08));
        assert!(rim_sweep_layer(1.0, 0.08).is_none());
        assert!(rim_sweep_layer(0.5, 0.0).is_none());
        assert!(rim_sweep_layer(0.0, -1.0).is_none());
    }

    #[test]
    fn no_glass_window_headlessly() {
        assert!(find_glass_window().is_none());
        assert!(try_apply_glass().is_none());
    }

    #[test]
    fn glass_config_converts_the_translucent_canvas_to_win32() {
        let _theme = zug_ui::ThemeTestGuard::set(ThemeMode::Dark);
        let config = glass_config();
        // DWMWA_COLOR_NONE suppresses the opaque Win11 OS border; the dark
        // canvas #0B1220 at the translucent glass alpha → ABGR 0xD120120B.
        assert_eq!(config.border_color, platform_glass::DWMWA_COLOR_NONE);
        assert_eq!(config.gradient_color, 0xD120_120B);
        assert_eq!(
            config.gradient_color,
            platform_glass::abgr_from_rgba(0x0B, 0x12, 0x20, WINDOW_TINT_ALPHA_DARK)
        );
        assert_ne!(
            config.gradient_color,
            platform_glass::abgr_from_rgba(0x0B, 0x12, 0x20, 0xFF),
            "the DWM tint must not be the opaque canvas"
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
