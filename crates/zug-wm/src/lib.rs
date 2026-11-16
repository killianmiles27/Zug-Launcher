//! Window management crate (`zug-wm`, WIN-01…07 + WIN-17 + WIN-18).
//!
//! Pure layout planner plus dry-run-aware executors:
//!
//! * [`planner`] — pure grid math (halves with the `1/2 → 2/3 → 1/3`
//!   repeat cycle, thirds, quarters, sixths, centre, maximize variants,
//!   fullscreen, reasonable size, move/resize steps and proportional
//!   multi-display mapping). Total and side-effect free, so it is
//!   unit-tested over injected fixtures on any host.
//! * [`types`] — [`MonitorWorkArea`] (`rcWork` coordinates),
//!   [`WindowRect`], [`DesktopWindow`] and the DWM frame-inset
//!   compensation (`frame_inset` + `compensate`).
//! * [`commands`] — the command catalogue (`all_wm_commands`), fuzzy
//!   command search through `zug-search`, and the executor
//!   (`plan_command` → `apply_layout` / `execute`).
//! * [`restore`] — per-HWND restore stack (WIN-07 multi-level undo)
//!   and fullscreen toggle state.
//! * [`switcher`] — WIN-17 fuzzy window switcher: real-window filter,
//!   MRU order, fuzzy search, focus/minimize/close/fullscreen/
//!   minimize-to-tray actions.
//! * [`win32`] — live `EnumWindows` enumeration plus gated Win32
//!   writers. Every writer consults `zug_platform::skip_if_dry_run`
//!   first and records through `zug_platform::applied()` (AGENTS.md
//!   §2.4): maximized windows are `SW_RESTORE`d first and placement
//!   is frame-inset compensated. UIPI-elevated targets are refused
//!   before any call ([`errors::check_uipi`]).
//! * [`config`] — planner tunables (Almost Maximize percent,
//!   Reasonable Size cap, move/resize steps).
//! * [`grid`] — WIN-11 keyboard grid overlay state + gap-aware
//!   cell rects.
//! * [`custom`] — WIN-13 custom dimensions + `zug://wm/...`
//!   deeplinks, WIN-10 exact `(x, y)` / `(w, h)` parsers.
//! * [`layouts`] — WIN-14 multi-window layouts (8/display,
//!   per-setup fingerprinting, others leave/minimize/close).
//! * [`display`] — WIN-15 minimize-on-display + WIN-16 focus
//!   next/previous app window.
//! * [`desktops`] — WIN-18 virtual desktops: pure ordered model
//!   (open/close/rename/switch/move/pin + Auto Close Empty).
//! * [`overlays`] — WIN-19 always-on-top + opacity state.

pub mod commands;
pub mod config;
pub mod custom;
pub mod desktops;
pub mod display;
pub mod errors;
pub mod grid;
pub mod layouts;
pub mod overlays;
pub mod planner;
pub mod restore;
pub mod switcher;
pub mod types;
pub mod win32;

pub use commands::{
    all_wm_commands, apply_layout, command_by_id, execute, find_commands, plan_command, CommandHit,
    ExecContext, LayoutOutcome, WmAction, WmCommand,
};
pub use config::WmConfig;
pub use custom::{parse_pair, CustomSpec, Dimension, WmDeeplink};
pub use desktops::{
    auto_close_plan, default_desktop_name, next_desktop, prev_desktop, validate_desktop_name,
    validate_desktop_number, DesktopModel, VirtualDesktop, MAX_DESKTOPS, MAX_DESKTOP_NAME_CHARS,
};
pub use display::{apply_focus_cycle, minimize_on_display, next_focus_window, windows_on_display};
pub use errors::{check_uipi, WmError};
pub use grid::{
    apply_grid_rect, cell_rect, parse_grid_cell, range_rect, GridCell, GridSpec, GridState,
};
pub use layouts::{
    apply_layout_multi, plan_layout, save_current_layout, two_column_layout, Layout, LayoutTile,
    MonitorSetup, OthersAction, MAX_LAYOUT_WINDOWS,
};
pub use overlays::{OpacityState, TopmostState};
pub use planner::{
    almost_maximize_rect, apply_gaps, center_rect, fullscreen_rect, grid_cell_rect,
    grid_range_rect, half_fraction_rect, half_rect, inset_work_area, make_larger, make_smaller,
    map_rect_with_dpi, map_to_monitor, maximize_height_rect, maximize_rect, maximize_width_rect,
    move_rect, move_to_edge_rect, move_to_position, needs_restore, next_display, next_half_step,
    plan_half_cyclic, prev_display, quarter_rect, reasonable_rect, resize_height, resize_to,
    resize_width, scale_rect, sixth_rect, third_rect, Fourth, HalfSide, HalfStep, MoveDirection,
    Quarter, Sixth, ThirdKind, HALF_CYCLE,
};
pub use restore::{FullscreenTracker, RestoreStack};
pub use switcher::{
    action_id, apply_switcher_action, filter_real_windows, mru_order, search_windows, ScoredWindow,
    SwitcherAction, SwitcherContext, SWITCHER_ACTION_IDS,
};
pub use types::{
    compensate, frame_inset, ApplyOutcome, DesktopWindow, FrameInset, MonitorWorkArea, Placement,
    WindowRect, WmGaps, ALPHA_OPAQUE, LWA_ALPHA, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOWMAXIMIZED, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
};
pub use win32::{
    check_uipi_elevation, close_desktop_gated, destroy_window_gated, enumerate_windows,
    fixture_monitors, fixture_windows, frame_inset_for, is_window_on_current_desktop_gated,
    move_window_gated, move_window_to_desktop_gated, open_desktop_gated,
    pin_window_to_all_desktops_gated, rename_desktop_gated, restore_window_gated,
    set_foreground_gated, set_opacity_gated, set_topmost_gated, show_window_gated,
    switch_desktop_gated, unpin_window_from_all_desktops_gated, window_desktop_id_gated,
};

// `zug_platform::lab_mode()` and `ZUG_DRY_RUN` are process-wide, so every
// test that toggles either takes this one lock (see zug-clip).
#[cfg(test)]
static TEST_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_ENV.lock().expect("zug-wm env lock poisoned")
}
