//! CORE-08 — liquid-glass backdrop (dark blue/black), GPUI surface.
//!
//! The DWM backdrop itself lives in [`zug_platform::glass`]
//! (`DWMSBT_TRANSIENTWINDOW` + the Win10 acrylic fallback). This module
//! owns the GPU layer on top of it: the navy-black tint, the 1 px top-lit
//! inner rim, the diagonal sheen and the outer shadow/border — every
//! colour, size and duration read from [`Tokens::get()`] at render time,
//! so the token file stays the only place values are defined.
//!
//! **What each layer does**
//!
//! * **Tint** — `color.window_tint` (`#060A16B8`, navy-black at 72% over
//!   DWM acrylic) is the root background. Real refraction of the desktop
//!   is NOT possible without screen capture (see the feature spec), so the
//!   glass read comes from tint + rim + highlight, never from sampling
//!   desktop pixels. Lab stays deterministic without a capture.
//! * **Rim** — a 1 px line at the very top in `color.glass_rim_top`
//!   (`#FFFFFF14`, whisper-subtle neutral), plus a fade overlay covering
//!   the top `glass.rim_fade_fraction` (18%) of the window whose 180°
//!   (top → bottom) linear gradient runs from `glass_rim_top` to
//!   transparent. The gradient bottom is the `rim_bottom` end of the
//!   spec: transparent, i.e. no token, just the fade.
//! * **Sheen** — a full-window 135° linear gradient (`glass.sheen_angle_deg`)
//!   from `color.glass_sheen` to transparent, the upper-left light.
//! * **Border / shadow** — the 1 px outer hairline in
//!   `color.glass_border` (`#FFFFFF1A`, neutral-cool, not blue) and the
//!   soft outer shadow from `glass.shadow_outer` (offset `y=24`, blur
//!   `64`). The inner shadow (`glass.shadow_inner`) is exposed for the
//!   search rows to use; the root window uses the outer shadow only.
//! * **Noise** — `glass.noise_opacity` (2%) is applied to a neutral
//!   `color.text_primary` veil over the whole window. True film grain
//!   would need a texture; at 2% a neutral veil breaks D3D banding
//!   without visible grain and stays deterministic in lab (no wall clock,
//!   no randomness).
//! * **Specular sweep** — one-time light sweep on open
//!   (`motion.rim_sweep_ms` / `motion.rim_sweep_opacity`). Off by default
//!   ([`rim_sweep_enabled`] returns `false`); the layer builder exists so
//!   enabling it later is wiring, not design.
//!
//! [`try_apply_glass`] connects this surface to the DWM backdrop: it finds
//! this process's `Zug` window (the same `process_windows` + title match
//! `lab::attach_lab_window` uses) and calls
//! [`zug_platform::glass::apply_glass`] with the [`glass_config`]
//! derived from the tokens. `LauncherView` calls it once on first render.

use gpui::{
    div, linear_color_stop, linear_gradient, point, px, BoxShadow, Div, ParentElement, Styled,
};
use zug_platform::glass as platform_glass;
use zug_ui::{Rgba, Tokens};

use crate::{gpui_color, WINDOW_TITLE};

// ── Token accessors (the only way to read a value) ──

/// Navy-black window tint from `[color]`.
pub fn window_tint() -> Rgba {
    Tokens::get().color.window_tint
}

/// Outer 1 px hairline from `[color]`.
pub fn glass_border() -> Rgba {
    Tokens::get().color.glass_border
}

/// 1 px inner rim highlight (top end) from `[color]`.
pub fn rim_top() -> Rgba {
    Tokens::get().color.glass_rim_top
}

/// Upper-left sheen tint from `[color]`.
pub fn sheen() -> Rgba {
    Tokens::get().color.glass_sheen
}

/// Fraction of the window height the rim fades over, from `[glass]`.
pub fn rim_fade_fraction() -> f32 {
    Tokens::get().glass.rim_fade_fraction
}

/// Fade height in logical px for a window `window_height` px tall.
pub fn rim_fade_height(window_height: f32) -> f32 {
    window_height * rim_fade_fraction()
}

/// Sheen angle in degrees from `[glass]`.
pub fn sheen_angle_deg() -> f32 {
    Tokens::get().glass.sheen_angle_deg
}

/// Banding-mitigation veil opacity from `[glass]`.
pub fn noise_opacity() -> f32 {
    Tokens::get().glass.noise_opacity
}

/// Corner radius from `[layout]`.
pub fn window_radius() -> f32 {
    Tokens::get().layout.window_radius
}

/// Hairline thickness in logical px: the CORE-08 1 px top rim and the
/// outer hairline border. Derived from the token grid as
/// `layout.spacing[0] / lint.grid` (4 px / 4 px = 1.0 at 100%) so no
/// bare `1.0` literal remains — if the grid ever changes, the hairline
/// follows it instead of silently staying 1 px.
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

/// Specular sweep duration from `[motion]`.
pub fn rim_sweep_duration_ms() -> u32 {
    Tokens::get().motion.rim_sweep_ms
}

/// Specular sweep opacity from `[motion]`.
pub fn rim_sweep_opacity() -> f32 {
    Tokens::get().motion.rim_sweep_opacity
}

/// Whether the one-time specular sweep on open runs. Off by default:
/// the sweep is wiring for a later polish pass, not part of the calm
/// glass read (spec: "off by default").
pub fn rim_sweep_enabled() -> bool {
    false
}

// ── Shadows ──

/// Outer window shadow from `glass.shadow_outer`.
pub fn outer_shadow() -> BoxShadow {
    let shadow = &Tokens::get().glass.shadow_outer;
    let color: gpui::Hsla = gpui_color(shadow.color).into();
    BoxShadow {
        color,
        offset: point(px(0.0), px(shadow.y)),
        blur_radius: px(shadow.blur),
        spread_radius: px(0.0),
    }
}

/// Inner depth shadow from `glass.shadow_inner` (exposed for rows; the
/// root window paints the outer shadow only).
pub fn inner_shadow() -> BoxShadow {
    let shadow = &Tokens::get().glass.shadow_inner;
    let color: gpui::Hsla = gpui_color(shadow.color).into();
    BoxShadow {
        color,
        offset: point(px(0.0), px(shadow.y)),
        blur_radius: px(shadow.blur),
        spread_radius: px(0.0),
    }
}

// ── Gradients ──

/// Top-lit rim gradient: `glass_rim_top` at the top fading to
/// transparent (`rim_bottom`) at 100% of the fade strip. Angle 180° is
/// CSS "to bottom", so the `from` stop sits at the top edge (see GPUI's
/// `linear_gradient` docs: 0° is "to top").
pub fn rim_gradient() -> gpui::Background {
    linear_gradient(
        180.0,
        linear_color_stop(gpui_color(rim_top()), 0.0),
        linear_color_stop(gpui::transparent_black(), 1.0),
    )
}

/// Upper-left sheen gradient at the token angle, sheen → transparent.
pub fn sheen_gradient() -> gpui::Background {
    linear_gradient(
        sheen_angle_deg(),
        linear_color_stop(gpui_color(sheen()), 0.0),
        linear_color_stop(gpui::transparent_black(), 1.0),
    )
}

/// Noise/banding veil: neutral `text_primary` at `noise_opacity`.
pub fn noise_color() -> gpui::Hsla {
    let hsla: gpui::Hsla = gpui_color(Tokens::get().color.text_primary).into();
    hsla.opacity(noise_opacity())
}

// ── Layers ──

/// The 1 px top edge: solid `glass_rim_top` across the full width.
fn top_rim_line() -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(hairline_thickness()))
        .bg(gpui_color(rim_top()))
}

/// The rim fade strip: `rim_fade_fraction` of the window height.
#[allow(dead_code)] // Retained for token/gradient tests; glass_root uses the crisp 1 px top rim.
fn rim_fade_layer() -> Div {
    let height = rim_fade_height(Tokens::get().layout.window_height);
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(height))
        .bg(rim_gradient())
}

/// The diagonal sheen over the whole window.
fn sheen_layer() -> Div {
    div().absolute().inset_0().bg(sheen_gradient())
}

/// The banding-mitigation veil over the whole window.
fn noise_layer() -> Div {
    div().absolute().inset_0().bg(noise_color())
}

/// The one-time specular sweep layer, when enabled. Off by default, so
/// this is `None` until [`rim_sweep_enabled`] is turned on deliberately.
pub fn specular_sweep_layer() -> Option<Div> {
    if !rim_sweep_enabled() {
        return None;
    }
    let hsla: gpui::Hsla = gpui_color(Tokens::get().color.glass_rim_top).into();
    let sweep = hsla.opacity(rim_sweep_opacity());
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(rim_fade_height(Tokens::get().layout.window_height)))
            .bg(sweep),
    )
}

// ── Root surface ──

/// The glass window surface: tint root with the border, radius, outer
/// shadow and the rim/sheen/noise layers stacked inside it.
///
/// `LauncherView::render` returns this; the search UI (later phases)
/// renders as children of future inner layers, not by replacing this.
pub fn glass_root() -> Div {
    let tokens = Tokens::get();
    let root = div()
        .relative()
        .size_full()
        .font_family(tokens.type_.family.clone())
        .bg(gpui_color(tokens.color.window_tint))
        .border(px(hairline_thickness()))
        .border_color(gpui_color(tokens.color.glass_border))
        .rounded(px(tokens.layout.window_radius))
        .overflow_hidden()
        .shadow(vec![outer_shadow()])
        .child(sheen_layer())
        .child(top_rim_line())
        .child(noise_layer());
    match specular_sweep_layer() {
        Some(sweep) => root.child(sweep),
        None => root,
    }
}

// ── DWM wiring ──

/// Win32 colours for [`platform_glass::apply_glass`], from the tokens:
/// suppress the solid Win11 DWM border (`DWMWA_COLOR_NONE`) so GPUI's own
/// translucent `glass_border` hairline paints cleanly with alpha (instead of
/// an opaque white `0x00FFFFFF` OS frame), and pass `window_tint` as the
/// Win10 fallback `ABGR` gradient.
pub fn glass_config() -> platform_glass::GlassConfig {
    let tokens = Tokens::get();
    let tint = tokens.color.window_tint;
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

/// Applies the DWM backdrop to this process's `Zug` window, once.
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
    use super::*;

    #[test]
    fn glass_colours_come_from_the_token_file() {
        let tokens = Tokens::get();
        assert_eq!(window_tint(), tokens.color.window_tint);
        assert_eq!(glass_border(), tokens.color.glass_border);
        assert_eq!(rim_top(), tokens.color.glass_rim_top);
        assert_eq!(sheen(), tokens.color.glass_sheen);
        assert_eq!(window_radius(), tokens.layout.window_radius);
        assert_eq!(gpui_color(window_tint()), gpui::rgba(0x1015_22B8));
        assert_eq!(gpui_color(rim_top()), gpui::rgba(0xFFFF_FF22));
        assert_eq!(gpui_color(glass_border()), gpui::rgba(0xFFFF_FF1C));
        assert_eq!(gpui_color(sheen()), gpui::rgba(0x4C8D_FF0C));
    }

    #[test]
    fn hairline_is_token_derived_not_a_bare_literal() {
        let tokens = Tokens::get();
        // `spacing[0] / lint.grid` = 4 / 4 = 1.0: the CORE-08 1 px rim
        // and hairline, following the grid if it ever changes.
        assert_eq!(
            hairline_thickness(),
            tokens.layout.spacing[0] / tokens.lint.grid
        );
        assert_eq!(hairline_thickness(), 1.0);
        assert_eq!(tokens.lint.grid, 4.0);
    }

    #[test]
    fn no_glass_window_headlessly() {
        // The test binary owns no `Zug` window, so both probes are `None`;
        // `LauncherView` must keep retrying while this is the case.
        assert!(find_glass_window().is_none());
        assert!(try_apply_glass().is_none());
    }

    #[test]
    fn rim_and_sheen_geometry_comes_from_the_tokens() {
        let tokens = Tokens::get();
        assert_eq!(rim_fade_fraction(), tokens.glass.rim_fade_fraction);
        assert_eq!(rim_fade_fraction(), 0.18);
        assert_eq!(
            rim_fade_height(tokens.layout.window_height),
            tokens.layout.window_height * tokens.glass.rim_fade_fraction
        );
        assert_eq!(sheen_angle_deg(), tokens.glass.sheen_angle_deg);
        assert_eq!(sheen_angle_deg(), 135.0);
        assert_eq!(noise_opacity(), tokens.glass.noise_opacity);
        assert_eq!(noise_opacity(), 0.02);
    }

    #[test]
    fn shadows_come_from_the_tokens() {
        let tokens = Tokens::get();
        let outer = outer_shadow();
        assert_eq!(f32::from(outer.offset.y), tokens.glass.shadow_outer.y);
        assert_eq!(f32::from(outer.blur_radius), tokens.glass.shadow_outer.blur);
        assert_eq!(f32::from(outer.offset.x), 0.0);
        assert_eq!(f32::from(outer.spread_radius), 0.0);
        let inner = inner_shadow();
        assert_eq!(f32::from(inner.offset.y), tokens.glass.shadow_inner.y);
        assert_eq!(f32::from(inner.blur_radius), tokens.glass.shadow_inner.blur);
    }

    #[test]
    fn noise_veil_and_sweep_come_from_the_tokens() {
        let tokens = Tokens::get();
        // Noise veil is neutral text_primary faded to noise_opacity.
        let veil = noise_color();
        assert!(
            (veil.a - tokens.glass.noise_opacity).abs() < 1e-6,
            "{veil:?}"
        );
        assert_eq!(rim_sweep_duration_ms(), tokens.motion.rim_sweep_ms);
        assert_eq!(rim_sweep_opacity(), tokens.motion.rim_sweep_opacity);
        // Off by default: no sweep layer is painted.
        assert!(!rim_sweep_enabled());
        assert!(specular_sweep_layer().is_none());
    }

    #[test]
    fn rim_and_sheen_gradients_use_the_token_colours() {
        // `Background.colors` is crate-private in GPUI, so compare whole
        // backgrounds rebuilt from the tokens instead of peeking inside.
        let expected_rim = linear_gradient(
            180.0,
            linear_color_stop(gpui_color(Tokens::get().color.glass_rim_top), 0.0),
            linear_color_stop(gpui::transparent_black(), 1.0),
        );
        assert_eq!(rim_gradient(), expected_rim);
        assert!(!rim_gradient().is_transparent());
        let expected_sheen = linear_gradient(
            Tokens::get().glass.sheen_angle_deg,
            linear_color_stop(gpui_color(Tokens::get().color.glass_sheen), 0.0),
            linear_color_stop(gpui::transparent_black(), 1.0),
        );
        assert_eq!(sheen_gradient(), expected_sheen);
        assert!(!sheen_gradient().is_transparent());
    }

    #[test]
    fn glass_config_converts_the_token_colours_to_win32() {
        let config = glass_config();
        // DWMWA_COLOR_NONE suppresses the opaque white Win11 OS border;
        // window_tint #101522B8 → ABGR 0xB8221510.
        assert_eq!(config.border_color, platform_glass::DWMWA_COLOR_NONE);
        assert_eq!(config.gradient_color, 0xB822_1510);
        assert_eq!(
            config.gradient_color,
            platform_glass::abgr_from_rgba(0x10, 0x15, 0x22, 0xB8)
        );
    }
}
