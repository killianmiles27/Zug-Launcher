//! CORE-09 — open / close animations and reduced-motion gating.
//!
//! All timing and curve constants are loaded from `zug_ui::Tokens::motion`
//! (`docs/spec/design-tokens.toml` `[motion]`), never hard-coded:
//!
//! * **Open** — `open_ms = 110` ms fade (`alpha 0 -> 1`) + scale
//!   `open_scale_from = 0.98 -> 1.0`, cubic ease-out (`1 - (1 - t)^3`).
//!   [`open_alpha`]/[`open_scale`] are pure functions of `elapsed_ms`.
//! * **Close** — `close_ms = 80` ms fade (`alpha 1 -> 0`) + reverse scale
//!   `1.0 -> 0.98` ([`close_alpha`]/[`close_scale`]).
//! * **Selection highlight** — [`SelectionAnimator`] slides the active row's
//!   vertical `y` with a spring (`selection_spring = { stiffness = 500,
//!   damping = 40 }`), integrating in 60 Hz frames so any `advance`
//!   sequence summing to the same total passes through identical frames.
//! * **Compact -> expanded reveal** — `compact_expand_ms = 180` ms travel
//!   (see [`window_mode::HeightAnimator`]) + `list_fade_delay_ms = 50` ms
//!   before row 0 fades, with the remaining travel shared out as the row
//!   stagger ([`row_fade_delay_ms`]) so the whole list is opaque when the
//!   travel ends.
//! * **Specular rim sweep** — `rim_sweep_ms = 450`, `rim_sweep_opacity =
//!   0.06`, off by default behind a settings toggle
//!   ([`rim_sweep_enabled`] is `false`).
//!
//! [`LiveMotion`] is the one clock the desktop shell paints from: it holds the
//! close glide, the compact ↔ expanded travel, the selection slide and the
//! open rim sweep, and every method takes an explicit `now_ms` plus an
//! `animate` flag. `animate == false` (lab, reduced motion) makes every clock
//! snap, so lab captures and `ui-lint` stay exactly as deterministic as before.
//! Nothing here reads the wall clock either: the caller supplies `now_ms`.
//!
//! **Reduced motion & lab mode.** Motion is allowed only when *both* the
//! in-app `reduce_motion` setting is off *and* Windows says client-area
//! animations are on. The platform half lives in
//! [`zug_platform::appearance::client_area_animations_enabled`]
//! (`SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`, dry-run/test
//! override supported); [`system_animations_enabled`] is this crate's
//! wrapper over it. [`is_reduced_motion`] combines the two sources.
//! [`should_animate`] is `false` when reduced motion is on *or* when the
//! fake clock is in use (`ZugMode::Lab` — the lab `FakeClock` must be
//! stepped explicitly to see intermediate frames); the `*_at` helpers then
//! snap to `t = 1.0`. Nothing here reads the wall clock: every function
//! takes an explicit `elapsed_ms`, so lab and unit tests step time
//! deterministically. [`needs_tick`] is `false` when idle or hidden, so
//! no background ticks run while the launcher is idle (idle CPU/GPU 0%).

use zug_ui::Tokens;

use crate::window_mode::HeightAnimator;

// ── Token accessors (the only way to read a value) ──

/// Open duration from `[motion].open_ms` (110 ms).
pub fn open_duration_ms() -> u32 {
    Tokens::get().motion.open_ms
}

/// Close duration from `[motion].close_ms` (80 ms).
pub fn close_duration_ms() -> u32 {
    Tokens::get().motion.close_ms
}

/// Open scale start from `[motion].open_scale_from` (0.98).
pub fn open_scale_from() -> f32 {
    Tokens::get().motion.open_scale_from
}

/// Compact -> expanded travel from `[motion].compact_expand_ms` (180 ms).
pub fn expand_duration_ms() -> u32 {
    Tokens::get().motion.compact_expand_ms
}

/// List fade-in delay from `[motion].list_fade_delay_ms` (50 ms).
pub fn list_fade_delay_ms() -> u32 {
    Tokens::get().motion.list_fade_delay_ms
}

/// Spring stiffness from `[motion].selection_spring` (500).
pub fn spring_stiffness() -> f32 {
    Tokens::get().motion.selection_spring.stiffness
}

/// Spring damping from `[motion].selection_spring` (40).
pub fn spring_damping() -> f32 {
    Tokens::get().motion.selection_spring.damping
}

/// Rim sweep duration from `[motion].rim_sweep_ms` (450 ms).
pub fn rim_sweep_duration_ms() -> u32 {
    Tokens::get().motion.rim_sweep_ms
}

/// Rim sweep strength from `[motion].rim_sweep_opacity` (0.06).
pub fn rim_sweep_opacity() -> f32 {
    Tokens::get().motion.rim_sweep_opacity
}

/// Whether the one-time specular rim sweep on open runs. Off by default
/// (design note): the layer builder exists so enabling it later is
/// wiring, not design.
pub fn rim_sweep_enabled() -> bool {
    false
}

/// One animation frame at 60 Hz, in virtual milliseconds
/// (`zug_lab::clock::FRAME_STEP`).
pub const ANIMATION_FRAME_MS: u64 = 16;

// ── Zug mode ──

/// Where animation time comes from: a live window (wall clock, stepped by
/// the compositor) or lab (`FakeClock`, stepped explicitly).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ZugMode {
    /// Real launcher: wall time, animations run.
    #[default]
    Live,
    /// Lab: `FakeClock` only moves when the lab steps it; animations
    /// snap to `t = 1.0` unless time is stepped explicitly.
    Lab,
}

impl ZugMode {
    /// `true` when this is a lab instance (`FakeClock` in use).
    pub fn is_lab(&self) -> bool {
        *self == Self::Lab
    }

    /// `true` when this is the live launcher.
    pub fn is_live(&self) -> bool {
        *self == Self::Live
    }

    /// Mode from a lab flag (`true` = lab).
    pub fn from_lab_flag(lab: bool) -> Self {
        if lab {
            Self::Lab
        } else {
            Self::Live
        }
    }

    /// Mode from a fake-clock flag (`true` = fake clock in use).
    pub fn from_fake_clock(fake: bool) -> Self {
        Self::from_lab_flag(fake)
    }
}

// ── Easing ──

/// Cubic ease-out `1 - (1-t)^3` for `t` in `0.0..=1.0`.
///
/// Clamps out-of-range input (NaN counts as `0.0`), so every helper built
/// on it is total: open/close curves, row fades and rim sweeps.
pub fn ease_out_cubic(t: f32) -> f32 {
    if t.is_nan() {
        return 0.0;
    }
    let t = t.clamp(0.0, 1.0);
    let remaining = 1.0 - t;
    1.0 - remaining * remaining * remaining
}

/// Linear progress `elapsed_ms / duration`, clamped to `0.0..=1.0`.
fn progress_of(elapsed_ms: u64, duration_ms: u32) -> f32 {
    if duration_ms == 0 {
        return 1.0;
    }
    (elapsed_ms as f32 / duration_ms as f32).clamp(0.0, 1.0)
}

// ── Open / close ──

/// Open alpha after `elapsed_ms` (`0.0` at 0, `1.0` at/after
/// [`open_duration_ms`]).
pub fn open_alpha(elapsed_ms: u64) -> f32 {
    ease_out_cubic(progress_of(elapsed_ms, open_duration_ms()))
}

/// Open scale after `elapsed_ms` (`open_scale_from` at 0, `1.0` at/after
/// [`open_duration_ms`]).
pub fn open_scale(elapsed_ms: u64) -> f32 {
    let start = open_scale_from();
    start + (1.0 - start) * ease_out_cubic(progress_of(elapsed_ms, open_duration_ms()))
}

/// Close alpha after `elapsed_ms` (`1.0` at 0, `0.0` at/after
/// [`close_duration_ms`]).
pub fn close_alpha(elapsed_ms: u64) -> f32 {
    1.0 - ease_out_cubic(progress_of(elapsed_ms, close_duration_ms()))
}

/// Close scale after `elapsed_ms` (`1.0` at 0, `open_scale_from` at/after
/// [`close_duration_ms`]).
pub fn close_scale(elapsed_ms: u64) -> f32 {
    let start = open_scale_from();
    1.0 - (1.0 - start) * ease_out_cubic(progress_of(elapsed_ms, close_duration_ms()))
}

/// The open scale (`open_scale_from` → 1) expressed as an inset glide in
/// logical px: [`GLIDE_PX`] at `t = 0`, `0` at `t = 1`. GPUI 0.2.2 has no
/// `div` transform, so the shell paints the scale as this inset instead.
pub const GLIDE_PX: f32 = 6.0;

/// Inset glide in px for a paint scale (`0.97` → 6 px, `1.0` → 0 px).
pub fn glide_for_scale(scale: f32) -> f32 {
    let span = (1.0 - open_scale_from()).max(f32::EPSILON);
    ((1.0 - scale) / span) * GLIDE_PX
}

/// Open glide in px after `elapsed_ms` ([`GLIDE_PX`] at 0, `0` at/after
/// [`open_duration_ms`]).
pub fn open_glide(elapsed_ms: u64) -> f32 {
    glide_for_scale(open_scale(elapsed_ms))
}

/// Close glide in px after `elapsed_ms` (`0` at 0, [`GLIDE_PX`] at/after
/// [`close_duration_ms`]): the reverse of [`open_glide`].
pub fn close_glide(elapsed_ms: u64) -> f32 {
    glide_for_scale(close_scale(elapsed_ms))
}

// ── Reduced-motion gate ──

/// Whether Windows says client-area animations are shown, via the
/// platform wrapper over `SystemParametersInfoW`.
///
/// Dry-run (lab) records the query intent and returns the default/test
/// override — see `zug_platform::appearance`.
pub fn system_animations_enabled() -> bool {
    zug_platform::appearance::client_area_animations_enabled().enabled
}

/// Reduced motion when the in-app setting is on *or* Windows turned
/// animations off (`SPI_GETCLIENTAREAANIMATION == false`).
pub fn is_reduced_motion(config_reduce_motion: bool, animations_enabled: bool) -> bool {
    config_reduce_motion || !animations_enabled
}

/// Reduced motion for the current process under `config_reduce_motion`,
/// querying the platform wrapper live.
pub fn current_reduced_motion(config_reduce_motion: bool) -> bool {
    is_reduced_motion(config_reduce_motion, system_animations_enabled())
}

/// Whether motion should animate at all: `false` under reduced motion or
/// under a fake clock (`ZugMode::Lab`), in which case every animation
/// snaps to its settled value. Both force `t = 1.0`.
pub fn should_animate(reduced_motion: bool, fake_clock: bool) -> bool {
    !(reduced_motion || fake_clock)
}

/// Whether the mode animates: live + motion allowed.
pub fn mode_animated(mode: ZugMode, reduced_motion: bool) -> bool {
    should_animate(reduced_motion, mode.is_lab())
}

/// Whether an animation row should request another frame: only when the
/// launcher is visible and the animation has not settled. `false` when
/// idle or hidden — zero background ticks while idle.
pub fn needs_tick(visible: bool, settled: bool) -> bool {
    visible && !settled
}

/// Open alpha that snaps to `1.0` when motion is reduced or a fake clock
/// is in use; otherwise the eased curve at `elapsed_ms`.
pub fn open_alpha_at(elapsed_ms: u64, reduced_motion: bool, fake_clock: bool) -> f32 {
    if should_animate(reduced_motion, fake_clock) {
        open_alpha(elapsed_ms)
    } else {
        1.0
    }
}

/// Open scale that snaps to `1.0` when motion is reduced or a fake clock
/// is in use; otherwise the eased curve at `elapsed_ms`.
pub fn open_scale_at(elapsed_ms: u64, reduced_motion: bool, fake_clock: bool) -> f32 {
    if should_animate(reduced_motion, fake_clock) {
        open_scale(elapsed_ms)
    } else {
        1.0
    }
}

/// Close alpha that snaps to `0.0` when motion is reduced or a fake clock
/// is in use; otherwise the eased curve at `elapsed_ms`.
pub fn close_alpha_at(elapsed_ms: u64, reduced_motion: bool, fake_clock: bool) -> f32 {
    if should_animate(reduced_motion, fake_clock) {
        close_alpha(elapsed_ms)
    } else {
        0.0
    }
}

/// Close scale that snaps to `open_scale_from` when motion is reduced or
/// a fake clock is in use; otherwise the eased curve at `elapsed_ms`.
pub fn close_scale_at(elapsed_ms: u64, reduced_motion: bool, fake_clock: bool) -> f32 {
    if should_animate(reduced_motion, fake_clock) {
        close_scale(elapsed_ms)
    } else {
        open_scale_from()
    }
}

// ── Compact -> expanded row stagger ──

/// Milliseconds of stagger the rows may share before the travel is over.
///
/// The reveal is the window travel ([`expand_duration_ms`], 180 ms): row 0
/// waits [`list_fade_delay_ms`], then fades over [`open_duration_ms`]. Anything
/// left over is the budget the per-row stagger may spend — 20 ms with the
/// shipped tokens — so the last row is opaque exactly when the window settles
/// instead of hundreds of milliseconds later.
pub fn row_stagger_budget_ms() -> u64 {
    u64::from(expand_duration_ms())
        .saturating_sub(u64::from(list_fade_delay_ms()))
        .saturating_sub(u64::from(open_duration_ms()))
}

/// Delay before row `row_index` of `rows` starts fading in, in ms.
///
/// [`row_stagger_budget_ms`] is spread evenly over the list (`row / (rows-1)`),
/// so the whole stagger always fits the travel whatever the row count: with 20
/// rows the last one starts ~1 ms after row 0, with 40 rows ~0.5 ms, and both
/// are opaque at [`expand_duration_ms`]. A short list (`rows <= 1`) gets the
/// plain [`list_fade_delay_ms`].
pub fn row_fade_delay_ms(row_index: usize, rows: usize) -> u64 {
    let base = u64::from(list_fade_delay_ms());
    let budget = row_stagger_budget_ms();
    if rows <= 1 || budget == 0 {
        return base;
    }
    let last = (rows - 1) as u64;
    let index = (row_index as u64).min(last);
    base + budget * index / last
}

/// Fade for list row `row_index` of `rows` after `elapsed_ms` of expansion
/// travel.
///
/// The row waits [`row_fade_delay_ms`], then fades with ease-out over the open
/// duration, so every row of every list is opaque by [`expand_duration_ms`].
/// Reduced/fake snaps every row to `1.0`.
pub fn row_alpha(
    row_index: usize,
    rows: usize,
    elapsed_ms: u64,
    reduced_motion: bool,
    fake_clock: bool,
) -> f32 {
    if !should_animate(reduced_motion, fake_clock) {
        return 1.0;
    }
    let delay = row_fade_delay_ms(row_index, rows);
    if elapsed_ms < delay {
        return 0.0;
    }
    ease_out_cubic(progress_of(elapsed_ms - delay, open_duration_ms()))
}

// ── Rim sweep ──

/// Rim sweep progress `0.0..=1.0` after `elapsed_ms` of the open sweep.
/// Snaps to `1.0` when reduced/fake (the sweep is a one-time light pass;
/// reduced motion skips it entirely).
pub fn rim_sweep_progress(elapsed_ms: u64, reduced_motion: bool, fake_clock: bool) -> f32 {
    if !should_animate(reduced_motion, fake_clock) {
        return 1.0;
    }
    ease_out_cubic(progress_of(elapsed_ms, rim_sweep_duration_ms()))
}

// ── Selection slide spring ──

/// Vertical `y` (px) of the highlight for row `index`.
pub fn y_for_row(index: usize) -> f32 {
    index as f32 * Tokens::get().layout.row_height
}

/// Deterministic spring between two row `y` offsets, driven entirely by
/// explicit virtual time. Nothing here reads the wall clock; the same
/// `advance` sequence always yields bit-identical offsets. Snaps to
/// `to` when reduced motion is on or a fake clock is in use, or once
/// `expand_duration_ms` of virtual time has passed (the tail is cut, so
/// every slide takes at most 180 ms and no ticks run while settled).
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionAnimator {
    from: f32,
    to: f32,
    reduced_motion: bool,
    fake_clock: bool,
    velocity: f32,
    y: f32,
    elapsed_ms: u64,
}

impl SelectionAnimator {
    /// An animator from `from` to `to` px (typical `y_for_row(a)` ->
    /// `y_for_row(b)`). `reduced_motion` and `fake_clock` both force a snap.
    pub fn new(from: f32, to: f32, reduced_motion: bool, fake_clock: bool) -> Self {
        let instant = reduced_motion || fake_clock;
        Self {
            from,
            to,
            reduced_motion,
            fake_clock,
            velocity: 0.0,
            y: if instant { to } else { from },
            elapsed_ms: if instant {
                u64::from(expand_duration_ms())
            } else {
                0
            },
        }
    }

    /// An animated animator (motion allowed, real clock).
    pub fn animated(from: f32, to: f32) -> Self {
        Self::new(from, to, false, false)
    }

    /// An animator that snaps to `to` immediately.
    pub fn instant(from: f32, to: f32) -> Self {
        Self::new(from, to, true, false)
    }

    /// An animator sliding between row `from_row` and `to_row`.
    pub fn for_rows(
        from_row: usize,
        to_row: usize,
        reduced_motion: bool,
        fake_clock: bool,
    ) -> Self {
        Self::new(
            y_for_row(from_row),
            y_for_row(to_row),
            reduced_motion,
            fake_clock,
        )
    }

    /// Start offset of this travel.
    pub fn from(&self) -> f32 {
        self.from
    }

    /// End offset of this travel.
    pub fn to(&self) -> f32 {
        self.to
    }

    /// Current offset in px.
    pub fn y(&self) -> f32 {
        self.y
    }

    /// Virtual milliseconds spent on this travel.
    pub fn elapsed_ms(&self) -> u64 {
        self.elapsed_ms
    }

    /// Spring velocity (px/s), exposed for tests.
    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    /// `true` when this animator snaps instead of animating.
    pub fn is_instant(&self) -> bool {
        self.reduced_motion || self.fake_clock
    }

    /// `true` once the offset equals the target with no velocity left, or
    /// `expand_duration_ms` of virtual time has passed.
    pub fn is_settled(&self) -> bool {
        (self.y == self.to && self.velocity == 0.0)
            || self.elapsed_ms >= u64::from(expand_duration_ms())
    }

    /// Advances the slide by `delta_ms` of virtual time (sub-stepped at
    /// 60 Hz frames) and returns the new offset. `advance(0)` never
    /// moves an animated animator.
    pub fn advance(&mut self, delta_ms: u64) -> f32 {
        if self.is_instant() {
            self.y = self.to;
            self.velocity = 0.0;
            return self.y;
        }
        let mut remaining = delta_ms;
        while remaining > 0 {
            let step = remaining.min(ANIMATION_FRAME_MS);
            let dt = step as f32 / 1000.0;
            let acceleration =
                spring_stiffness() * (self.to - self.y) - spring_damping() * self.velocity;
            self.velocity += acceleration * dt;
            self.y += self.velocity * dt;
            self.elapsed_ms += step;
            remaining -= step;
            if self.elapsed_ms >= u64::from(expand_duration_ms()) {
                self.y = self.to;
                self.velocity = 0.0;
                self.elapsed_ms = u64::from(expand_duration_ms());
                break;
            }
        }
        self.y
    }
}

/// Pure offset for a slide after `elapsed_ms` of virtual time. Same
/// result as constructing a [`SelectionAnimator`] and advancing once.
pub fn y_at(from: f32, to: f32, elapsed_ms: u64, reduced_motion: bool, fake_clock: bool) -> f32 {
    SelectionAnimator::new(from, to, reduced_motion, fake_clock).advance(elapsed_ms)
}

// ── Live desktop motion ──

/// What the desktop shell paints on one frame of live motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionFrame {
    /// Root opacity: the open fade and the close fade, whichever is lower.
    /// `1.0` when settled.
    pub opacity: f32,
    /// Reverse glide in px ([`close_glide`]). `0.0` when settled.
    pub glide: f32,
    /// Shell height while a compact ↔ expanded travel is in flight.
    /// `None` once the travel settled (the shell paints the token height).
    pub height: Option<f32>,
    /// Milliseconds since an expansion started, while the result rows are
    /// still fading in (`row_alpha` / [`list_fade_delay_ms`]).
    pub list_fade_ms: Option<u64>,
    /// Selection pill top inside the row band while the highlight slides
    /// (see [`y_for_row`]). `None` when the highlight rides the row itself.
    pub selection_y: Option<f32>,
    /// Milliseconds since the open started, while the specular rim sweep
    /// runs. `None` once it finished: the settled shell paints nothing.
    pub rim_ms: Option<u64>,
    /// The close glide finished on this frame: clear shell state and hide
    /// the window now. Reported exactly once.
    pub close_finished: bool,
    /// This frame still needs another animation frame. `false` once every
    /// clock settled, which is what keeps idle GPU/CPU at zero frames.
    pub wants_frame: bool,
}

impl MotionFrame {
    /// The settled frame: opacity 1, nothing moving, no frame wanted.
    pub fn settled() -> Self {
        Self {
            opacity: 1.0,
            glide: 0.0,
            height: None,
            list_fade_ms: None,
            selection_y: None,
            rim_ms: None,
            close_finished: false,
            wants_frame: false,
        }
    }
}

impl Default for MotionFrame {
    fn default() -> Self {
        Self::settled()
    }
}

/// Everything one frame of live motion depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameRequest {
    /// Wall milliseconds since the view was created (monotonic).
    pub now_ms: u64,
    /// Live motion allowed: desktop mode and reduced motion off. `false`
    /// snaps every clock (lab, reduced motion).
    pub animate: bool,
    /// The root list's selection index.
    pub selection: usize,
    /// Row count the pill may travel over; `0` (no list, a sub-view, a
    /// calculator card) snaps the highlight instead of sliding it.
    pub rows: usize,
    /// Shell height the effective window mode wants right now
    /// (`window_mode::target_height`).
    pub target_height: f32,
}

/// An in-flight close: the wall time it started at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CloseTravel {
    start_ms: u64,
}

/// An in-flight compact ↔ expanded travel.
#[derive(Clone, Debug, PartialEq)]
struct HeightTravel {
    animator: HeightAnimator,
    start_ms: u64,
    /// `true` when this travel grows the shell (the rows fade in).
    expanding: bool,
}

/// An in-flight selection slide.
#[derive(Clone, Debug, PartialEq)]
struct SelectionTravel {
    animator: SelectionAnimator,
    start_ms: u64,
    to_row: usize,
}

/// Heights closer than this are the same height (`0.5` px, well under the
/// 4 px layout grid, so it can never hide a real travel).
const HEIGHT_EPSILON: f32 = 0.5;

/// The four live-motion clocks the desktop shell paints (CORE-07 / CORE-09).
///
/// One `frame` call per render advances whatever is in flight, and
/// [`MotionFrame::wants_frame`] is `false` the moment everything settled —
/// the shell then requests no animation frame, which is what keeps the idle
/// launcher at zero frames. Lab and reduced motion (`animate == false`) snap
/// every clock, so a capture can never land on an intermediate frame.
///
/// The clocks are started by [`Self::begin_open`], [`Self::begin_close`] and
/// [`Self::cancel_close`] (the view's own events) and are otherwise pure
/// functions of `now_ms`, the selection and the target height.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveMotion {
    /// Close glide in flight.
    close: Option<CloseTravel>,
    /// Compact ↔ expanded travel in flight.
    height: Option<HeightTravel>,
    /// The height the shell last painted when nothing was in flight.
    painted_height: f32,
    /// Selection slide in flight.
    selection: Option<SelectionTravel>,
    /// Last selection index this clock saw (a change starts a slide).
    last_selection: usize,
    /// Expansion clock start, while rows are still fading in.
    list_fade: Option<u64>,
    /// Open clock start, while the specular rim sweep runs.
    rim: Option<u64>,
}

impl LiveMotion {
    /// A settled clock whose shell already paints `settled_height`.
    pub fn new(settled_height: f32) -> Self {
        Self {
            close: None,
            height: None,
            painted_height: settled_height,
            selection: None,
            last_selection: 0,
            list_fade: None,
            rim: None,
        }
    }

    /// The height the shell paints with no travel in flight.
    pub fn painted_height(&self) -> f32 {
        self.painted_height
    }

    /// `true` while the close glide is still painting.
    pub fn is_closing(&self) -> bool {
        self.close.is_some()
    }

    /// `true` while a compact ↔ expanded travel is in flight (the OS clip
    /// must stay off it, or the travel would be cropped mid-frame).
    pub fn height_in_flight(&self) -> bool {
        self.height.is_some()
    }

    /// A show started: drop any close glide and start the rim sweep when
    /// motion is allowed.
    pub fn begin_open(&mut self, now_ms: u64, animate: bool) {
        self.close = None;
        self.rim = animate.then_some(now_ms);
    }

    /// A close was requested. Returns `true` when the 80 ms glide owns the
    /// hide (either newly started or already in flight — the caller must
    /// **not** clear state or set the hide flag yet; see
    /// [`MotionFrame::close_finished`]); `false` means close immediately
    /// (lab or reduced motion).
    pub fn begin_close(&mut self, now_ms: u64, animate: bool) -> bool {
        if !animate {
            self.close = None;
            return false;
        }
        if self.close.is_none() {
            self.close = Some(CloseTravel { start_ms: now_ms });
        }
        true
    }

    /// Re-opened mid-close: cancels the glide and starts the open curve
    /// again. Returns `true` when a close was actually cancelled.
    pub fn cancel_close(&mut self) -> bool {
        let cancelled = self.close.take().is_some();
        if cancelled {
            self.rim = None;
        }
        cancelled
    }

    /// Snap every clock to its settled value (hidden window, lab, reduced
    /// motion) with `target_height` as the painted height.
    pub fn reset(&mut self, target_height: f32) {
        self.close = None;
        self.height = None;
        self.selection = None;
        self.list_fade = None;
        self.rim = None;
        self.painted_height = target_height;
    }

    /// Advance every in-flight clock to `request.now_ms` and return what
    /// this frame paints.
    pub fn frame(&mut self, request: FrameRequest) -> MotionFrame {
        if !request.animate {
            self.reset(request.target_height);
            return MotionFrame::settled();
        }
        let mut frame = MotionFrame::settled();

        // ── Close glide (takes over the whole frame) ──
        if let Some(close) = self.close {
            let elapsed = request.now_ms.saturating_sub(close.start_ms);
            if elapsed >= u64::from(close_duration_ms()) {
                self.close = None;
                frame.opacity = 0.0;
                frame.glide = GLIDE_PX;
                frame.close_finished = true;
                return frame;
            }
            frame.opacity = close_alpha(elapsed);
            frame.glide = close_glide(elapsed);
            frame.wants_frame = true;
            return frame;
        }

        // ── Rim sweep ──
        if let Some(started) = self.rim {
            let elapsed = request.now_ms.saturating_sub(started);
            if elapsed >= u64::from(rim_sweep_duration_ms()) {
                self.rim = None;
            } else {
                frame.rim_ms = Some(elapsed);
                frame.wants_frame = true;
            }
        }

        // ── Compact ↔ expanded travel ──
        self.advance_height(&request, &mut frame);

        // ── Row fade-in, riding the expansion clock ──
        self.advance_list_fade(&request, &mut frame);

        // ── Selection slide ──
        self.advance_selection(&request, &mut frame);

        frame
    }

    /// Advances (or starts / retargets) the compact ↔ expanded travel.
    fn advance_height(&mut self, request: &FrameRequest, frame: &mut MotionFrame) {
        let target = request.target_height;
        if let Some(travel) = &mut self.height {
            if (travel.animator.to() - target).abs() >= HEIGHT_EPSILON {
                // Query toggled back mid-travel: continue from where the
                // shell is instead of jumping to the other end.
                let from = travel.animator.height();
                travel.animator = HeightAnimator::new(from, target, false, false);
                travel.start_ms = request.now_ms;
                travel.expanding = target > from;
                if travel.expanding {
                    self.list_fade = Some(request.now_ms);
                }
            }
        } else if (self.painted_height - target).abs() >= HEIGHT_EPSILON {
            let from = self.painted_height;
            self.height = Some(HeightTravel {
                animator: HeightAnimator::new(from, target, false, false),
                start_ms: request.now_ms,
                expanding: target > from,
            });
            if target > from {
                self.list_fade = Some(request.now_ms);
            }
        }
        let Some(mut travel) = self.height.take() else {
            self.painted_height = target;
            return;
        };
        let elapsed = request.now_ms.saturating_sub(travel.start_ms);
        let step = elapsed.saturating_sub(travel.animator.elapsed_ms());
        travel.animator.advance(step);
        if travel.animator.is_settled() {
            self.painted_height = travel.animator.to();
        } else {
            frame.height = Some(travel.animator.height());
            frame.wants_frame = true;
            self.height = Some(travel);
        }
    }

    /// Advances the row fade clock, clearing it once every row is opaque.
    ///
    /// The clock ends at the *last row's* delay plus one fade, which
    /// [`row_fade_delay_ms`] keeps inside [`expand_duration_ms`] — a long list
    /// no longer ticks (and visibly keeps filling in) after the window has
    /// finished expanding.
    fn advance_list_fade(&mut self, request: &FrameRequest, frame: &mut MotionFrame) {
        let Some(started) = self.list_fade else {
            return;
        };
        let elapsed = request.now_ms.saturating_sub(started);
        let done = row_fade_delay_ms(request.rows.saturating_sub(1), request.rows)
            + u64::from(open_duration_ms());
        if elapsed >= done {
            self.list_fade = None;
            return;
        }
        frame.list_fade_ms = Some(elapsed);
        frame.wants_frame = true;
    }

    /// Advances (or starts / retargets) the selection slide.
    fn advance_selection(&mut self, request: &FrameRequest, frame: &mut MotionFrame) {
        let selection = request.selection;
        let previous = self.last_selection;
        self.last_selection = selection;
        if request.rows == 0 || selection >= request.rows || previous >= request.rows {
            // No list to slide over (sub-view, empty list, a card row) or a
            // filtered list that shrank under the highlight: snap.
            self.selection = None;
            return;
        }
        if let Some(travel) = &mut self.selection {
            if travel.to_row != selection {
                // A second move mid-slide continues from the current y.
                travel.animator =
                    SelectionAnimator::new(travel.animator.y(), y_for_row(selection), false, false);
                travel.start_ms = request.now_ms;
                travel.to_row = selection;
            }
        } else if selection != previous {
            self.selection = Some(SelectionTravel {
                animator: SelectionAnimator::for_rows(previous, selection, false, false),
                start_ms: request.now_ms,
                to_row: selection,
            });
        }
        let Some(mut travel) = self.selection.take() else {
            return;
        };
        let elapsed = request.now_ms.saturating_sub(travel.start_ms);
        let step = elapsed.saturating_sub(travel.animator.elapsed_ms());
        travel.animator.advance(step);
        if travel.animator.is_settled() {
            return;
        }
        frame.selection_y = Some(travel.animator.y());
        frame.wants_frame = true;
        self.selection = Some(travel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use zug_lab::FakeClock;

    // `animations.rs` compiled into this crate: proves at compile time
    // that the module reads no wall-clock source. Needles are assembled
    // so their text never appears literally in this file.
    const SOURCE: &str = include_str!("animations.rs");

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() < 1e-5
    }

    #[test]
    fn timings_and_curves_come_from_the_token_file() {
        let tokens = Tokens::get();
        assert_eq!(open_duration_ms(), 110);
        assert_eq!(open_duration_ms(), tokens.motion.open_ms);
        assert_eq!(close_duration_ms(), 80);
        assert_eq!(close_duration_ms(), tokens.motion.close_ms);
        assert_eq!(open_scale_from(), 0.97);
        assert_eq!(open_scale_from(), tokens.motion.open_scale_from);
        assert_eq!(expand_duration_ms(), 180);
        assert_eq!(expand_duration_ms(), tokens.motion.compact_expand_ms);
        assert_eq!(list_fade_delay_ms(), 50);
        assert_eq!(list_fade_delay_ms(), tokens.motion.list_fade_delay_ms);
        assert_eq!(spring_stiffness(), 500.0);
        assert_eq!(spring_damping(), 40.0);
        assert_eq!(rim_sweep_duration_ms(), 450);
        assert_eq!(rim_sweep_opacity(), tokens.motion.rim_sweep_opacity);
        assert!(!rim_sweep_enabled(), "rim sweep is off by default");
        assert_eq!(ANIMATION_FRAME_MS, 16);
    }

    #[test]
    fn ease_out_cubic_matches_the_curve_and_clamps() {
        assert!(approx(ease_out_cubic(0.0), 0.0));
        assert!(approx(ease_out_cubic(1.0), 1.0));
        // Cubic ease-out: halfway in time is 87.5% through the curve.
        assert!(approx(ease_out_cubic(0.5), 0.875));
        // Monotonic increasing.
        let mut previous = ease_out_cubic(0.0);
        for step in 1..=10 {
            let value = ease_out_cubic(step as f32 / 10.0);
            assert!(value >= previous, "ease-out must be monotonic");
            previous = value;
        }
        // Clamps, including NaN.
        assert!(approx(ease_out_cubic(-1.0), 0.0));
        assert!(approx(ease_out_cubic(2.0), 1.0));
        assert!(approx(ease_out_cubic(f32::NAN), 0.0));
    }

    #[test]
    fn open_and_close_curves_span_their_durations() {
        assert!(approx(open_alpha(0), 0.0));
        assert!(approx(open_alpha(110), 1.0));
        assert!(approx(open_alpha(10_000), 1.0,));
        assert!(approx(open_scale(0), open_scale_from()));
        assert!(approx(open_scale(110), 1.0));
        let mid = open_alpha(55);
        assert!(mid > 0.0 && mid < 1.0, "mid-open alpha {mid}");
        let mid_scale = open_scale(55);
        assert!(mid_scale > open_scale_from() && mid_scale < 1.0);

        assert!(approx(close_alpha(0), 1.0));
        assert!(approx(close_alpha(80), 0.0));
        assert!(approx(close_alpha(10_000), 0.0));
        assert!(approx(close_scale(0), 1.0));
        assert!(approx(close_scale(80), open_scale_from()));
        let mid_close = close_alpha(40);
        assert!(mid_close > 0.0 && mid_close < 1.0);
    }

    #[test]
    fn reduced_motion_gate_combines_both_sources() {
        assert!(!is_reduced_motion(false, true));
        assert!(is_reduced_motion(true, true));
        assert!(is_reduced_motion(false, false));
        assert!(is_reduced_motion(true, false));
        // The gate is an OR: either source alone forces reduced motion.

        assert!(should_animate(false, false));
        assert!(!should_animate(true, false));
        assert!(!should_animate(false, true));
        assert!(!should_animate(true, true));

        assert!(mode_animated(ZugMode::Live, false));
        assert!(!mode_animated(ZugMode::Live, true));
        assert!(!mode_animated(ZugMode::Lab, false));
        assert!(ZugMode::Lab.is_lab());
        assert!(ZugMode::Live.is_live());
        assert_eq!(ZugMode::from_lab_flag(true), ZugMode::Lab);
        assert_eq!(ZugMode::from_fake_clock(false), ZugMode::Live);
    }

    #[test]
    fn reduced_and_fake_snap_to_the_settled_value() {
        for (reduced, fake) in [(true, false), (false, true), (true, true)] {
            assert!(approx(open_alpha_at(0, reduced, fake), 1.0));
            assert!(approx(open_alpha_at(50, reduced, fake), 1.0));
            assert!(approx(open_scale_at(0, reduced, fake), 1.0));
            assert!(approx(close_alpha_at(0, reduced, fake), 0.0));
            assert!(approx(close_scale_at(0, reduced, fake), open_scale_from()));
            assert!(approx(row_alpha(0, 1, 0, reduced, fake), 1.0));
            assert!(approx(row_alpha(5, 20, 0, reduced, fake), 1.0));
            assert!(approx(rim_sweep_progress(0, reduced, fake), 1.0));
        }
        // Animated path follows the eased curve.
        assert!(approx(open_alpha_at(0, false, false), 0.0));
        assert!(approx(open_alpha_at(110, false, false), 1.0));
        assert!(approx(close_alpha_at(80, false, false), 0.0));
    }

    #[test]
    fn zero_idle_ticks_when_hidden_or_settled() {
        assert!(needs_tick(true, false));
        assert!(!needs_tick(true, true));
        assert!(!needs_tick(false, false));
        assert!(!needs_tick(false, true));
    }

    #[test]
    fn row_stagger_delays_later_rows_inside_the_travel_budget() {
        // A short list still staggers: the budget is spread over the rows, so
        // row 1 starts later than row 0.
        let rows = 3;
        let delay = u64::from(list_fade_delay_ms());
        assert!(approx(row_alpha(0, rows, 0, false, false), 0.0));
        assert!(approx(row_alpha(0, rows, delay, false, false), 0.0));
        let early = row_alpha(0, rows, delay + 1, false, false);
        assert!(early > 0.0 && early < 1.0, "row 0 mid fade {early}");
        // Row 1 starts later, so at delay + 1 ms it has not started.
        let second_delay = row_fade_delay_ms(1, rows);
        assert!(second_delay > delay, "row 1 waits {second_delay} ms");
        assert!(approx(row_alpha(1, rows, delay + 1, false, false), 0.0));
        // Every row is fully faded once its own delay + one open duration
        // has passed.
        for index in 0..rows {
            let done = row_fade_delay_ms(index, rows) + u64::from(open_duration_ms());
            assert!(
                approx(row_alpha(index, rows, done, false, false), 1.0),
                "row {index} must be opaque at {done} ms"
            );
        }
    }

    #[test]
    fn row_stagger_never_outlives_the_window_travel() {
        // The audit finding: a 20-row list kept fading for 474 ms and a 40-row
        // one for 794 ms while the travel was over at 180 ms. The stagger is
        // clamped to the travel budget now, for any list length.
        for rows in [0_usize, 1, 2, 3, 8, 20, 40, 200] {
            let last = rows.saturating_sub(1);
            let done = row_fade_delay_ms(last, rows) + u64::from(open_duration_ms());
            assert!(
                done <= u64::from(expand_duration_ms()),
                "{rows} rows finish fading at {done} ms, past the {} ms travel",
                expand_duration_ms()
            );
            assert!(
                approx(
                    row_alpha(last, rows, u64::from(expand_duration_ms()), false, false),
                    1.0
                ),
                "the last of {rows} rows must be opaque when the travel ends"
            );
        }
        // The budget really is shared, not dropped: a long list still starts
        // its last row after row 0.
        assert!(row_fade_delay_ms(39, 40) > row_fade_delay_ms(0, 40));
    }

    #[test]
    fn selection_spring_slides_without_jitter_and_settles_in_budget() {
        let mut animator = SelectionAnimator::animated(0.0, 80.0);
        assert_eq!(animator.from(), 0.0);
        assert_eq!(animator.to(), 80.0);
        assert!(!animator.is_settled());
        assert_eq!(animator.advance(0), 0.0, "advance(0) never moves");
        assert_eq!(animator.elapsed_ms(), 0);

        let travel = 80.0f32;
        let mut peak_overshoot = 0.0f32;
        let mut previous = 0.0f32;
        for _ in 0..12 {
            let y = animator.advance(ANIMATION_FRAME_MS);
            peak_overshoot = peak_overshoot.max(y - 80.0);
            // The spring must never run away: offsets stay near the
            // [from, to] segment (5% tolerance for the damped overshoot).
            assert!(
                y >= -travel * 0.05 && y <= 80.0 + travel * 0.05,
                "selection offset {y} must not jitter past the segment"
            );
            assert!(
                y >= previous - 0.5,
                "selection must not jump backwards ({previous} -> {y})"
            );
            previous = y;
        }
        assert_eq!(animator.elapsed_ms(), 180);
        assert_eq!(animator.y(), 80.0);
        assert!(animator.is_settled());
        assert!(animator.velocity() == 0.0);
        assert!(
            peak_overshoot <= travel * 0.05,
            "overshoot {peak_overshoot} must stay under 5% of travel"
        );

        // Reverse slide is symmetric; pure form agrees with stepping.
        let mut back = SelectionAnimator::animated(80.0, 0.0);
        assert_eq!(back.advance(180), 0.0);
        assert!(back.is_settled());
        assert_eq!(y_at(0.0, 80.0, 0, false, false), 0.0);
        assert_eq!(y_at(0.0, 80.0, 180, false, false), 80.0);
        // Row helpers are token-derived.
        assert_eq!(y_for_row(0), 0.0);
        assert_eq!(y_for_row(1), Tokens::get().layout.row_height);
        assert_eq!(y_for_row(3), 3.0 * Tokens::get().layout.row_height);
        let rows = SelectionAnimator::for_rows(2, 0, false, false);
        assert_eq!(rows.from(), 2.0 * Tokens::get().layout.row_height);
        assert_eq!(rows.to(), 0.0);
    }

    #[test]
    fn selection_and_height_agree_on_virtual_time_determinism() {
        // Same virtual deltas -> bit-identical offsets, always.
        let mut first = SelectionAnimator::animated(0.0, 120.0);
        let mut second = SelectionAnimator::animated(0.0, 120.0);
        for step in [16_u64, 32, 16, 64, 52] {
            assert_eq!(first.advance(step), second.advance(step));
        }
        assert_eq!(first.y(), second.y());

        // Real time passing without virtual advances moves nothing.
        let before = first.y();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(first.y(), before, "wall time must not move a spring");
        assert_eq!(first.elapsed_ms(), 180);

        // Source scan: the module itself names no wall-clock read.
        for needle in [
            concat!("Inst", "ant::now"),
            concat!("System", "Time::now"),
            concat!("UNIX", "_EPOCH"),
        ] {
            assert!(
                !SOURCE.contains(needle),
                "module must not contain wall-clock API {needle:?}"
            );
        }
    }

    #[test]
    fn fake_clock_step_assertions_are_deterministic() {
        // Lab FakeClock stepping: intermediate frames are exact, and
        // the snap path ignores elapsed time entirely.
        let clock = FakeClock::new();
        assert_eq!(clock.elapsed_ms(), 0);
        assert!(approx(open_alpha_at(clock.elapsed_ms(), false, false), 0.0));

        clock.advance(Duration::from_millis(55));
        assert_eq!(clock.elapsed_ms(), 55);
        let mid = open_alpha_at(clock.elapsed_ms(), false, false);
        assert!(mid > 0.0 && mid < 1.0);
        assert!(approx(
            open_scale_at(clock.elapsed_ms(), false, false),
            open_scale(clock.elapsed_ms())
        ));

        clock.advance(Duration::from_millis(55));
        assert_eq!(clock.elapsed_ms(), 110);
        assert!(approx(open_alpha_at(clock.elapsed_ms(), false, false), 1.0));
        assert!(approx(open_scale_at(clock.elapsed_ms(), false, false), 1.0));

        clock.reset();
        assert_eq!(clock.elapsed_ms(), 0);
        // Fake-clock form snaps even at elapsed 0.
        assert!(approx(open_alpha_at(clock.elapsed_ms(), false, true), 1.0));
        assert!(approx(close_alpha_at(clock.elapsed_ms(), false, true), 0.0));

        // Frames exactly cover the open budget: 7 frames of 16 ms.
        assert_eq!(
            clock.frames_for(Duration::from_millis(u64::from(open_duration_ms()))),
            7
        );
        assert_eq!(
            clock.frames_for(Duration::from_millis(u64::from(close_duration_ms()))),
            5
        );

        // Selection stepped by the fake clock settles at the budget.
        let mut animator = SelectionAnimator::animated(0.0, y_for_row(2));
        for _ in 0..11 {
            let y = animator.advance(ANIMATION_FRAME_MS);
            clock.advance(Duration::from_millis(ANIMATION_FRAME_MS));
            assert_eq!(clock.elapsed_ms(), animator.elapsed_ms());
            let _ = y;
        }
        let y = animator.advance(4);
        clock.advance(Duration::from_millis(4));
        assert_eq!(clock.elapsed_ms(), animator.elapsed_ms());
        let _ = y;
        assert_eq!(animator.y(), y_for_row(2));
        assert!(animator.is_settled());
    }

    // ── LiveMotion: the desktop shell's one clock ──

    fn request(now_ms: u64, target_height: f32) -> FrameRequest {
        FrameRequest {
            now_ms,
            animate: true,
            selection: 0,
            rows: 6,
            target_height,
        }
    }

    fn compact() -> f32 {
        crate::window_mode::compact_height()
    }

    fn expanded() -> f32 {
        crate::window_mode::expanded_height()
    }

    #[test]
    fn open_and_close_glide_share_the_scale_curve() {
        assert!(approx(open_glide(0), GLIDE_PX));
        assert!(approx(open_glide(u64::from(open_duration_ms())), 0.0));
        assert!(approx(close_glide(0), 0.0));
        assert!(approx(
            close_glide(u64::from(close_duration_ms())),
            GLIDE_PX
        ));
        // Mid curves are strictly between the endpoints.
        let mid_open = open_glide(55);
        assert!(
            mid_open > 0.0 && mid_open < GLIDE_PX,
            "open glide {mid_open}"
        );
        let mid_close = close_glide(40);
        assert!(
            mid_close > 0.0 && mid_close < GLIDE_PX,
            "close glide {mid_close}"
        );
        assert!(approx(glide_for_scale(1.0), 0.0));
        assert!(approx(glide_for_scale(open_scale_from()), GLIDE_PX));
    }

    #[test]
    fn close_glide_fades_over_its_budget_and_finishes_exactly_once() {
        let mut motion = LiveMotion::new(expanded());
        let mut req = request(1_000, expanded());
        assert!(!motion.is_closing());
        assert!(motion.begin_close(1_000, true), "live motion animates");
        assert!(motion.is_closing());
        // A second close request during the glide never restarts it.
        assert!(motion.begin_close(1_030, true));

        let first = motion.frame(req);
        assert!(approx(first.opacity, 1.0));
        assert!(approx(first.glide, 0.0));
        assert!(first.wants_frame);
        assert!(!first.close_finished);

        req.now_ms = 1_040;
        let middle = motion.frame(req);
        assert!(
            middle.opacity > 0.0 && middle.opacity < 1.0,
            "{}",
            middle.opacity
        );
        assert!(middle.glide > 0.0 && middle.glide < GLIDE_PX);
        assert!(middle.wants_frame);
        assert!(!middle.close_finished);

        // The glide ends at close_ms (80 ms from the *first* request).
        req.now_ms = 1_000 + u64::from(close_duration_ms());
        let end = motion.frame(req);
        assert!(approx(end.opacity, 0.0));
        assert!(approx(end.glide, GLIDE_PX));
        assert!(end.close_finished, "the hide is finalised on this frame");
        assert!(!end.wants_frame, "a finished close asks for no more frames");
        assert!(!motion.is_closing());

        // Finished exactly once, and the shell is idle afterwards.
        req.now_ms += ANIMATION_FRAME_MS;
        let after = motion.frame(req);
        assert!(!after.close_finished);
        assert!(!after.wants_frame);
        assert!(approx(after.opacity, 1.0));
    }

    #[test]
    fn reopening_mid_close_cancels_the_glide() {
        let mut motion = LiveMotion::new(expanded());
        let mut req = request(2_000, expanded());
        assert!(motion.begin_close(2_000, true));
        req.now_ms = 2_040;
        let closing = motion.frame(req);
        assert!(closing.opacity < 1.0);

        // Alt+Space again while the fade is still painting.
        assert!(motion.cancel_close(), "the reopen cancels the glide");
        assert!(!motion.is_closing());
        assert!(!motion.cancel_close(), "nothing left to cancel");
        let reopened = motion.frame(req);
        assert!(
            approx(reopened.opacity, 1.0),
            "the shell is back at full opacity"
        );
        assert!(approx(reopened.glide, 0.0));
        assert!(!reopened.close_finished, "the hide was never finalised");
        assert!(!reopened.wants_frame);
    }

    #[test]
    fn lab_and_reduced_motion_snap_every_clock() {
        let mut motion = LiveMotion::new(compact());
        let mut req = FrameRequest {
            now_ms: 10_000,
            animate: false,
            selection: 4,
            rows: 6,
            target_height: expanded(),
        };
        // No motion: the close is immediate, never a glide.
        assert!(!motion.begin_close(10_000, false));
        assert!(!motion.is_closing());
        motion.begin_open(10_000, false);

        let frame = motion.frame(req);
        assert_eq!(frame, MotionFrame::settled());
        assert!(!frame.wants_frame);
        assert!(frame.height.is_none(), "lab never animates the height");
        assert!(frame.selection_y.is_none(), "lab never slides the pill");
        assert!(frame.list_fade_ms.is_none());
        assert!(frame.rim_ms.is_none(), "no rim sweep in lab");
        // The painted height follows the target, so a later animated frame
        // has no stale travel to replay.
        assert!(approx(motion.painted_height(), expanded()));
        assert!(!motion.height_in_flight());

        // And the height snaps back when the query empties again.
        req.target_height = compact();
        let back = motion.frame(req);
        assert!(back.height.is_none());
        assert!(approx(motion.painted_height(), compact()));
    }

    #[test]
    fn compact_to_expanded_height_travel_settles_at_the_token_height() {
        let mut motion = LiveMotion::new(compact());
        let mut req = request(0, expanded());
        req.selection = 0;
        // 0 ms: the shell paints the compact height and asks for a frame.
        let first = motion.frame(req);
        let start = first.height.expect("the travel starts on this frame");
        assert!(approx(start, compact()));
        assert!(first.wants_frame);
        assert!(motion.height_in_flight());

        req.now_ms = 90;
        let middle = motion.frame(req);
        let height = middle.height.expect("mid-travel");
        assert!(
            height > compact() && height < expanded(),
            "mid-travel height {height}"
        );
        assert!(middle.wants_frame);

        req.now_ms = u64::from(expand_duration_ms());
        let end = motion.frame(req);
        assert!(end.height.is_none(), "settled at the token height");
        assert!(approx(motion.painted_height(), expanded()));
        assert!(!motion.height_in_flight());

        // Back down again, and a query toggled mid-travel retargets from
        // wherever the shell is instead of jumping to an endpoint.
        req.now_ms += ANIMATION_FRAME_MS;
        req.target_height = compact();
        let collapsing = motion.frame(req);
        assert!(collapsing.height.is_some());
        req.now_ms += 60;
        let mid = motion.frame(req);
        let mid_height = mid.height.expect("still collapsing");
        req.target_height = expanded();
        let retargeted = motion.frame(req);
        let retarget_height = retargeted.height.expect("retargeted travel");
        assert!(
            (retarget_height - mid_height).abs() < 1e-3,
            "retarget continues from {mid_height}, got {retarget_height}"
        );
        req.now_ms += u64::from(expand_duration_ms());
        assert!(motion.frame(req).height.is_none());
        assert!(approx(motion.painted_height(), expanded()));
    }

    #[test]
    fn expansion_fades_the_rows_in_and_stops_once_every_row_is_opaque() {
        let mut motion = LiveMotion::new(compact());
        let mut req = request(0, expanded());
        req.rows = 3;
        let first = motion.frame(req);
        assert_eq!(first.list_fade_ms, Some(0));
        // Row 0 is still invisible for the whole `list_fade_delay_ms`.
        assert!(approx(row_alpha(0, 3, 0, false, false), 0.0));
        assert!(approx(
            row_alpha(0, 3, u64::from(list_fade_delay_ms()), false, false),
            0.0
        ));

        req.now_ms = 120;
        let later = motion.frame(req);
        assert_eq!(later.list_fade_ms, Some(120));
        assert!(row_alpha(0, 3, 120, false, false) > 0.0);

        // Every row is opaque at its own delay + open_ms; the clock then goes
        // quiet so no frame is requested for a finished fade.
        req.now_ms = u64::from(expand_duration_ms());
        let done = motion.frame(req);
        assert!(done.list_fade_ms.is_none(), "the fade clock went quiet");
        assert!(
            !motion.height_in_flight(),
            "the 180 ms travel settled first"
        );
        assert!(approx(done.height.unwrap_or(expanded()), expanded()));
        for index in 0..3 {
            assert!(approx(row_alpha(index, 3, req.now_ms, false, false), 1.0));
        }
    }

    #[test]
    fn selection_slide_tracks_selection_changes_and_settles() {
        let mut motion = LiveMotion::new(expanded());
        let mut req = request(0, expanded());
        req.selection = 0;
        assert_eq!(
            motion.frame(req).selection_y,
            None,
            "row 0 rides its own fill"
        );

        // Down one row: the slide starts at row 0's y on the same frame.
        req.selection = 1;
        req.now_ms = 16;
        let start = motion.frame(req).selection_y.expect("slide started");
        assert!(approx(start, y_for_row(0)));

        req.now_ms = 40;
        let middle = motion.frame(req).selection_y.expect("mid-slide");
        assert!(
            middle > y_for_row(0) && middle <= y_for_row(1) + 0.05 * y_for_row(1),
            "mid-slide y {middle}"
        );

        // A second move mid-slide continues from the current y.
        req.selection = 2;
        req.now_ms = 48;
        let retarget = motion.frame(req).selection_y.expect("retargeted");
        assert!((retarget - middle).abs() < 1e-3, "{retarget} vs {middle}");

        req.now_ms += u64::from(expand_duration_ms());
        let settled = motion.frame(req);
        assert!(settled.selection_y.is_none(), "the row paints its own fill");
        assert!(!motion.frame(req).wants_frame);

        // No list to slide over (a sub-view) snaps the highlight.
        req.rows = 0;
        req.selection = 1;
        req.now_ms += ANIMATION_FRAME_MS;
        assert!(motion.frame(req).selection_y.is_none());
    }

    #[test]
    fn rim_sweep_runs_for_its_budget_then_paints_nothing() {
        let mut motion = LiveMotion::new(expanded());
        let mut req = request(500, expanded());
        motion.begin_open(500, true);
        let start = motion.frame(req);
        assert_eq!(start.rim_ms, Some(0));
        assert!(start.wants_frame, "the sweep keeps asking for frames");
        assert!(rim_sweep_opacity() > 0.0);

        req.now_ms = 500 + u64::from(rim_sweep_duration_ms()) - 1;
        let tail = motion.frame(req);
        assert!(tail.rim_ms.is_some());
        assert!(
            rim_sweep_progress(tail.rim_ms.unwrap(), false, false) > 0.99,
            "the sweep is almost done"
        );

        req.now_ms = 500 + u64::from(rim_sweep_duration_ms());
        let done = motion.frame(req);
        assert!(done.rim_ms.is_none(), "settled: nothing to paint");
        assert!(!done.wants_frame);
    }

    #[test]
    fn settled_motion_requests_zero_frames() {
        let mut motion = LiveMotion::new(expanded());
        let mut req = request(0, expanded());
        req.rows = 6;
        // Everything at once: open sweep, a height travel and a selection
        // slide. All of it must go quiet on its own.
        motion.begin_open(0, true);
        req.target_height = compact();
        let _ = motion.frame(req);
        req.now_ms = 20;
        req.target_height = expanded();
        req.selection = 3;
        let _ = motion.frame(req);

        let mut now = 20;
        for _ in 0..120 {
            now += ANIMATION_FRAME_MS;
            req.now_ms = now;
            let frame = motion.frame(req);
            if !frame.wants_frame {
                assert!(frame.height.is_none());
                assert!(frame.rim_ms.is_none());
                assert!(frame.selection_y.is_none());
                assert!(frame.list_fade_ms.is_none());
                assert!(!frame.close_finished);
                // Idle: every further frame is settled too.
                req.now_ms += 1_000;
                assert_eq!(motion.frame(req), MotionFrame::settled());
                return;
            }
        }
        panic!("motion never settled within two seconds of virtual time");
    }
}
