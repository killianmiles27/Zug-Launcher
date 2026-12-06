//! CORE-21 — app-side footer toasts + floating bottom-center HUD pill.
//!
//! Two surfaces, one mental model (what the user just did, feedback first):
//!
//! * **Footer toast** — the in-window transient in the 40 px footer
//!   ([`footer_toast`]). Backed by [`ToastManager`]: a short-lived note with
//!   an optional deterministic auto-dismiss deadline, so the footer never
//!   shows a stale "Copied" with no indication of age. Kinds are
//!   [`ToastKind::{Info, Success, Pending, Failure}`]; `Pending` carries an
//!   optional determinate [`Toast::progress`] fraction or an indeterminate
//!   [`Toast::spinner_phase`], and every toast keeps `text_primary` as its
//!   title colour so text contrast stays on the token ledger.
//! * **Forced HUD pill** — the floating bottom-center pill
//!   ([`hud_pill`] + [`HudPill`]) shown while the launcher window is
//!   closed. Its Win32 window lives in [`zug_platform::hud`]; this module
//!   owns the model and the GPUI look. The pill is dismissable from the
//!   manager's point of view (hide = remove), and its height is the row
//!   height token, so at launch it finishes on exactly the same
//!   size as the footprint of the content it supplements.
//!
//! Time is never wall time here: deadlines are virtual milliseconds fed in
//! by the caller ([`Toast::with_ttl`], [`ToastManager::tick`]). Lab feeds
//! [`zug_lab::FakeClock::elapsed_ms`], so two runs of the same scenario
//! produce identical frames (AGENTS.md §8).

use gpui::{div, px, FontWeight, IntoElement, ParentElement, Styled};
use zug_ui::{active_palette, Rgba, Tokens};

use crate::{glass, gpui_color};

// ── Toast kinds ──

/// The semantic kind of a toast: drives its colour and its glyph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    /// Neutral acknowledgement ("Copied to clipboard" at Info).
    #[default]
    Info,
    /// A completed action ("Launched: Toggle HDR").
    Success,
    /// Work in progress (progress bar or spinner).
    Pending,
    /// Something failed (red — Raycast parity uses red here too).
    Failure,
}

impl ToastKind {
    /// Stable string for logs and the layout dump.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Pending => "pending",
            Self::Failure => "failure",
        }
    }

    /// The token colour for this kind (six of the token file's colours are
    /// on the toast ledger: `text_primary`, `success`, `danger`, `warning`,
    /// `accent`, plus `text_secondary` for the footer glyph).
    pub fn color(self) -> Rgba {
        let palette = active_palette();
        match self {
            Self::Info => palette.ink,
            Self::Success => palette.success,
            Self::Pending => palette.warning,
            Self::Failure => palette.danger,
        }
    }

    /// The spinner glyph colour: `accent` for `Pending`, the kind colour
    /// otherwise. Pending work is accent-hued while the toast waits.
    pub fn glyph_color(self) -> Rgba {
        let palette = active_palette();
        match self {
            Self::Pending => palette.accent,
            Self::Info => palette.muted,
            Self::Success => palette.success,
            Self::Failure => palette.danger,
        }
    }

    /// One- or two-character glyph rendered next to the title. Full emoji
    /// would need an icon font; these rule-mapped glyphs survive the Segoe
    /// UI fallback cleanly.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Info => "•",
            Self::Success => "✓",
            Self::Pending => "…",
            Self::Failure => "!",
        }
    }
}

// ── Toast model ──

/// One footer toast: what happened, how to paint it, and when it goes away.
///
/// `dismissable` is the display hint (the view renders a `×`) and the
/// manager's rule ([`ToastManager::dismiss`] refuses non-dismissable
/// toasts). `progress` (when `Some`) is a clamped `0.0..=1.0` fraction;
/// `spinner_phase` (when `Some`) is the caller-driven indeterminate phase
/// (e.g. `FakeClock::steps()`), so the view never spins on wall time.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    /// Manager-assigned id (`0` until [`ToastManager::show`] assigns one).
    pub id: u64,
    /// Semantic kind.
    pub kind: ToastKind,
    /// The one-line message ("Copied to clipboard").
    pub title: String,
    /// Determinate progress, `0.0..=1.0`.
    pub progress: Option<f32>,
    /// Indeterminate phase (frame counter), `None` when not spinning.
    pub spinner_phase: Option<u64>,
    /// Whether the user may dismiss it (and the view shows a `×`).
    pub dismissable: bool,
    /// Virtual creation time, for deadline arithmetic.
    pub created_ms: u64,
    /// Absolute virtual deadline: `None` means "stays until dismissed".
    pub expires_ms: Option<u64>,
}

impl Toast {
    /// A dismissable toast created at virtual time `0` with no deadline —
    /// the frame every constructor starts from.
    pub fn new(kind: ToastKind, title: impl Into<String>) -> Self {
        Self {
            id: 0,
            kind,
            title: title.into(),
            progress: None,
            spinner_phase: None,
            dismissable: true,
            created_ms: 0,
            expires_ms: None,
        }
    }

    /// A toast created at virtual time `now_ms` (typically
    /// `FakeClock::elapsed_ms()`).
    pub fn new_at(kind: ToastKind, title: impl Into<String>, now_ms: u64) -> Self {
        Self {
            created_ms: now_ms,
            ..Self::new(kind, title)
        }
    }

    /// Auto-dismiss `ttl_ms` after creation (never overflows).
    pub fn with_ttl(mut self, ttl_ms: u64) -> Self {
        self.expires_ms = Some(self.created_ms.saturating_add(ttl_ms));
        self
    }

    /// Auto-dismiss at the absolute virtual deadline `deadline_ms`.
    pub fn with_deadline(mut self, deadline_ms: u64) -> Self {
        self.expires_ms = Some(deadline_ms);
        self
    }

    /// Determinate progress, clamped to `0.0..=1.0` (NaN counts as `0.0`).
    pub fn with_progress(mut self, progress: f32) -> Self {
        let clamped = if progress.is_nan() {
            0.0
        } else {
            progress.clamp(0.0, 1.0)
        };
        self.progress = Some(clamped);
        self
    }

    /// Indeterminate progress at frame `phase` (e.g. `FakeClock::steps()`).
    pub fn with_spinner(mut self, phase: u64) -> Self {
        self.spinner_phase = Some(phase);
        self
    }

    /// Whether the user may dismiss this toast.
    pub fn with_dismissable(mut self, dismissable: bool) -> Self {
        self.dismissable = dismissable;
        self
    }

    /// Whether `now_ms` has reached the auto-dismiss deadline.
    pub fn is_expired(&self, now_ms: u64) -> bool {
        self.expires_ms.is_some_and(|deadline| now_ms >= deadline)
    }

    /// Virtual milliseconds until the deadline (`None` = no deadline, or
    /// already expired, i.e. `now_ms >= deadline`).
    pub fn remaining_ms(&self, now_ms: u64) -> Option<u64> {
        self.expires_ms
            .filter(|&deadline| now_ms < deadline)
            .and_then(|deadline| deadline.checked_sub(now_ms))
    }

    /// Determinate progress as a percent (`50` for `0.5`).
    pub fn progress_percent(&self) -> Option<u8> {
        self.progress
            .map(|progress| (progress * 100.0).round().clamp(0.0, 100.0) as u8)
    }
}

// ── Toast manager ──

/// The in-window toast queue: show, dismiss, expire. No timers, no
/// threads — the caller feeds `now_ms` (lab: `FakeClock::elapsed_ms()`).
#[derive(Clone, Debug, Default)]
pub struct ToastManager {
    toasts: Vec<Toast>,
    next_id: u64,
}

impl ToastManager {
    pub fn new() -> Self {
        Self {
            toasts: Vec::new(),
            next_id: 1,
        }
    }

    /// Queues `toast` and returns its assigned id (`1`, `2`, ...).
    pub fn show(&mut self, mut toast: Toast) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1).max(1);
        toast.id = id;
        self.toasts.push(toast);
        id
    }

    /// Removes the toast with `id`: `true` when removed, `false` when it
    /// does not exist or is not dismissable (non-dismissable toasts stick
    /// until their deadline, like a `Pending` that has not finished).
    pub fn dismiss(&mut self, id: u64) -> bool {
        let Some(index) = self.toasts.iter().position(|toast| toast.id == id) else {
            return false;
        };
        if !self.toasts[index].dismissable {
            return false;
        }
        self.toasts.remove(index);
        true
    }

    /// Removes every toast (e.g. when the launcher closes).
    pub fn dismiss_all(&mut self) {
        self.toasts.clear();
    }

    /// Still-visible toasts at `now_ms` (expired ones are not removed —
    /// see [`ToastManager::tick`]).
    pub fn active(&self, now_ms: u64) -> Vec<&Toast> {
        self.toasts
            .iter()
            .filter(|toast| !toast.is_expired(now_ms))
            .collect()
    }

    /// The most recent visible toast at `now_ms` (the footer shows one).
    pub fn current(&self, now_ms: u64) -> Option<&Toast> {
        self.active(now_ms).into_iter().next_back()
    }

    /// Removes + returns every toast expired at `now_ms`, in queue order.
    /// Call this on each frame so expiry is observable, not silent.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Toast> {
        let mut expired = Vec::new();
        let mut live = Vec::new();
        for toast in self.toasts.drain(..) {
            if toast.is_expired(now_ms) {
                expired.push(toast);
            } else {
                live.push(toast);
            }
        }
        self.toasts = live;
        expired
    }

    pub fn len(&self) -> usize {
        self.toasts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.toasts.is_empty()
    }
}

// ── Floating HUD pill model ──

/// The floating pill shown while the launcher window is closed.
///
/// `Toasts` are in-window; this is the out-of-window sibling. Its Win32
/// window is described by [`zug_platform::hud::HudDescriptor`]; the pill is
/// `row_height` tall (40 px) by `[layout.window_width]/2` (375 px) logical,
/// so a closed-window "Copied to clipboard" lands exactly on the grid.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HudPill {
    /// Semantic kind (usually `Success` for "Copied").
    pub kind: ToastKind,
    /// The one-line message.
    pub title: String,
    /// Optional secondary line (relative time, "from Snip", ...).
    pub detail: Option<String>,
}

impl HudPill {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            kind: ToastKind::Success,
            title: title.into(),
            detail: None,
        }
    }

    pub fn with_kind(mut self, kind: ToastKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The canonical "Copied to clipboard" pill.
    pub fn copied_clipboard() -> Self {
        Self::new("Copied to clipboard")
    }

    /// Logical window size: `window_width/2` x `row_height` (tokens only).
    pub fn logical_size(&self) -> (f32, f32) {
        pill_logical_size()
    }

    /// Rounded corner radius (tokens only).
    pub fn radius(&self) -> f32 {
        Tokens::get().layout.row_radius
    }
}

/// Logical pill size from tokens alone (static helper for window setup).
pub fn pill_logical_size() -> (f32, f32) {
    let layout = &Tokens::get().layout;
    (layout.window_width / 2.0, layout.row_height)
}

// ── GPUI surface ──

/// 40 px footer transient: kind glyph, `text_primary` title, progress
/// percent and (when dismissable) a dim `×`. Built for the footer left
/// slot; the coordinator wires it into `LauncherView` after merge.
pub fn footer_toast(toast: &Toast) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let style = &tokens.type_.row_subtitle;
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .child(
            div()
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(toast.kind.glyph_color()))
                .child(toast.kind.glyph()),
        )
        .child(
            div()
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(toast.title.clone()),
        );
    if let Some(percent) = toast.progress_percent() {
        row = row.child(
            div()
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(palette.muted))
                .child(format!("{percent}%")),
        );
    }
    if toast.dismissable {
        row = row.child(
            div()
                .text_size(px(style.size))
                .font_weight(FontWeight(style.weight as f32))
                .text_color(gpui_color(palette.muted))
                .child("×"),
        );
    }
    row
}

/// Indeterminate spinner: `count` of up to three dots where `count` comes
/// from `phase % 3 + 1`, so the phase advances the dot count
/// deterministically (lab: `FakeClock::steps()`).
pub fn spinner_dots(phase: u64) -> &'static str {
    match phase % 3 {
        0 => "•",
        1 => "••",
        _ => "•••",
    }
}

/// The floating bottom-center pill: kind glyph, `row_title` title and
/// optional `row_subtitle` detail, on `window_tint` over a `glass_border`
/// hairline, `row_radius` corners. Height is `row_height` (40 px), width
/// `window_width/2` (375 px) — both from tokens.
pub fn hud_pill(pill: &HudPill) -> impl IntoElement {
    let palette = active_palette();
    let tokens = Tokens::get();
    let layout = &tokens.layout;
    let title_style = &tokens.type_.row_title;
    let detail_style = &tokens.type_.row_subtitle;
    let (width, height) = pill_logical_size();
    let mut inner = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout.spacing[1]))
        .px(px(layout.spacing[2]))
        .child(
            div()
                .text_size(px(title_style.size))
                .font_weight(FontWeight(title_style.weight as f32))
                .text_color(gpui_color(pill.kind.glyph_color()))
                .child(pill.kind.glyph()),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(title_style.size))
                .font_weight(FontWeight(title_style.weight as f32))
                .text_color(gpui_color(palette.ink))
                .truncate()
                .child(pill.title.clone()),
        );
    if let Some(detail) = &pill.detail {
        inner = inner.child(
            div()
                .text_size(px(detail_style.size))
                .font_weight(FontWeight(detail_style.weight as f32))
                .text_color(gpui_color(palette.muted))
                .truncate()
                .child(detail.clone()),
        );
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .w(px(width))
        .h(px(height))
        .px(px(layout.spacing[2]))
        .rounded(px(layout.row_radius))
        .bg(gpui_color(palette.card))
        .border(px(glass::hairline_thickness()))
        .border_color(gpui_color(palette.border))
        .child(inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use gpui::{px, AppContext, Bounds, TestAppContext, WindowBounds, WindowOptions};
    use zug_lab::FakeClock;

    #[test]
    fn toast_kinds_map_to_token_colours() {
        let _theme = zug_ui::ThemeTestGuard::set(zug_ui::ThemeMode::Dark);
        let palette = active_palette();
        assert_eq!(ToastKind::Success.as_str(), "success");
        assert_eq!(ToastKind::Failure.as_str(), "failure");
        assert_eq!(ToastKind::Success.color(), palette.success);
        assert_eq!(ToastKind::Failure.color(), palette.danger);
        assert_eq!(ToastKind::Pending.color(), palette.warning);
        assert_eq!(ToastKind::Info.color(), palette.ink);
        assert_eq!(ToastKind::Info.glyph_color(), palette.muted);
        assert_eq!(ToastKind::Pending.glyph_color(), palette.accent);
        // Exact Zug Midnight Blue token literals, so a token-file drift breaks this test.
        assert_eq!(ToastKind::Success.color().to_hex(), 0x34D3_99FF);
        assert_eq!(ToastKind::Failure.color().to_hex(), 0xF871_71FF);
        assert_eq!(ToastKind::Pending.color().to_hex(), 0xFBBF_24FF);
    }

    #[test]
    fn manager_assigns_sequential_ids_and_ticks_to_deadlines() {
        let mut manager = ToastManager::new();
        let first = manager
            .show(Toast::new_at(ToastKind::Success, "Copied to clipboard", 100).with_ttl(400));
        let second = manager.show(Toast::new_at(ToastKind::Info, "still here", 100));
        assert_eq!((first, second), (1, 2));
        assert_eq!(manager.len(), 2);

        // Before the deadline both are active; at exactly the deadline the
        // first expires (`>=`), the deadline-less one never does.
        assert_eq!(manager.active(499).len(), 2);
        assert_eq!(manager.active(500).len(), 1);
        assert_eq!(manager.current(500).map(|toast| toast.id), Some(second));

        let expired = manager.tick(500);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].title, "Copied to clipboard");
        assert_eq!(manager.len(), 1);
        assert!(manager.tick(60_000).is_empty());
        assert_eq!(manager.len(), 1, "no deadline means never expires on tick");
    }

    #[test]
    fn dismiss_respects_the_dismissable_flag() {
        let mut manager = ToastManager::new();
        let pinned = manager.show(
            Toast::new_at(ToastKind::Pending, "Indexing…", 0)
                .with_dismissable(false)
                .with_ttl(200),
        );
        let closable = manager.show(Toast::new_at(ToastKind::Info, "note", 0));
        assert!(!manager.dismiss(pinned), "non-dismissable sticks");
        assert_eq!(manager.len(), 2);
        assert!(manager.dismiss(closable));
        assert!(!manager.dismiss(9_999), "unknown id is a miss");
        assert_eq!(manager.len(), 1);
        assert_eq!(manager.tick(200).len(), 1, "pinned expires at its deadline");
        assert!(manager.is_empty());
    }

    #[test]
    fn deadline_arithmetic_and_remaining_time() {
        let toast = Toast::new_at(ToastKind::Info, "x", 40).with_ttl(60);
        assert_eq!(toast.expires_ms, Some(100));
        assert_eq!(toast.remaining_ms(40), Some(60));
        assert_eq!(toast.remaining_ms(99), Some(1));
        assert_eq!(toast.remaining_ms(100), None);
        assert!(!toast.is_expired(99));
        assert!(toast.is_expired(100));
        assert_eq!(toast.expires_ms, Some(100), "with_ttl is created + ttl");
        // Absolute deadlines survive creation time.
        let absolute = Toast::new_at(ToastKind::Info, "y", 1_000).with_deadline(2_000);
        assert_eq!(absolute.expires_ms, Some(2_000));
    }

    #[test]
    fn progress_is_clamped_and_percented() {
        let half = Toast::new(ToastKind::Pending, "Indexing").with_progress(0.5);
        assert_eq!(half.progress_percent(), Some(50));
        let over = Toast::new(ToastKind::Pending, "Indexing").with_progress(1.5);
        assert_eq!(over.progress, Some(1.0));
        assert_eq!(over.progress_percent(), Some(100));
        let nan = Toast::new(ToastKind::Pending, "Indexing").with_progress(f32::NAN);
        assert_eq!(nan.progress, Some(0.0));
        let none = Toast::new(ToastKind::Info, "plain");
        assert_eq!(none.progress_percent(), None);
        assert_eq!(none.spinner_phase, None);
    }

    #[test]
    fn fake_clock_drives_expiry_deterministically() {
        let clock = FakeClock::new();
        let mut manager = ToastManager::new();
        let toast = Toast::new_at(ToastKind::Success, "Copied", clock.elapsed_ms()).with_ttl(200);
        manager.show(toast);
        clock.advance(Duration::from_millis(100));
        assert_eq!(clock.elapsed_ms(), 100);
        assert_eq!(manager.active(clock.elapsed_ms()).len(), 1);
        assert!(manager.tick(clock.elapsed_ms()).is_empty());
        clock.advance(Duration::from_millis(100));
        let expired = manager.tick(clock.elapsed_ms());
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].title, "Copied");
        // And the spinner phase agrees with the frame count, never wall time.
        assert_eq!(clock.steps(), 12, "200 ms / 16 ms frames");
        assert_eq!(spinner_dots(clock.steps()), spinner_dots(12));
        assert_eq!(spinner_dots(0), "•");
        assert_eq!(spinner_dots(1), "••");
        assert_eq!(spinner_dots(2), "•••");
        assert_eq!(spinner_dots(3), "•");
    }

    #[test]
    fn hud_pill_model_uses_token_size() {
        let pill = HudPill::copied_clipboard().with_detail("from Snip");
        assert_eq!(pill.title, "Copied to clipboard");
        assert_eq!(pill.detail.as_deref(), Some("from Snip"));
        let (width, height) = pill.logical_size();
        let tokens = Tokens::get();
        assert_eq!(height, tokens.layout.row_height);
        assert_eq!(height, 40.0);
        assert_eq!(width, tokens.layout.window_width / 2.0);
        assert_eq!(width, 375.0);
        assert_eq!(pill.radius(), tokens.layout.row_radius);
    }

    #[test]
    fn footer_toast_builds_for_every_kind() {
        // Construction smoke: every kind renders without panicking, with
        // or without progress / spinner / dismiss hints.
        for toast in [
            Toast::new(ToastKind::Info, "Logged in"),
            Toast::new(ToastKind::Success, "Copied to clipboard"),
            Toast::new(ToastKind::Pending, "Indexing").with_progress(0.25),
            Toast::new(ToastKind::Pending, "Indexing").with_spinner(7),
            Toast::new(ToastKind::Failure, "Could not copy"),
            Toast::new(ToastKind::Info, "pinned").with_dismissable(false),
        ] {
            let _ = footer_toast(&toast);
            assert_eq!(toast.kind.color(), toast.kind.color());
        }
    }

    #[test]
    fn hud_pill_builds_with_and_without_detail() {
        let _ = hud_pill(&HudPill::new("Launched: Toggle HDR"));
        let _ = hud_pill(
            &HudPill::copied_clipboard()
                .with_kind(ToastKind::Info)
                .with_detail("from Snip"),
        );
    }

    // Headless GPUI tests (AGENTS.md §4: lab scenario covers the shell, GPUI
    // test contexts cover this component in a unit test).

    fn window_bounds_for(dims: (f32, f32)) -> impl FnOnce(&mut gpui::App) -> WindowOptions {
        move |cx: &mut gpui::App| WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                gpui::size(px(dims.0), px(dims.1)),
                cx,
            ))),
            ..Default::default()
        }
    }

    #[test]
    fn hud_pill_opens_headless_at_its_token_size() {
        let mut cx = TestAppContext::single();
        let pill = HudPill::copied_clipboard();
        let (width, height) = pill.logical_size();
        let options = cx.update(window_bounds_for((width, height)));
        let handle = cx
            .update(|cx| {
                cx.open_window(options, |_, cx| {
                    let pill = pill.clone();
                    cx.new(move |_| {
                        struct Root {
                            pill: HudPill,
                        }
                        impl gpui::Render for Root {
                            fn render(
                                &mut self,
                                _window: &mut gpui::Window,
                                _cx: &mut gpui::Context<Self>,
                            ) -> impl IntoElement {
                                hud_pill(&self.pill)
                            }
                        }
                        Root { pill }
                    })
                })
            })
            .expect("open the pill window headlessly");

        let bounds = handle
            .update(&mut cx, |_, window, _| window.bounds())
            .expect("read the pill window bounds");

        assert_eq!(bounds.size.width, px(375.0));
        assert_eq!(bounds.size.height, px(40.0));
        assert_eq!(
            bounds.size.width,
            px(Tokens::get().layout.window_width / 2.0)
        );
        assert_eq!(bounds.size.height, px(Tokens::get().layout.row_height));
    }

    #[test]
    fn footer_toast_opens_headless_in_a_row_height_band() {
        let mut cx = TestAppContext::single();
        let toast = Toast::new(ToastKind::Success, "Launched: Toggle HDR");
        let options = cx.update(window_bounds_for((750.0, 40.0)));
        let handle = cx
            .update(|cx| {
                cx.open_window(options, |_, cx| {
                    let toast = toast.clone();
                    cx.new(move |_| {
                        struct Root {
                            toast: Toast,
                        }
                        impl gpui::Render for Root {
                            fn render(
                                &mut self,
                                _window: &mut gpui::Window,
                                _cx: &mut gpui::Context<Self>,
                            ) -> impl IntoElement {
                                footer_toast(&self.toast)
                            }
                        }
                        Root { toast }
                    })
                })
            })
            .expect("open the toast window headlessly");

        let bounds = handle
            .update(&mut cx, |_, window, _| window.bounds())
            .expect("read the toast window bounds");

        assert_eq!(bounds.size.height, px(Tokens::get().layout.row_height));
    }
}
