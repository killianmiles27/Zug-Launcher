//! CORE-07 — Compact mode vs Expanded window mode.
//!
//! Raycast parity (`docs/spec/features/CORE-07.md`): one launcher surface with
//! two heights. `Compact` shows the bar only until the user types; `Expanded`
//! always shows the full list. `Show Favorites in Compact Mode` adds a
//! favorites icon strip to the compact bar, and `Ctrl+1..9` launches a
//! favorite directly without opening the list.
//!
//! **The container never resizes.** The OS window is the fixed-size
//! transparent container (`container_width` × `container_height`, i.e. the
//! token window size). The shell paints a content area of at most that size
//! whose height animates between [`target_height`] values, so there is no
//! `SetWindowPos` on every keystroke and no flicker
//! (`SetWindowPos inside DirectComposition-animated resize; or fixed-size
//! transparent window and animate content only` — the spec's own alternative,
//! taken). The Win32 resize never changes; only `Div` heights inside the
//! fixed container move.
//!
//! **Time is virtual, never wall-clock.** [`HeightAnimator`] integrates a
//! spring over explicit `elapsed_ms` values and reads no clock of its own, so
//! lab (fake clock) and tests step it deterministically. Reduced motion —
//! `SPI_GETCLIENTAREAANIMATION` "off" (CORE-09) — or a fake clock snap
//! straight to the target instead of animating. Heights come from
//! `compact → expanded` travel in `[motion].compact_expand_ms` (180 ms)
//! with the `[motion].selection_spring` parameters, and list rows fade in
//! after `[motion].list_fade_delay_ms` (60 ms, CORE-09).
//!
//! **Where this plugs in (coordinator, after Batch 6).** `LauncherView` is
//! owned in parallel by SRCH-01 and is deliberately not touched here. The
//! intended wiring is: render [`compact_shell`] (or the full expanded shell)
//! inside the fixed container at [`HeightAnimator::height`]; pick the height
//! from [`effective_mode`] (`Compact` + empty query → bar only, otherwise
//! the full list); feed `elapsed_ms` from the lab `FakeClock` (snap
//! immediately — `fake_clock = true` — unless a scenario steps the clock)
//! or from the compositor frame timestamp in the real launcher; toggle the
//! strip with [`WindowModeConfig::show_favorites_in_compact`]; and resolve
//! `Ctrl+1..9` through [`favorite_for_shortcut`] before normal key
//! handling. This module stays free of settings persistence: the coordinator
//! maps `zug-config` values onto [`WindowModeConfig`].
//!
//! Every colour and size below is read from [`Tokens::get`] at render time;
//! several values are also exposed as bare accessors
//! ([`compact_height`], [`expanded_height`], [`favorites_strip_height`]…) so
//! coordinator code (window bounds, hit targets, layout dumps) cannot drift
//! from the pixels the components paint.

use gpui::{div, px, Div, ParentElement, Styled};
use zug_ui::{active_palette, Rgba, Tokens};

use crate::gpui_color;

// ── Token accessors (the only way to read a value) ──

/// Compact bar height, from `[layout].compact_height` (64 px).
pub fn compact_height() -> f32 {
    Tokens::get().layout.compact_height
}

/// Expanded window height, from `[layout].window_height` (474 px).
pub fn expanded_height() -> f32 {
    Tokens::get().layout.window_height
}

/// Fixed container width, from `[layout].window_width` (750 px).
pub fn container_width() -> f32 {
    Tokens::get().layout.window_width
}

/// Fixed container height, from `[layout].window_height` (474 px).
///
/// Constant across modes and animation frames: the OS window never resizes.
pub fn container_height() -> f32 {
    Tokens::get().layout.window_height
}

/// Favorites strip height, from `[layout].favorites_strip` (44 px).
pub fn favorites_strip_height(show: bool) -> f32 {
    if show {
        Tokens::get().layout.favorites_strip
    } else {
        0.0
    }
}

/// Compact → expanded travel time, from `[motion].compact_expand_ms`
/// (180 ms).
pub fn expand_duration_ms() -> u32 {
    Tokens::get().motion.compact_expand_ms
}

/// List fade-in delay after expansion starts, from
/// `[motion].list_fade_delay_ms` (60 ms, CORE-09).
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

/// Icon slot edge, from `[layout].row_icon` (20 px).
pub fn row_icon() -> f32 {
    Tokens::get().layout.row_icon
}

/// Corner radius for rows and chips, from `[layout].row_radius` (8 px).
pub fn row_radius() -> f32 {
    Tokens::get().layout.row_radius
}

/// Compact card surface from the active palette (`palette.compact_bg`):
/// white paper in Birch Paper, near-black pine in Moonlit Pine.
pub fn window_tint_compact() -> Rgba {
    active_palette().compact_bg
}

/// `window_tint_compact` in the form GPUI accepts.
pub fn window_tint_compact_gpui() -> gpui::Rgba {
    gpui_color(window_tint_compact())
}

/// One animation frame at 60 Hz, in virtual milliseconds
/// (`zug_lab::clock::FRAME_STEP`). The animator integrates in chunks no
/// larger than this, so height depends only on `elapsed_ms`.
pub const ANIMATION_FRAME_MS: u64 = 16;

// ── Window mode ──

/// Which heights the launcher offers: bar only (`Compact`) or the full
/// list (`Expanded`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowMode {
    /// Bar only until the user types, then the list opens (Raycast
    /// `Compact`).
    Compact,
    /// Always the full list (`Expanded`).
    #[default]
    Expanded,
}

/// Settings-selected window mode plus the compact favorites toggle.
///
/// `show_favorites_in_compact` only matters when `mode` is `Compact` (in
/// `Expanded` the favorites live in the list section per SRCH-04, not in a
/// strip), but it is stored unconditionally so a settings UI can toggle it
/// without knowing the mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowModeConfig {
    /// The selected mode.
    pub mode: WindowMode,
    /// Show favorite icons in the compact bar (`Show Favorites in Compact
    /// Mode`).
    pub show_favorites_in_compact: bool,
}

impl WindowModeConfig {
    /// `Compact` with favorites hidden.
    pub fn compact() -> Self {
        Self {
            mode: WindowMode::Compact,
            show_favorites_in_compact: false,
        }
    }

    /// `Compact` with the favorites strip shown.
    pub fn compact_with_favorites() -> Self {
        Self {
            mode: WindowMode::Compact,
            show_favorites_in_compact: true,
        }
    }

    /// `Expanded` (favorites toggle stored but inert).
    pub fn expanded() -> Self {
        Self {
            mode: WindowMode::Expanded,
            show_favorites_in_compact: false,
        }
    }

    /// `true` when the shell always shows the full list.
    pub fn is_expanded(&self) -> bool {
        self.mode == WindowMode::Expanded
    }

    /// Surface for this mode: `palette.compact_bg` in `Compact`,
    /// `palette.bg` in `Expanded`.
    pub fn window_tint(&self) -> Rgba {
        let palette = active_palette();
        match self.mode {
            WindowMode::Compact => palette.compact_bg,
            WindowMode::Expanded => palette.bg,
        }
    }
}

// ── Pure geometry ──

/// Content height for `mode`: `compact_height` or `window_height`.
pub fn target_height(mode: WindowMode) -> f32 {
    match mode {
        WindowMode::Compact => compact_height(),
        WindowMode::Expanded => expanded_height(),
    }
}

/// Content height for `config`'s selected mode.
pub fn target_height_for(config: &WindowModeConfig) -> f32 {
    target_height(config.mode)
}

/// The mode actually on screen. `Compact` shows the bar only while the
/// query is empty; typing opens the list. `Expanded` never collapses.
pub fn effective_mode(config: &WindowModeConfig, query_is_empty: bool) -> WindowMode {
    match config.mode {
        WindowMode::Compact if query_is_empty => WindowMode::Compact,
        _ => WindowMode::Expanded,
    }
}

/// Content height for `config` given the query state (the value
/// [`HeightAnimator`] travels toward).
pub fn effective_height(config: &WindowModeConfig, query_is_empty: bool) -> f32 {
    target_height(effective_mode(config, query_is_empty))
}

/// Whether the compact bar renders the favorites strip: only in `Compact`
/// mode with `show_favorites_in_compact` on. `Expanded` never renders the
/// strip (favorites are a list section there, SRCH-04).
pub fn shows_favorites_strip(config: &WindowModeConfig) -> bool {
    config.mode == WindowMode::Compact && config.show_favorites_in_compact
}

/// Height the compact shell paints inside the fixed container. The
/// favorites strip (`favorites_strip_height(true)` = 44 px) renders inside
/// this bar, so showing favorites never grows the compact bar.
pub fn compact_content_height(config: &WindowModeConfig) -> f32 {
    target_height_for(config)
}

// ── Favorites ──

/// Maximum favorites: one per `Ctrl+1..9` shortcut.
pub const MAX_FAVORITES: usize = 9;

/// One pinned favorite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Favorite {
    /// Stable id used when launching (`zugctl action <id>` style).
    pub id: String,
    /// Human title, also the strip icon's label.
    pub title: String,
}

impl Favorite {
    /// A favorite with an explicit id and title.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
        }
    }
}

/// The ordered favorites strip model. Index `i` is launched by
/// `Ctrl+(i+1)`; at most [`MAX_FAVORITES`] entries are kept, so `Ctrl+1..9`
/// always maps onto slots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FavoritesStrip {
    favorites: Vec<Favorite>,
}

impl FavoritesStrip {
    /// A strip from `favorites`, truncated to [`MAX_FAVORITES`].
    pub fn new(favorites: Vec<Favorite>) -> Self {
        let favorites = favorites.into_iter().take(MAX_FAVORITES).collect();
        Self { favorites }
    }

    /// The favorites in `Ctrl+1..9` order.
    pub fn favorites(&self) -> &[Favorite] {
        &self.favorites
    }

    /// Number of favorites (0..=9).
    pub fn len(&self) -> usize {
        self.favorites.len()
    }

    /// `true` when there are no favorites.
    pub fn is_empty(&self) -> bool {
        self.favorites.is_empty()
    }

    /// The favorite launched by `Ctrl+digit`, or `None` for `0`, digits
    /// above 9, and digits beyond the strip's length.
    pub fn favorite_for_shortcut(&self, digit: u8) -> Option<&Favorite> {
        favorite_for_shortcut(self, digit)
    }
}

/// The favorite launched by `Ctrl+digit` (`digit` in 1..=9 indexes the
/// strip; the item launches directly, without opening the list). Returns
/// `None` for `0`, digits above 9, and digits beyond the strip's length.
/// The caller performs the launch (action dispatch); this function stays
/// pure so lab and tests (which map `ctrl+1..9` onto the same slots) can
/// assert the routing.
pub fn favorite_for_shortcut(strip: &FavoritesStrip, digit: u8) -> Option<&Favorite> {
    if !(1..=9u8).contains(&digit) {
        return None;
    }
    // Guarded above: `digit - 1` cannot underflow.
    strip.favorites().get(usize::from(digit - 1))
}

/// The `Ctrl+digit` for strip slot `index`, or `None` beyond
/// [`MAX_FAVORITES`]. Inverse of [`favorite_for_shortcut`], used to draw
/// the key chips.
pub fn shortcut_digit(index: usize) -> Option<u8> {
    if index < MAX_FAVORITES {
        Some(index as u8 + 1)
    } else {
        None
    }
}

// ── Height animator ──

/// Deterministic spring between two content heights, driven entirely by
/// explicit virtual time. Nothing here reads the wall clock: the same
/// `advance` sequence always yields bit-identical heights, at any real
/// elapsed time. Snap-to-target when reduced motion is on, when the fake
/// clock is in use (lab), or once `expand_duration_ms` of virtual time has
/// passed (the spring tail is cut, so every travel takes exactly 180 ms of
/// virtual time and no animation ticks run while idle).
#[derive(Clone, Debug, PartialEq)]
pub struct HeightAnimator {
    from: f32,
    to: f32,
    reduced_motion: bool,
    fake_clock: bool,
    velocity: f32,
    height: f32,
    elapsed_ms: u64,
}

impl HeightAnimator {
    /// An animator from `from` to `to` px. `reduced_motion` (reduced-motion
    /// detection, CORE-09) and `fake_clock` (lab `FakeClock` in use) both
    /// force a snap.
    pub fn new(from: f32, to: f32, reduced_motion: bool, fake_clock: bool) -> Self {
        let instant = reduced_motion || fake_clock;
        Self {
            from,
            to,
            reduced_motion,
            fake_clock,
            velocity: 0.0,
            height: if instant { to } else { from },
            elapsed_ms: if instant {
                u64::from(expand_duration_ms())
            } else {
                0
            },
        }
    }

    /// An animated animator (motion allowed, real clock): spring travel
    /// over `expand_duration_ms` virtual ms.
    pub fn animated(from: f32, to: f32) -> Self {
        Self::new(from, to, false, false)
    }

    /// An animator that snaps to `to` immediately: the reduced-motion /
    /// lab form (`HeightAnimator::new` with either flag set).
    pub fn instant(from: f32, to: f32) -> Self {
        Self::new(from, to, true, false)
    }

    /// An animator for a mode transition (e.g. `Compact → Expanded`).
    /// Height endpoints come from [`target_height`], never literals.
    pub fn for_transition(
        from_mode: WindowMode,
        to_mode: WindowMode,
        reduced_motion: bool,
        fake_clock: bool,
    ) -> Self {
        Self::new(
            target_height(from_mode),
            target_height(to_mode),
            reduced_motion,
            fake_clock,
        )
    }

    /// Start height of this travel.
    pub fn from(&self) -> f32 {
        self.from
    }

    /// End height of this travel.
    pub fn to(&self) -> f32 {
        self.to
    }

    /// Current height in logical px.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Virtual milliseconds spent on this travel.
    pub fn elapsed_ms(&self) -> u64 {
        self.elapsed_ms
    }

    /// Spring velocity (px/s), exposed for tests.
    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    /// `true` when this animator snaps instead of animating (reduced
    /// motion or fake clock).
    pub fn is_instant(&self) -> bool {
        self.reduced_motion || self.fake_clock
    }

    /// `true` once the height equals the target and no further travel
    /// remains (snapped, or `expand_duration_ms` of virtual time passed).
    pub fn is_settled(&self) -> bool {
        (self.height == self.to && self.velocity == 0.0)
            || self.elapsed_ms >= u64::from(expand_duration_ms())
    }

    /// Travel progress `0.0..=1.0` over `expand_duration_ms` of virtual
    /// time. Drives the list fade-in (rows stagger by
    /// [`list_fade_delay_ms`], CORE-09).
    pub fn progress(&self) -> f32 {
        if self.is_instant() {
            return 1.0;
        }
        let duration = expand_duration_ms() as f32;
        (self.elapsed_ms as f32 / duration).clamp(0.0, 1.0)
    }

    /// Advances the travel by `delta_ms` of virtual time (sub-stepped at
    /// 60 Hz frames, so any delta sequence summing to the same total
    /// passes through the same frames) and returns the new height.
    /// `advance(0)` never moves an animated animator.
    pub fn advance(&mut self, delta_ms: u64) -> f32 {
        if self.is_instant() {
            self.height = self.to;
            self.velocity = 0.0;
            return self.height;
        }
        let mut remaining = delta_ms;
        while remaining > 0 {
            let step = remaining.min(ANIMATION_FRAME_MS);
            let dt = step as f32 / 1000.0;
            let acceleration =
                spring_stiffness() * (self.to - self.height) - spring_damping() * self.velocity;
            self.velocity += acceleration * dt;
            self.height += self.velocity * dt;
            self.elapsed_ms += step;
            remaining -= step;
            if self.elapsed_ms >= u64::from(expand_duration_ms()) {
                self.height = self.to;
                self.velocity = 0.0;
                break;
            }
        }
        self.height
    }
}

/// Pure height for a travel after `elapsed_ms` of virtual time. Same
/// result as constructing a [`HeightAnimator`] and advancing once — no
/// clock reads, bit-identical across runs.
pub fn height_at(
    from: f32,
    to: f32,
    elapsed_ms: u64,
    reduced_motion: bool,
    fake_clock: bool,
) -> f32 {
    HeightAnimator::new(from, to, reduced_motion, fake_clock).advance(elapsed_ms)
}

// ── GPUI components (token-pure) ──

fn spacing(index: usize) -> f32 {
    let tokens = Tokens::get();
    tokens
        .layout
        .spacing
        .get(index)
        .copied()
        .unwrap_or(tokens.lint.grid)
}

/// The favorites strip: one `row_icon`-sized slot per favorite plus a
/// `Ctrl+N` key chip, in `favorites_strip_height(true)` = 44 px. The first
/// slot reads as selected (`accent_soft`). Pure — no interaction handlers;
/// clicks and keys dispatch through [`favorite_for_shortcut`] at the
/// coordinator's layer.
pub fn favorites_strip(strip: &FavoritesStrip) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let mut row = div()
        .flex_row()
        .items_center()
        .h(px(favorites_strip_height(true)))
        .w(px(container_width()))
        .pl(px(spacing(2)))
        .pr(px(spacing(2)))
        .gap(px(spacing(1)));
    for (index, favorite) in strip.favorites().iter().enumerate() {
        let icon_bg = if index == 0 {
            gpui_color(palette.accent_soft)
        } else {
            gpui_color(palette.row_hover)
        };
        let initial = favorite
            .title
            .chars()
            .next()
            .unwrap_or_default()
            .to_string();
        let icon = div()
            .flex_row()
            .items_center()
            .justify_center()
            .size(px(row_icon()))
            .rounded(px(tokens.radii.control))
            .bg(icon_bg)
            .text_size(px(tokens.type_.row_title.size))
            .font_family(tokens.type_.family.clone())
            .font_weight(gpui::FontWeight(f32::from(tokens.type_.row_title.weight)))
            .text_color(gpui_color(palette.ink))
            .child(initial);
        let shortcut =
            shortcut_digit(index).map_or_else(|| "?".to_owned(), |digit| format!("Ctrl+{digit}"));
        let chip = div()
            .flex_row()
            .items_center()
            .pl(px(spacing(1)))
            .pr(px(spacing(1)))
            .rounded(px(tokens.radii.control))
            .bg(gpui_color(palette.kbd_bg))
            .border(px(crate::glass::hairline_thickness()))
            .border_color(gpui_color(palette.kbd_border))
            .text_size(px(tokens.type_.type_tag.size))
            .font_family(tokens.type_.family_mono.clone())
            .text_color(gpui_color(palette.muted))
            .child(shortcut);
        let item = div()
            .flex_row()
            .items_center()
            .gap(px(spacing(0)))
            .child(icon)
            .child(chip);
        row = row.child(item);
    }
    row
}

/// The compact shell: fixed-container-width column at the config's target
/// height (`compact_height` = 64 px in `Compact`), `window_tint_compact`
/// background, token border and radius, a search-bar row (placeholder from
/// `[type]`), and — only when [`shows_favorites_strip`] — the favorites
/// strip. Expanded list rows (SRCH-*) render below this in the coordinator
/// shell, not here. Height comes from [`target_height_for`], so callers
/// pair it with [`HeightAnimator`] for the 64 → 474 transition.
pub fn compact_shell(config: &WindowModeConfig, favorites: &FavoritesStrip) -> Div {
    let palette = active_palette();
    let tokens = Tokens::get();
    let height = compact_content_height(config);
    let mut shell = div()
        .flex_col()
        .w(px(container_width()))
        .h(px(height))
        .bg(window_tint_compact_gpui())
        .border(px(crate::glass::hairline_thickness()))
        .border_color(gpui_color(palette.border))
        .rounded(px(tokens.radii.modal))
        .overflow_hidden();
    let search_bar = div()
        .flex_row()
        .items_center()
        .w(px(container_width()))
        .h(px(tokens.layout.search_bar_height))
        .pl(px(spacing(2)))
        .pr(px(spacing(2)))
        .text_size(px(tokens.type_.search_input.size))
        .font_weight(gpui::FontWeight(f32::from(
            tokens.type_.search_input.weight,
        )))
        .font_family(tokens.type_.family.clone())
        .text_color(gpui_color(palette.muted))
        .child(tokens.type_.placeholder.clone());
    shell = shell.child(search_bar);
    if shows_favorites_strip(config) {
        shell = shell.child(favorites_strip(favorites));
    }
    shell
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, IntoElement, Render, TestAppContext, Window};

    // `window_mode.rs` compiled into this crate: proves at compile time
    // that the module reads no wall-clock source. Needles are assembled so
    // their text never appears literally in this file.
    const SOURCE: &str = include_str!("window_mode.rs");

    fn sample_strip() -> FavoritesStrip {
        FavoritesStrip::new(vec![
            Favorite::new("search-files", "Search Files"),
            Favorite::new("toggle-hdr", "Toggle HDR"),
            Favorite::new("clipboard-history", "Clipboard History"),
        ])
    }

    #[test]
    fn heights_and_window_come_from_the_token_file() {
        let tokens = Tokens::get();
        let _theme = zug_ui::ThemeTestGuard::set(zug_ui::ThemeMode::Light);
        assert_eq!(compact_height(), 64.0);
        assert_eq!(compact_height(), tokens.layout.compact_height);
        assert_eq!(expanded_height(), 474.0);
        assert_eq!(expanded_height(), tokens.layout.window_height);
        assert_eq!(container_width(), 750.0);
        assert_eq!(container_width(), tokens.layout.window_width);
        assert_eq!(favorites_strip_height(true), 44.0);
        assert_eq!(favorites_strip_height(true), tokens.layout.favorites_strip);
        assert_eq!(favorites_strip_height(false), 0.0);
        assert_eq!(expand_duration_ms(), 180);
        assert_eq!(expand_duration_ms(), tokens.motion.compact_expand_ms);
        assert_eq!(list_fade_delay_ms(), 50);
        assert_eq!(list_fade_delay_ms(), tokens.motion.list_fade_delay_ms);
        assert_eq!(spring_stiffness(), 500.0);
        assert_eq!(spring_damping(), 40.0);
        assert_eq!(row_icon(), 20.0);
        assert_eq!(row_radius(), 8.0);
        assert_eq!(
            window_tint_compact(),
            tokens.palette(zug_ui::ThemeMode::Light).compact_bg
        );
        assert_eq!(window_tint_compact_gpui(), gpui::rgba(0xFFFF_FFFF));
        assert_eq!(target_height(WindowMode::Compact), compact_height());
        assert_eq!(target_height(WindowMode::Expanded), expanded_height());
    }

    #[test]
    fn compact_shows_the_bar_until_you_type_and_expanded_never_collapses() {
        let _theme = zug_ui::ThemeTestGuard::set(zug_ui::ThemeMode::Light);
        let compact = WindowModeConfig::compact();
        let compact_fav = WindowModeConfig::compact_with_favorites();
        let expanded = WindowModeConfig::expanded();

        assert_eq!(
            effective_mode(&compact, true),
            WindowMode::Compact,
            "empty query in Compact is bar only"
        );
        assert_eq!(
            effective_mode(&compact, false),
            WindowMode::Expanded,
            "typing in Compact opens the list"
        );
        assert_eq!(effective_mode(&expanded, true), WindowMode::Expanded);
        assert_eq!(effective_mode(&expanded, false), WindowMode::Expanded);
        assert_eq!(
            effective_mode(&compact_fav, true),
            WindowMode::Compact,
            "favorites do not change the bar-only rule"
        );
        assert_eq!(effective_height(&compact, true), compact_height());
        assert_eq!(effective_height(&compact, false), expanded_height());
        assert_eq!(effective_height(&expanded, true), expanded_height());

        assert!(shows_favorites_strip(&compact_fav));
        assert!(!shows_favorites_strip(&compact));
        assert!(!shows_favorites_strip(&expanded));
        // Even with the toggle stored, Expanded never paints the strip.
        let expanded_with_toggle = WindowModeConfig {
            mode: WindowMode::Expanded,
            show_favorites_in_compact: true,
        };
        assert!(!shows_favorites_strip(&expanded_with_toggle));

        assert!(
            WindowModeConfig::compact().window_tint()
                == Tokens::get().palette(zug_ui::ThemeMode::Light).compact_bg
        );
        assert!(expanded.window_tint() == Tokens::get().palette(zug_ui::ThemeMode::Light).bg);
        assert!(!compact.is_expanded());
        assert!(expanded.is_expanded());
    }

    #[test]
    fn container_never_resizes_with_mode_or_animation() {
        // The OS window stays at the token size in both modes and at
        // every animation frame — no `SetWindowPos`, no flicker.
        assert_eq!(container_width(), Tokens::get().layout.window_width);
        assert_eq!(container_height(), Tokens::get().layout.window_height);
        assert_eq!(container_height(), expanded_height());
        assert_ne!(compact_height(), container_height());

        let mut animator = HeightAnimator::animated(compact_height(), expanded_height());
        for _ in 0..12 {
            animator.advance(ANIMATION_FRAME_MS);
            assert_eq!(container_width(), 750.0, "container width is fixed");
            assert_eq!(container_height(), 474.0, "container height is fixed");
        }
        assert_eq!(animator.height(), expanded_height());
    }

    #[test]
    fn spring_travels_compact_to_expanded_in_180_virtual_ms() {
        let mut animator =
            HeightAnimator::for_transition(WindowMode::Compact, WindowMode::Expanded, false, false);
        assert_eq!(animator.from(), compact_height());
        assert_eq!(animator.to(), expanded_height());
        assert!(!animator.is_instant());
        assert!(!animator.is_settled());
        assert_eq!(animator.height(), compact_height());
        assert_eq!(
            animator.advance(0),
            compact_height(),
            "advance(0) never moves"
        );
        assert_eq!(animator.progress(), 0.0);
        assert!(!animator.is_settled());

        let mid = animator.advance(60);
        assert!(
            mid > compact_height() && mid < expanded_height(),
            "mid-travel height {mid} sits between the endpoints"
        );
        assert!(animator.progress() > 0.0 && animator.progress() < 1.0);

        // Remainder: settles exactly on the target at the budget.
        assert_eq!(animator.advance(120), expanded_height());
        assert_eq!(animator.elapsed_ms(), 180);
        assert_eq!(animator.height(), expanded_height());
        assert!(animator.is_settled());
        assert_eq!(animator.progress(), 1.0);
        // Further virtual time is a no-op: idle ticks never move it.
        assert_eq!(animator.advance(1000), expanded_height());
        assert!(animator.velocity() == 0.0);

        // Reverse travel is symmetric.
        let mut back =
            HeightAnimator::for_transition(WindowMode::Expanded, WindowMode::Compact, false, false);
        assert_eq!(back.advance(180), compact_height());
        assert!(back.is_settled());

        // Pure form agrees with the stepping form.
        assert_eq!(
            height_at(compact_height(), expanded_height(), 0, false, false),
            compact_height()
        );
        assert_eq!(
            height_at(compact_height(), expanded_height(), 180, false, false),
            expanded_height()
        );
        let mid_pure = height_at(compact_height(), expanded_height(), 60, false, false);
        assert!(mid_pure > compact_height() && mid_pure < expanded_height());
    }

    #[test]
    fn reduced_motion_and_fake_clock_snap_to_the_target() {
        for (reduced, fake) in [(true, false), (false, true), (true, true)] {
            let animator = HeightAnimator::new(compact_height(), expanded_height(), reduced, fake);
            assert!(animator.is_instant(), "reduced={reduced} fake={fake}");
            assert_eq!(
                animator.height(),
                expanded_height(),
                "snapped height for reduced={reduced} fake={fake}"
            );
            assert!(animator.is_settled());
            assert_eq!(animator.progress(), 1.0);
            // Stepping a snapped animator is a no-op.
            let mut stepped = animator;
            assert_eq!(stepped.advance(0), expanded_height());
            assert_eq!(stepped.advance(180), expanded_height());
        }

        // `instant` and `for_transition` carry the snap too.
        assert_eq!(
            HeightAnimator::instant(compact_height(), expanded_height()).height(),
            expanded_height()
        );
        let lab_expand =
            HeightAnimator::for_transition(WindowMode::Compact, WindowMode::Expanded, false, true);
        assert_eq!(lab_expand.height(), expanded_height());
        assert!(lab_expand.is_settled());
    }

    #[test]
    fn heights_depend_only_on_virtual_time_and_never_on_the_wall_clock() {
        // Same virtual deltas → bit-identical heights, always.
        let mut first = HeightAnimator::animated(compact_height(), expanded_height());
        let mut second = HeightAnimator::animated(compact_height(), expanded_height());
        for step in [16_u64, 32, 16, 64, 52] {
            assert_eq!(first.advance(step), second.advance(step));
        }
        assert_eq!(first.height(), second.height());

        // Real time passing without virtual advances moves nothing.
        let before = first.height();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(
            first.height(),
            before,
            "wall time must not move a height without explicit advances"
        );
        assert_eq!(first.elapsed_ms(), 180);

        // Source scan: the module itself names no wall-clock read; time
        // enters only as `elapsed_ms` parameters. A `Duration` value is
        // not a clock read — only `::now` reads one.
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
    fn ctrl_digits_resolve_onto_favorites_directly() {
        let strip = sample_strip();
        assert_eq!(strip.len(), 3);
        assert!(!strip.is_empty());

        assert_eq!(
            strip.favorite_for_shortcut(1).map(|f| f.id.as_str()),
            Some("search-files"),
            "Ctrl+1 launches the first favorite"
        );
        assert_eq!(
            strip.favorite_for_shortcut(2).map(|f| f.id.as_str()),
            Some("toggle-hdr")
        );
        assert_eq!(
            strip.favorite_for_shortcut(3).map(|f| f.id.as_str()),
            Some("clipboard-history")
        );
        // Free function and method agree.
        assert_eq!(
            favorite_for_shortcut(&strip, 2),
            strip.favorite_for_shortcut(2)
        );
        // Out of range: 0, beyond the strip, and above 9.
        assert_eq!(strip.favorite_for_shortcut(0), None);
        assert_eq!(strip.favorite_for_shortcut(4), None);
        assert_eq!(strip.favorite_for_shortcut(9), None);
        assert_eq!(strip.favorite_for_shortcut(10), None);
        assert_eq!(strip.favorite_for_shortcut(u8::MAX), None);

        // Inverse mapping for the key chips.
        assert_eq!(shortcut_digit(0), Some(1));
        assert_eq!(shortcut_digit(8), Some(9));
        assert_eq!(shortcut_digit(9), None);

        // Strips truncate at `MAX_FAVORITES` (Ctrl+1..9 is the whole set).
        let nine: FavoritesStrip = FavoritesStrip::new(
            (0..MAX_FAVORITES)
                .map(|i| Favorite::new(format!("fav-{i}"), format!("Favorite {i}")))
                .collect(),
        );
        assert_eq!(nine.len(), MAX_FAVORITES);
        assert_eq!(
            nine.favorite_for_shortcut(9).map(|f| f.title.as_str()),
            Some("Favorite 8")
        );
        let over: Vec<Favorite> = (0..12)
            .map(|i| Favorite::new(format!("f{i}"), format!("F{i}")))
            .collect();
        assert_eq!(FavoritesStrip::new(over).len(), MAX_FAVORITES);

        // Empty strip resolves nothing; defaults are empty.
        assert!(FavoritesStrip::default().is_empty());
        assert_eq!(FavoritesStrip::default().favorite_for_shortcut(1), None);
    }

    #[test]
    fn show_favorites_in_compact_only_affects_the_compact_strip() {
        assert_eq!(favorites_strip_height(true), 44.0);
        assert_eq!(favorites_strip_height(false), 0.0);
        // The strip paints inside the 64 px bar: bar geometry is unchanged.
        assert_eq!(
            compact_content_height(&WindowModeConfig::compact_with_favorites()),
            compact_height()
        );
        assert_eq!(
            compact_content_height(&WindowModeConfig::compact()),
            compact_height()
        );
        assert_eq!(
            compact_content_height(&WindowModeConfig::expanded()),
            expanded_height()
        );
    }

    /// Headless view that paints the component under test in the real
    /// token-sized transparent window.
    struct ShellView {
        config: WindowModeConfig,
        strip: FavoritesStrip,
    }

    impl Render for ShellView {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            compact_shell(&self.config, &self.strip)
        }
    }

    fn render_shell(config: WindowModeConfig, strip: FavoritesStrip) {
        let mut cx = TestAppContext::single();
        let options = cx.update(|cx| crate::window_options(cx));
        let handle = cx
            .update(|cx| cx.open_window(options, |_, cx| cx.new(|_| ShellView { config, strip })))
            .expect("open the shell headlessly");
        let bounds = handle
            .update(&mut cx, |_, window, _| window.bounds())
            .expect("read the opened window bounds");
        // The fixed transparent container: always the token size, in every
        // mode — no OS resize when the mode changes.
        assert_eq!(bounds.size.width, px(750.0));
        assert_eq!(bounds.size.height, px(474.0));
        assert_eq!(bounds.size.width, px(container_width()));
        assert_eq!(bounds.size.height, px(container_height()));
    }

    #[test]
    fn compact_shell_renders_headlessly_in_both_modes() {
        render_shell(WindowModeConfig::compact_with_favorites(), sample_strip());
        render_shell(WindowModeConfig::compact(), sample_strip());
        render_shell(
            WindowModeConfig::compact_with_favorites(),
            FavoritesStrip::default(),
        );
        render_shell(WindowModeConfig::expanded(), sample_strip());
    }

    #[test]
    fn favorites_strip_renders_headlessly_alone() {
        struct StripView {
            strip: FavoritesStrip,
        }

        impl Render for StripView {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                favorites_strip(&self.strip)
            }
        }

        let mut cx = TestAppContext::single();
        let options = cx.update(|cx| crate::window_options(cx));
        let handle = cx
            .update(|cx| {
                cx.open_window(options, |_, cx| {
                    cx.new(|_| StripView {
                        strip: sample_strip(),
                    })
                })
            })
            .expect("open the strip headlessly");
        let bounds = handle
            .update(&mut cx, |_, window, _| window.bounds())
            .expect("read the opened window bounds");
        assert_eq!(bounds.size.width, px(750.0));
        assert_eq!(bounds.size.height, px(474.0));
    }
}
