//! Window commands: catalogue + search + dry-run-aware executor
//! (WIN-01…07, WIN-08…16, WIN-17, WIN-19).
//!
//! [`all_wm_commands`] is the single source of truth for every command
//! the task names. Each entry pairs a stable id and a Verb+Object
//! title with the keywords/aliases the fuzzy ranker searches, so
//! "left half", "snap left" and "move window left" all find
//! `window-left-half` through the same `zug-search` pipeline the
//! launcher uses. [`find_commands`] proves it.
//!
//! The executor is split in two: [`plan_command`] is pure (any host,
//! injected fixtures) and returns a [`LayoutOutcome`]; [`apply_layout`]
//! commits it through [`crate::win32`] (dry-run gated, `SW_RESTORE`
//! first for maximized windows, frame-inset compensated) and pushes
//! the previous rect onto the [`crate::restore::RestoreStack`] for
//! Undo (WIN-07).

use zug_search::{rank, ItemKind, ScoredItem, SearchItem};

use crate::config::WmConfig;
use crate::custom::CustomSpec;
use crate::errors::{check_uipi, WmError};
use crate::planner::{self, Fourth, HalfSide, HalfStep, MoveDirection, Quarter, Sixth, ThirdKind};
use crate::restore::{FullscreenTracker, RestoreStack};
use crate::types::{
    compensate, ApplyOutcome, DesktopWindow, FrameInset, MonitorWorkArea, WindowRect, WmGaps,
};
use crate::{display, layouts, overlays, win32};

/// One layout/switcher action a command performs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WmAction {
    /// Snap to a half (WIN-01); repeats cycle `1/2 → 2/3 → 1/3`.
    Half(HalfSide),
    /// Snap to a third (WIN-02).
    Third(ThirdKind),
    /// Snap to a quarter (WIN-03).
    Quarter(Quarter),
    /// Snap to a vertical fourth (WIN-03).
    Fourth(Fourth),
    /// Snap to a sixth (WIN-04 spec file).
    Sixth(Sixth),
    /// Centre, keeping size (WIN-06).
    Center,
    /// Maximize the work area (WIN-05).
    Maximize,
    /// Maximize width only (WIN-05).
    MaximizeWidth,
    /// Maximize height only (WIN-05).
    MaximizeHeight,
    /// Almost Maximize, configured percent (WIN-04/05).
    AlmostMaximize,
    /// Toggle fullscreen (WIN-04/07).
    FullscreenToggle,
    /// Reasonable Size (WIN-06).
    ReasonableSize,
    /// Make Larger / Make Smaller (WIN-04).
    MakeLarger,
    /// Make Smaller.
    MakeSmaller,
    /// Move by the configured step (WIN-06).
    Move(MoveDirection),
    /// Increase width step (WIN-06).
    IncreaseWidth,
    /// Decrease width step (WIN-06).
    DecreaseWidth,
    /// Increase height step (WIN-06).
    IncreaseHeight,
    /// Decrease height step (WIN-06).
    DecreaseHeight,
    /// Move to the next display, keeping proportional rect (WIN-05);
    /// DPI-scaled per WIN-09 (equal DPI is the plain proportional map).
    NextDisplay,
    /// Move to the previous display (WIN-05 + WIN-09 DPI-scaled).
    PrevDisplay,
    /// Undo: restore the previous size & position (WIN-07).
    Undo,
    /// Open the WIN-17 fuzzy window switcher (no layout target).
    OpenSwitcher,
    /// Move to the screen edge in `MoveDirection`, preserving size
    /// (WIN-08, gap-aware via the screen gap).
    MoveToEdge(MoveDirection),
    /// Move to exact position `(x, y)`, preserving size (WIN-10).
    MoveToPosition {
        /// Left edge in virtual-desktop pixels.
        x: i32,
        /// Top edge in virtual-desktop pixels.
        y: i32,
    },
    /// Resize to exact size `(width, height)`, preserving position (WIN-10).
    ResizeTo {
        /// Width in physical pixels.
        width: i32,
        /// Height in physical pixels.
        height: i32,
    },
    /// Toggle the keyboard grid overlay (WIN-11; state model in
    /// [`crate::grid::GridState`], no layout target here).
    ToggleGridOverlay,
    /// Set screen/window gaps (WIN-12; settings write, no Win32 call).
    SetWindowGaps {
        /// Screen gap in pixels.
        screen_gap: i32,
        /// Window gap in pixels.
        window_gap: i32,
    },
    /// Place per a custom spec: points/percentages, negative
    /// offsets allowed (WIN-13; see [`crate::custom::CustomSpec`]).
    CustomPlace(CustomSpec),
    /// Save the current windows as a named layout (WIN-14).
    SaveCurrentLayout,
    /// Apply the two-column demo layout (WIN-14).
    ApplyDemoLayout,
    /// Minimize every visible window on this display (WIN-15).
    MinimizeOnDisplay,
    /// Focus the next window of the same app (WIN-16).
    FocusNextApp,
    /// Focus the previous window of the same app (WIN-16).
    FocusPrevApp,
    /// Toggle always-on-top (WIN-19).
    ToggleTopmost,
    /// One opacity step toward opaque (WIN-19).
    IncreaseOpacity,
    /// One opacity step toward transparent (WIN-19).
    DecreaseOpacity,
}

/// One command in the catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WmCommand {
    /// Stable id (`window-left-half`).
    pub id: &'static str,
    /// Display title (Verb + Object).
    pub title: &'static str,
    /// Short subtitle shown under the title.
    pub subtitle: &'static str,
    /// Lowercase match terms.
    pub keywords: &'static [&'static str],
    /// Extra names the row also answers to.
    pub aliases: &'static [&'static str],
    /// The action [`execute`] performs.
    pub action: WmAction,
    /// Owning feature id (for reporting).
    pub feature: &'static str,
}

/// Every window command (WIN-01…07, WIN-08…16, WIN-17, WIN-19).
///
/// Ids are stable slugs used by settings and shortcuts.
pub fn all_wm_commands() -> Vec<WmCommand> {
    vec![
        // WIN-01 — Halves (repeat cycles 1/2 → 2/3 → 1/3).
        WmCommand {
            id: "window-left-half",
            title: "Move Window to Left Half",
            subtitle: "Snap to the left half; repeat to cycle 1/2, 2/3, 1/3",
            keywords: &["window", "snap", "tile", "resize", "half", "left"],
            aliases: &["left half", "snap left", "half left"],
            action: WmAction::Half(HalfSide::Left),
            feature: "WIN-01",
        },
        WmCommand {
            id: "window-right-half",
            title: "Move Window to Right Half",
            subtitle: "Snap to the right half; repeat to cycle 1/2, 2/3, 1/3",
            keywords: &["window", "snap", "tile", "resize", "half", "right"],
            aliases: &["right half", "snap right", "half right"],
            action: WmAction::Half(HalfSide::Right),
            feature: "WIN-01",
        },
        WmCommand {
            id: "window-top-half",
            title: "Move Window to Top Half",
            subtitle: "Snap to the top half; repeat to cycle 1/2, 2/3, 1/3",
            keywords: &["window", "snap", "tile", "resize", "half", "top"],
            aliases: &["top half", "snap top", "half top"],
            action: WmAction::Half(HalfSide::Top),
            feature: "WIN-01",
        },
        WmCommand {
            id: "window-bottom-half",
            title: "Move Window to Bottom Half",
            subtitle: "Snap to the bottom half; repeat to cycle 1/2, 2/3, 1/3",
            keywords: &["window", "snap", "tile", "resize", "half", "bottom"],
            aliases: &["bottom half", "snap bottom", "half bottom"],
            action: WmAction::Half(HalfSide::Bottom),
            feature: "WIN-01",
        },
        // WIN-02 — Thirds & two-thirds.
        WmCommand {
            id: "window-first-third",
            title: "Move Window to First Third",
            subtitle: "Snap to the first third column",
            keywords: &["window", "snap", "tile", "resize", "third", "first"],
            aliases: &["first third", "third left", "one third left"],
            action: WmAction::Third(ThirdKind::FirstThird),
            feature: "WIN-02",
        },
        WmCommand {
            id: "window-center-third",
            title: "Move Window to Center Third",
            subtitle: "Snap to the center third column",
            keywords: &[
                "window", "snap", "tile", "resize", "third", "center", "middle",
            ],
            aliases: &["center third", "middle third", "third center"],
            action: WmAction::Third(ThirdKind::CenterThird),
            feature: "WIN-02",
        },
        WmCommand {
            id: "window-last-third",
            title: "Move Window to Last Third",
            subtitle: "Snap to the last third column",
            keywords: &["window", "snap", "tile", "resize", "third", "last", "right"],
            aliases: &["last third", "third right", "one third right"],
            action: WmAction::Third(ThirdKind::LastThird),
            feature: "WIN-02",
        },
        WmCommand {
            id: "window-first-two-thirds",
            title: "Move Window to First Two Thirds",
            subtitle: "Snap to the first two thirds (wide, left)",
            keywords: &[
                "window",
                "snap",
                "tile",
                "resize",
                "third",
                "two thirds",
                "wide",
            ],
            aliases: &["first two thirds", "two thirds left"],
            action: WmAction::Third(ThirdKind::FirstTwoThirds),
            feature: "WIN-02",
        },
        WmCommand {
            id: "window-last-two-thirds",
            title: "Move Window to Last Two Thirds",
            subtitle: "Snap to the last two thirds (wide, right)",
            keywords: &[
                "window",
                "snap",
                "tile",
                "resize",
                "third",
                "two thirds",
                "wide",
            ],
            aliases: &["last two thirds", "two thirds right"],
            action: WmAction::Third(ThirdKind::LastTwoThirds),
            feature: "WIN-02",
        },
        // WIN-03 — Quarters & fourths.
        WmCommand {
            id: "window-top-left-quarter",
            title: "Move Window to Top Left Quarter",
            subtitle: "Snap to the top-left quarter",
            keywords: &["window", "snap", "tile", "resize", "quarter", "top", "left"],
            aliases: &["top left quarter", "quarter top left"],
            action: WmAction::Quarter(Quarter::TopLeft),
            feature: "WIN-03",
        },
        WmCommand {
            id: "window-top-right-quarter",
            title: "Move Window to Top Right Quarter",
            subtitle: "Snap to the top-right quarter",
            keywords: &[
                "window", "snap", "tile", "resize", "quarter", "top", "right",
            ],
            aliases: &["top right quarter", "quarter top right"],
            action: WmAction::Quarter(Quarter::TopRight),
            feature: "WIN-03",
        },
        WmCommand {
            id: "window-bottom-left-quarter",
            title: "Move Window to Bottom Left Quarter",
            subtitle: "Snap to the bottom-left quarter",
            keywords: &[
                "window", "snap", "tile", "resize", "quarter", "bottom", "left",
            ],
            aliases: &["bottom left quarter", "quarter bottom left"],
            action: WmAction::Quarter(Quarter::BottomLeft),
            feature: "WIN-03",
        },
        WmCommand {
            id: "window-bottom-right-quarter",
            title: "Move Window to Bottom Right Quarter",
            subtitle: "Snap to the bottom-right quarter",
            keywords: &[
                "window", "snap", "tile", "resize", "quarter", "bottom", "right",
            ],
            aliases: &["bottom right quarter", "quarter bottom right"],
            action: WmAction::Quarter(Quarter::BottomRight),
            feature: "WIN-03",
        },
        WmCommand {
            id: "window-first-fourth",
            title: "Move Window to First Fourth",
            subtitle: "Snap to the first vertical fourth",
            keywords: &["window", "snap", "tile", "resize", "fourth", "first"],
            aliases: &["first fourth", "fourth left"],
            action: WmAction::Fourth(Fourth::First),
            feature: "WIN-03",
        },
        WmCommand {
            id: "window-second-fourth",
            title: "Move Window to Second Fourth",
            subtitle: "Snap to the second vertical fourth",
            keywords: &["window", "snap", "tile", "resize", "fourth", "second"],
            aliases: &["second fourth"],
            action: WmAction::Fourth(Fourth::Second),
            feature: "WIN-03",
        },
        WmCommand {
            id: "window-third-fourth",
            title: "Move Window to Third Fourth",
            subtitle: "Snap to the third vertical fourth",
            keywords: &["window", "snap", "tile", "resize", "fourth", "third"],
            aliases: &["third fourth"],
            action: WmAction::Fourth(Fourth::Third),
            feature: "WIN-03",
        },
        WmCommand {
            id: "window-fourth-fourth",
            title: "Move Window to Fourth Fourth",
            subtitle: "Snap to the last vertical fourth",
            keywords: &[
                "window", "snap", "tile", "resize", "fourth", "fourth", "last",
            ],
            aliases: &["fourth fourth", "last fourth"],
            action: WmAction::Fourth(Fourth::Fourth),
            feature: "WIN-03",
        },
        // WIN-04 — Sixths + Center/Almost Maximize/Maximize/Fullscreen/Make larger/smaller.
        WmCommand {
            id: "window-top-left-sixth",
            title: "Move Window to Top Left Sixth",
            subtitle: "Snap to the top-left sixth",
            keywords: &["window", "snap", "tile", "resize", "sixth", "top", "left"],
            aliases: &["top left sixth"],
            action: WmAction::Sixth(Sixth::TopLeft),
            feature: "WIN-04",
        },
        WmCommand {
            id: "window-top-center-sixth",
            title: "Move Window to Top Center Sixth",
            subtitle: "Snap to the top-center sixth",
            keywords: &["window", "snap", "tile", "resize", "sixth", "top", "center"],
            aliases: &["top center sixth"],
            action: WmAction::Sixth(Sixth::TopCenter),
            feature: "WIN-04",
        },
        WmCommand {
            id: "window-top-right-sixth",
            title: "Move Window to Top Right Sixth",
            subtitle: "Snap to the top-right sixth",
            keywords: &["window", "snap", "tile", "resize", "sixth", "top", "right"],
            aliases: &["top right sixth"],
            action: WmAction::Sixth(Sixth::TopRight),
            feature: "WIN-04",
        },
        WmCommand {
            id: "window-bottom-left-sixth",
            title: "Move Window to Bottom Left Sixth",
            subtitle: "Snap to the bottom-left sixth",
            keywords: &[
                "window", "snap", "tile", "resize", "sixth", "bottom", "left",
            ],
            aliases: &["bottom left sixth"],
            action: WmAction::Sixth(Sixth::BottomLeft),
            feature: "WIN-04",
        },
        WmCommand {
            id: "window-bottom-center-sixth",
            title: "Move Window to Bottom Center Sixth",
            subtitle: "Snap to the bottom-center sixth",
            keywords: &[
                "window", "snap", "tile", "resize", "sixth", "bottom", "center",
            ],
            aliases: &["bottom center sixth"],
            action: WmAction::Sixth(Sixth::BottomCenter),
            feature: "WIN-04",
        },
        WmCommand {
            id: "window-bottom-right-sixth",
            title: "Move Window to Bottom Right Sixth",
            subtitle: "Snap to the bottom-right sixth",
            keywords: &[
                "window", "snap", "tile", "resize", "sixth", "bottom", "right",
            ],
            aliases: &["bottom right sixth"],
            action: WmAction::Sixth(Sixth::BottomRight),
            feature: "WIN-04",
        },
        WmCommand {
            id: "center-window",
            title: "Center Window",
            subtitle: "Center the window, keeping its size",
            keywords: &["window", "snap", "center", "centre", "middle"],
            aliases: &["center", "centre window"],
            action: WmAction::Center,
            feature: "WIN-04",
        },
        WmCommand {
            id: "almost-maximize-window",
            title: "Almost Maximize Window",
            subtitle: "Center the window at 90% of the work area",
            keywords: &["window", "snap", "maximize", "almost", "ninety"],
            aliases: &["almost maximize", "almost maximize window", "90 percent"],
            action: WmAction::AlmostMaximize,
            feature: "WIN-04",
        },
        WmCommand {
            id: "maximize-window",
            title: "Maximize Window",
            subtitle: "Fill the work area",
            keywords: &["window", "maximize", "fullscreen", "full"],
            aliases: &["maximize", "maximize window"],
            action: WmAction::Maximize,
            feature: "WIN-05",
        },
        WmCommand {
            id: "maximize-window-width",
            title: "Maximize Window Width",
            subtitle: "Fill the width, keep height",
            keywords: &["window", "maximize", "width"],
            aliases: &["maximize width", "max width"],
            action: WmAction::MaximizeWidth,
            feature: "WIN-05",
        },
        WmCommand {
            id: "maximize-window-height",
            title: "Maximize Window Height",
            subtitle: "Fill the height, keep width",
            keywords: &["window", "maximize", "height"],
            aliases: &["maximize height", "max height"],
            action: WmAction::MaximizeHeight,
            feature: "WIN-05",
        },
        WmCommand {
            id: "toggle-fullscreen",
            title: "Toggle Fullscreen",
            subtitle: "Fullscreen the window; repeat to restore",
            keywords: &["window", "fullscreen", "full", "toggle", "kiosk"],
            aliases: &["fullscreen", "toggle fullscreen", "full screen"],
            action: WmAction::FullscreenToggle,
            feature: "WIN-07",
        },
        WmCommand {
            id: "make-window-larger",
            title: "Make Window Larger",
            subtitle: "Scale the window up about its center",
            keywords: &["window", "larger", "bigger", "grow", "scale"],
            aliases: &["make larger", "larger window", "grow window"],
            action: WmAction::MakeLarger,
            feature: "WIN-04",
        },
        WmCommand {
            id: "make-window-smaller",
            title: "Make Window Smaller",
            subtitle: "Scale the window down about its center",
            keywords: &["window", "smaller", "shrink", "scale"],
            aliases: &["make smaller", "smaller window", "shrink window"],
            action: WmAction::MakeSmaller,
            feature: "WIN-04",
        },
        // WIN-05 — Multi-display.
        WmCommand {
            id: "window-next-display",
            title: "Move Window to Next Display",
            subtitle: "Keep proportional position on the next monitor",
            keywords: &["window", "display", "monitor", "screen", "next"],
            aliases: &["next display", "next monitor", "move to next screen"],
            action: WmAction::NextDisplay,
            feature: "WIN-05",
        },
        WmCommand {
            id: "window-previous-display",
            title: "Move Window to Previous Display",
            subtitle: "Keep proportional position on the previous monitor",
            keywords: &["window", "display", "monitor", "screen", "previous"],
            aliases: &[
                "previous display",
                "previous monitor",
                "move to previous screen",
            ],
            action: WmAction::PrevDisplay,
            feature: "WIN-05",
        },
        // WIN-06 — Move/Resize steps + Reasonable Size.
        WmCommand {
            id: "move-window-up",
            title: "Move Window Up",
            subtitle: "Nudge the window up by one step",
            keywords: &["window", "move", "up", "nudge"],
            aliases: &["move up", "window up"],
            action: WmAction::Move(MoveDirection::Up),
            feature: "WIN-06",
        },
        WmCommand {
            id: "move-window-down",
            title: "Move Window Down",
            subtitle: "Nudge the window down by one step",
            keywords: &["window", "move", "down", "nudge"],
            aliases: &["move down", "window down"],
            action: WmAction::Move(MoveDirection::Down),
            feature: "WIN-06",
        },
        WmCommand {
            id: "move-window-left",
            title: "Move Window Left",
            subtitle: "Nudge the window left by one step",
            keywords: &["window", "move", "left", "nudge"],
            aliases: &["move left", "window left"],
            action: WmAction::Move(MoveDirection::Left),
            feature: "WIN-06",
        },
        WmCommand {
            id: "move-window-right",
            title: "Move Window Right",
            subtitle: "Nudge the window right by one step",
            keywords: &["window", "move", "right", "nudge"],
            aliases: &["move right", "window right"],
            action: WmAction::Move(MoveDirection::Right),
            feature: "WIN-06",
        },
        WmCommand {
            id: "reasonable-window-size",
            title: "Set Reasonable Size",
            subtitle: "60% of the work area, capped at 1025x900",
            keywords: &["window", "reasonable", "size", "sixty"],
            aliases: &["reasonable size", "set reasonable size"],
            action: WmAction::ReasonableSize,
            feature: "WIN-06",
        },
        WmCommand {
            id: "increase-window-width",
            title: "Increase Window Width",
            subtitle: "Grow the window wider by one step",
            keywords: &["window", "increase", "width", "grow"],
            aliases: &["increase width", "wider window"],
            action: WmAction::IncreaseWidth,
            feature: "WIN-06",
        },
        WmCommand {
            id: "decrease-window-width",
            title: "Decrease Window Width",
            subtitle: "Shrink the window narrower by one step",
            keywords: &["window", "decrease", "width", "shrink"],
            aliases: &["decrease width", "narrower window"],
            action: WmAction::DecreaseWidth,
            feature: "WIN-06",
        },
        WmCommand {
            id: "increase-window-height",
            title: "Increase Window Height",
            subtitle: "Grow the window taller by one step",
            keywords: &["window", "increase", "height", "grow"],
            aliases: &["increase height", "taller window"],
            action: WmAction::IncreaseHeight,
            feature: "WIN-06",
        },
        WmCommand {
            id: "decrease-window-height",
            title: "Decrease Window Height",
            subtitle: "Shrink the window shorter by one step",
            keywords: &["window", "decrease", "height", "shrink"],
            aliases: &["decrease height", "shorter window"],
            action: WmAction::DecreaseHeight,
            feature: "WIN-06",
        },
        // WIN-07 — Undo / restore.
        WmCommand {
            id: "restore-window-position",
            title: "Restore Previous Window Size & Position",
            subtitle: "Undo the last window move",
            keywords: &["window", "restore", "undo", "previous", "position"],
            aliases: &["restore previous", "undo window move", "restore window"],
            action: WmAction::Undo,
            feature: "WIN-07",
        },
        // WIN-17 — Switcher opener.
        WmCommand {
            id: "switch-windows",
            title: "Switch Windows",
            subtitle: "Fuzzy window switcher (MRU, minimize, close)",
            keywords: &["switch", "window", "alt", "tab", "switcher"],
            aliases: &["switch window", "window switcher", "alt tab"],
            action: WmAction::OpenSwitcher,
            feature: "WIN-17",
        },
        // WIN-08 — Move to screen edge (size preserved, gap-aware).
        WmCommand {
            id: "move-window-to-top-edge",
            title: "Move Window to Top Edge",
            subtitle: "Move to the top edge, keeping size",
            keywords: &["window", "snap", "tile", "resize", "edge", "top"],
            aliases: &["top edge", "move to top edge"],
            action: WmAction::MoveToEdge(MoveDirection::Up),
            feature: "WIN-08",
        },
        WmCommand {
            id: "move-window-to-bottom-edge",
            title: "Move Window to Bottom Edge",
            subtitle: "Move to the bottom edge, keeping size",
            keywords: &["window", "snap", "tile", "resize", "edge", "bottom"],
            aliases: &["bottom edge", "move to bottom edge"],
            action: WmAction::MoveToEdge(MoveDirection::Down),
            feature: "WIN-08",
        },
        WmCommand {
            id: "move-window-to-left-edge",
            title: "Move Window to Left Edge",
            subtitle: "Move to the left edge, keeping size",
            keywords: &["window", "snap", "tile", "resize", "edge", "left"],
            aliases: &["left edge", "move to left edge"],
            action: WmAction::MoveToEdge(MoveDirection::Left),
            feature: "WIN-08",
        },
        WmCommand {
            id: "move-window-to-right-edge",
            title: "Move Window to Right Edge",
            subtitle: "Move to the right edge, keeping size",
            keywords: &["window", "snap", "tile", "resize", "edge", "right"],
            aliases: &["right edge", "move to right edge"],
            action: WmAction::MoveToEdge(MoveDirection::Right),
            feature: "WIN-08",
        },
        // WIN-10 — Exact position / size.
        WmCommand {
            id: "move-window-to-position",
            title: "Move Window to Position",
            subtitle: "Move to exact x,y (e.g. 100,100)",
            keywords: &[
                "window", "snap", "tile", "resize", "move", "exact", "position",
            ],
            aliases: &["move to position", "exact position"],
            action: WmAction::MoveToPosition { x: 100, y: 100 },
            feature: "WIN-10",
        },
        WmCommand {
            id: "resize-window-to-size",
            title: "Resize Window to Size",
            subtitle: "Resize to exact w,h (e.g. 800,600)",
            keywords: &["window", "snap", "tile", "resize", "exact", "size"],
            aliases: &["resize to size", "exact size"],
            action: WmAction::ResizeTo {
                width: 800,
                height: 600,
            },
            feature: "WIN-10",
        },
        // WIN-11 — Keyboard grid overlay.
        WmCommand {
            id: "toggle-grid-overlay",
            title: "Toggle Grid Overlay",
            subtitle: "Keyboard grid: type cell letters to place",
            keywords: &["window", "snap", "tile", "resize", "grid", "overlay"],
            aliases: &["grid overlay", "grid", "overlay"],
            action: WmAction::ToggleGridOverlay,
            feature: "WIN-11",
        },
        // WIN-12 — Window & screen gaps.
        WmCommand {
            id: "set-window-gaps",
            title: "Set Window Gaps",
            subtitle: "Screen gap 8, window gap 8",
            keywords: &["window", "snap", "tile", "resize", "gaps", "screen"],
            aliases: &["window gaps", "screen gap", "gaps"],
            action: WmAction::SetWindowGaps {
                screen_gap: 8,
                window_gap: 8,
            },
            feature: "WIN-12",
        },
        // WIN-13 — Custom placement (points/percent, deeplinks).
        WmCommand {
            id: "place-window-custom",
            title: "Place Window Custom",
            subtitle: "Custom x,y,w,h in points or percent; zug://wm/…",
            keywords: &[
                "window", "snap", "tile", "resize", "custom", "position", "size",
            ],
            aliases: &["custom window", "place custom", "custom placement"],
            action: WmAction::CustomPlace(CustomSpec::centred_half()),
            feature: "WIN-13",
        },
        // WIN-14 — Layouts.
        WmCommand {
            id: "save-current-layout",
            title: "Save Current Layout",
            subtitle: "Save the current windows as a named layout",
            keywords: &[
                "window", "snap", "tile", "resize", "layout", "save", "current",
            ],
            aliases: &["save layout", "save current"],
            action: WmAction::SaveCurrentLayout,
            feature: "WIN-14",
        },
        WmCommand {
            id: "apply-two-column-layout",
            title: "Apply Two Column Layout",
            subtitle: "Place windows as left/right columns",
            keywords: &[
                "window", "snap", "tile", "resize", "layout", "columns", "two",
            ],
            aliases: &["two column layout", "apply layout"],
            action: WmAction::ApplyDemoLayout,
            feature: "WIN-14",
        },
        // WIN-15 — Minimize on this display.
        WmCommand {
            id: "minimize-windows-on-display",
            title: "Minimize Windows on This Display",
            subtitle: "Minimize visible windows on the current monitor",
            keywords: &[
                "window", "snap", "tile", "resize", "minimize", "display", "monitor",
            ],
            aliases: &["minimize on display", "minimize this display"],
            action: WmAction::MinimizeOnDisplay,
            feature: "WIN-15",
        },
        // WIN-16 — Focus next/previous app window.
        WmCommand {
            id: "focus-next-app-window",
            title: "Focus Next App Window",
            subtitle: "Cycle to the next window of this app",
            keywords: &["window", "snap", "tile", "resize", "focus", "next", "app"],
            aliases: &["next app window", "focus next"],
            action: WmAction::FocusNextApp,
            feature: "WIN-16",
        },
        WmCommand {
            id: "focus-previous-app-window",
            title: "Focus Previous App Window",
            subtitle: "Cycle to the previous window of this app",
            keywords: &[
                "window", "snap", "tile", "resize", "focus", "previous", "app",
            ],
            aliases: &["previous app window", "focus previous"],
            action: WmAction::FocusPrevApp,
            feature: "WIN-16",
        },
        // WIN-19 — Always on top / transparency.
        WmCommand {
            id: "toggle-always-on-top",
            title: "Toggle Always on Top",
            subtitle: "Pin or unpin the window above others",
            keywords: &["pin", "window", "topmost", "always", "top"],
            aliases: &["always on top", "pin window", "topmost"],
            action: WmAction::ToggleTopmost,
            feature: "WIN-19",
        },
        WmCommand {
            id: "increase-window-opacity",
            title: "Increase Window Opacity",
            subtitle: "More opaque (Win32 alpha up)",
            keywords: &["window", "opacity", "transparent", "alpha"],
            aliases: &["opacity up", "more opaque"],
            action: WmAction::IncreaseOpacity,
            feature: "WIN-19",
        },
        WmCommand {
            id: "decrease-window-opacity",
            title: "Decrease Window Opacity",
            subtitle: "More transparent (Win32 alpha down)",
            keywords: &["window", "opacity", "transparent", "alpha"],
            aliases: &["opacity down", "more transparent", "transparency"],
            action: WmAction::DecreaseOpacity,
            feature: "WIN-19",
        },
    ]
}

/// All commands as rankable [`SearchItem`]s (kind `Command`).
pub fn wm_search_items() -> Vec<SearchItem> {
    all_wm_commands()
        .into_iter()
        .map(|command| {
            SearchItem::new(command.id, command.title, ItemKind::Command)
                .subtitle(command.subtitle)
                .keywords(command.keywords.iter().map(|word| word.to_string()))
                .aliases(command.aliases.iter().map(|word| word.to_string()))
        })
        .collect()
}

/// One command hit: the command plus its rank.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandHit {
    /// The hit command.
    pub command: WmCommand,
    /// Its rank breakdown.
    pub score: ScoredItem,
}

/// Fuzzy-searches the window commands for `query`, best first.
/// An empty query returns the catalogue order.
pub fn find_commands(query: &str) -> Vec<CommandHit> {
    let commands = all_wm_commands();
    if query.trim().is_empty() {
        return commands
            .into_iter()
            .map(|command| CommandHit {
                command,
                score: ScoredItem {
                    item: SearchItem::new(command.id, command.title, ItemKind::Command),
                    breakdown: empty_breakdown(),
                },
            })
            .collect();
    }
    let items = wm_search_items();
    let by_id = |id: &str| commands.iter().find(|command| command.id == id).copied();
    rank(query, &items)
        .into_iter()
        .filter_map(|score| {
            let command = by_id(&score.item.id)?;
            Some(CommandHit { command, score })
        })
        .collect()
}

/// Finds the [`WmCommand`] with `id`, if any.
pub fn command_by_id(id: &str) -> Option<WmCommand> {
    all_wm_commands()
        .into_iter()
        .find(|command| command.id == id)
}

/// Neutral breakdown for the empty-query case.
fn empty_breakdown() -> zug_search::ScoreBreakdown {
    use zug_search::{FieldKind, Sensitivity};
    zug_search::ScoreBreakdown {
        total: 1.0,
        tier: 2,
        match_score: 1.0,
        field: FieldKind::Title,
        field_weight: FieldKind::Title.weight(),
        position_bonus: 0.0,
        typo_penalty: 0.0,
        gap_penalty: 0.0,
        length_penalty: 0.0,
        frecency: 0.0,
        query_learning: 0.0,
        type_prior: ItemKind::Command.type_prior(),
        popularity_prior: 0.0,
        vendor_penalty: 0.0,
        sensitivity_min: Sensitivity::Medium.min_score(),
    }
}

/// Everything one command execution needs to know about the window.
pub struct ExecContext {
    /// The target window handle.
    pub hwnd: isize,
    /// The window's current visible rect.
    pub current: WindowRect,
    /// The monitor the window is on (work area).
    pub monitor: MonitorWorkArea,
    /// Every monitor, for Next/Previous Display.
    pub monitors: Vec<MonitorWorkArea>,
    /// Index of [`ExecContext::monitor`] inside `monitors`.
    pub monitor_index: usize,
    /// Invisible-border inset for `hwnd`.
    pub frame_inset: FrameInset,
    /// Whether the window is maximized (`SW_RESTORE` first).
    pub is_maximized: bool,
    /// Whether the target is elevated (UIPI guard).
    pub window_elevated: bool,
    /// Whether the launcher is elevated (UIPI guard).
    pub self_elevated: bool,
    /// Layout tunables.
    pub config: WmConfig,
    /// Screen/window gaps (WIN-12; zero by default = pre-gap layout).
    pub gaps: WmGaps,
    /// Whether the window is currently always-on-top (WIN-19).
    pub is_topmost: bool,
    /// Current Win32 alpha for opacity steps (WIN-19; `255` = opaque).
    pub opacity: u8,
    /// Every window known to the session (WIN-15/16; may be empty
    /// for single-window commands).
    pub windows: Vec<DesktopWindow>,
}

impl ExecContext {
    /// Context for a fixture-style window with zero frame inset.
    pub fn new(
        hwnd: isize,
        current: WindowRect,
        monitor: MonitorWorkArea,
        monitors: Vec<MonitorWorkArea>,
        monitor_index: usize,
    ) -> Self {
        Self {
            hwnd,
            current,
            monitor,
            monitors,
            monitor_index,
            frame_inset: FrameInset::zero(),
            is_maximized: false,
            window_elevated: false,
            self_elevated: false,
            config: WmConfig::default(),
            gaps: WmGaps::zero(),
            is_topmost: false,
            opacity: overlays::OpacityState::OPAQUE,
            windows: Vec::new(),
        }
    }
}

/// A planned layout: the visible target plus executor flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutOutcome {
    /// Visible target rect.
    pub target: WindowRect,
    /// Whether `SW_RESTORE` must run first (maximized window).
    pub restore_first: bool,
    /// Monitor the window lands on (0 when the action cannot change it).
    pub monitor_index: usize,
}

/// Pure planning: maps an action to a [`LayoutOutcome`] without side
/// effects. `half_cycle` is the previous [`HalfStep`] for the WIN-01
/// repeat cycle (`None` starts it).
pub fn plan_command(
    action: WmAction,
    ctx: &ExecContext,
    half_cycle: Option<HalfStep>,
) -> Result<LayoutOutcome, WmError> {
    let monitor = &ctx.monitor;
    let current = &ctx.current;
    let restore_first = planner::needs_restore(ctx.is_maximized);
    // Snap-family plans are gap-aware (WIN-12); zero gaps = identity,
    // so default contexts plan exactly the pre-gap rects. Nudge/resize
    // steps, exact values and fullscreen are intentionally verbatim.
    let gapped = |rect: WindowRect| planner::apply_gaps(&rect, monitor, &ctx.gaps);
    match action {
        WmAction::Half(side) => {
            let (target, _) = if half_cycle.is_some() {
                let step = planner::next_half_step(half_cycle);
                (
                    planner::half_fraction_rect(monitor, side, step.fraction),
                    step,
                )
            } else {
                planner::plan_half_cyclic(current, monitor, side)
            };
            Ok(LayoutOutcome {
                target: gapped(target),
                restore_first,
                monitor_index: ctx.monitor_index,
            })
        }
        WmAction::Third(kind) => Ok(LayoutOutcome {
            target: gapped(planner::third_rect(monitor, kind)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::Quarter(quarter) => Ok(LayoutOutcome {
            target: gapped(planner::quarter_rect(monitor, quarter)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::Fourth(fourth) => Ok(LayoutOutcome {
            target: gapped(planner::fourth_rect(monitor, fourth)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::Sixth(sixth) => Ok(LayoutOutcome {
            target: gapped(planner::sixth_rect(monitor, sixth)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::Center => Ok(LayoutOutcome {
            target: gapped(planner::center_rect(current, monitor)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::Maximize => Ok(LayoutOutcome {
            target: gapped(planner::maximize_rect(monitor)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::MaximizeWidth => Ok(LayoutOutcome {
            target: gapped(planner::maximize_width_rect(current, monitor)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::MaximizeHeight => Ok(LayoutOutcome {
            target: gapped(planner::maximize_height_rect(current, monitor)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::AlmostMaximize => Ok(LayoutOutcome {
            target: gapped(planner::almost_maximize_rect(monitor, &ctx.config)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::FullscreenToggle => Ok(LayoutOutcome {
            target: planner::fullscreen_rect(monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::ReasonableSize => Ok(LayoutOutcome {
            target: gapped(planner::reasonable_rect(monitor, &ctx.config)),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::MakeLarger => Ok(LayoutOutcome {
            target: planner::make_larger(current, monitor, &ctx.config),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::MakeSmaller => Ok(LayoutOutcome {
            target: planner::make_smaller(current, monitor, &ctx.config),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::Move(direction) => Ok(LayoutOutcome {
            target: planner::move_rect(current, direction, ctx.config.move_step_px, monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::IncreaseWidth => Ok(LayoutOutcome {
            target: planner::resize_width(current, ctx.config.resize_step_px, monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::DecreaseWidth => Ok(LayoutOutcome {
            target: planner::resize_width(current, -ctx.config.resize_step_px, monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::IncreaseHeight => Ok(LayoutOutcome {
            target: planner::resize_height(current, ctx.config.resize_step_px, monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::DecreaseHeight => Ok(LayoutOutcome {
            target: planner::resize_height(current, -ctx.config.resize_step_px, monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::NextDisplay => {
            let (index, target) = planner::next_display(current, &ctx.monitors, ctx.monitor_index)
                .ok_or(WmError::NoMonitor)?;
            Ok(LayoutOutcome {
                target: gapped(target),
                restore_first,
                monitor_index: index,
            })
        }
        WmAction::PrevDisplay => {
            let (index, target) = planner::prev_display(current, &ctx.monitors, ctx.monitor_index)
                .ok_or(WmError::NoMonitor)?;
            Ok(LayoutOutcome {
                target: gapped(target),
                restore_first,
                monitor_index: index,
            })
        }
        // WIN-08: jump to the screen edge, size preserved; the
        // planner already honours the screen gap (no extra inset).
        WmAction::MoveToEdge(direction) => Ok(LayoutOutcome {
            target: planner::move_to_edge_rect(current, direction, monitor, &ctx.gaps),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        // WIN-10: exact values, verbatim.
        WmAction::MoveToPosition { x, y } => Ok(LayoutOutcome {
            target: planner::move_to_position(current, x, y),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        WmAction::ResizeTo { width, height } => Ok(LayoutOutcome {
            target: planner::resize_to(current, width, height, monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        // WIN-13: custom points/percent placement, verbatim.
        WmAction::CustomPlace(spec) => Ok(LayoutOutcome {
            target: spec.resolve(monitor),
            restore_first,
            monitor_index: ctx.monitor_index,
        }),
        // These have no single-window planner target; `execute`
        // handles them (Undo / OpenSwitcher / grid / gaps / layouts
        // / display minimize / focus / topmost / opacity).
        WmAction::Undo
        | WmAction::OpenSwitcher
        | WmAction::ToggleGridOverlay
        | WmAction::SetWindowGaps { .. }
        | WmAction::SaveCurrentLayout
        | WmAction::ApplyDemoLayout
        | WmAction::MinimizeOnDisplay
        | WmAction::FocusNextApp
        | WmAction::FocusPrevApp
        | WmAction::ToggleTopmost
        | WmAction::IncreaseOpacity
        | WmAction::DecreaseOpacity => Err(WmError::Unsupported),
    }
}

/// Commits a planned layout: UIPI guard → push current to the restore
/// stack → `SW_RESTORE` first when maximized → border-compensated
/// `SetWindowPos`. All Win32 calls go through the gated helpers in
/// [`crate::win32`].
pub fn apply_layout(
    outcome: &LayoutOutcome,
    ctx: &ExecContext,
    stack: &mut RestoreStack,
) -> Result<ApplyOutcome, WmError> {
    if ctx.hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    check_uipi(ctx.window_elevated, ctx.self_elevated)?;
    stack.push(ctx.hwnd, ctx.current);
    if outcome.restore_first {
        win32::restore_window_gated(ctx.hwnd)?;
    }
    let placement = compensate(outcome.target, ctx.frame_inset);
    let target = outcome.target;
    win32::move_window_gated(ctx.hwnd, placement).map(|o| o.with_target(target))
}

/// Executes one [`WmCommand`] against `ctx`, threading the restore
/// stack and fullscreen tracker through (WIN-07).
///
/// Undo pops the restore stack (multi-level); FullscreenToggle toggles
/// through the tracker; OpenSwitcher returns a dry-run record and
/// moves nothing. WIN-11/12/14 (save side) also return dry-run
/// records (overlay/settings state lives in their own modules);
/// WIN-15/16/19 perform their gated Win32 writes directly.
pub fn execute(
    command: &WmCommand,
    ctx: &ExecContext,
    stack: &mut RestoreStack,
    fullscreen: &mut FullscreenTracker,
    half_cycle: Option<HalfStep>,
) -> Result<ApplyOutcome, WmError> {
    match command.action {
        WmAction::OpenSwitcher => Ok(ApplyOutcome::dry_run(
            "OpenSwitcher",
            "view=window-switcher",
        )),
        WmAction::Undo => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            let target = stack.pop(ctx.hwnd).ok_or(WmError::NothingToUndo)?;
            if planner::needs_restore(ctx.is_maximized) {
                win32::restore_window_gated(ctx.hwnd)?;
            }
            let placement = compensate(target, ctx.frame_inset);
            win32::move_window_gated(ctx.hwnd, placement).map(|outcome| outcome.with_target(target))
        }
        WmAction::FullscreenToggle => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            let target = fullscreen.toggle(
                ctx.hwnd,
                ctx.current,
                planner::fullscreen_rect(&ctx.monitor),
            );
            // Leave fullscreen via Restore when leaving it from maximized.
            let outcome = LayoutOutcome {
                target,
                restore_first: planner::needs_restore(ctx.is_maximized),
                monitor_index: ctx.monitor_index,
            };
            // Fullscreen toggle is Undo-able like every other move.
            stack.push(ctx.hwnd, ctx.current);
            if outcome.restore_first {
                win32::restore_window_gated(ctx.hwnd)?;
            }
            let placement = compensate(outcome.target, ctx.frame_inset);
            win32::move_window_gated(ctx.hwnd, placement).map(|outcome| outcome.with_target(target))
        }
        WmAction::ToggleGridOverlay => Ok(ApplyOutcome::dry_run(
            "ToggleGridOverlay",
            "grid=3x3 visible=toggled",
        )),
        WmAction::SetWindowGaps {
            screen_gap,
            window_gap,
        } => Ok(ApplyOutcome::dry_run(
            "SetWindowGaps",
            format!("screen_gap={screen_gap} window_gap={window_gap}"),
        )),
        WmAction::SaveCurrentLayout => Ok(ApplyOutcome::dry_run("SaveLayout", "name=Current")),
        WmAction::ApplyDemoLayout => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            // Single-window executor: place the target window in the
            // first tile of the two-column layout. The multi-window
            // apply lives in `layouts::apply_layout_multi`.
            let layout = layouts::two_column_layout("Two Columns", "Left", "Right");
            let target = layout
                .rects_on(&ctx.monitor, &ctx.gaps)
                .into_iter()
                .next()
                .ok_or(WmError::NoMonitor)?;
            let outcome = LayoutOutcome {
                target,
                restore_first: planner::needs_restore(ctx.is_maximized),
                monitor_index: ctx.monitor_index,
            };
            apply_layout(&outcome, ctx, stack)
        }
        WmAction::MinimizeOnDisplay => {
            let outcomes = display::minimize_on_display(&ctx.windows, ctx.monitor_index)?;
            match outcomes.last() {
                Some(last) => Ok(ApplyOutcome {
                    api: last.api.clone(),
                    detail: format!("count={} {}", outcomes.len(), last.detail),
                    dry_run: last.dry_run,
                    target: None,
                }),
                None => Ok(ApplyOutcome::dry_run(
                    "ShowWindow",
                    format!("count=0 monitor={}", ctx.monitor_index),
                )),
            }
        }
        WmAction::FocusNextApp => display::apply_focus_cycle(&ctx.windows, ctx.hwnd, true),
        WmAction::FocusPrevApp => display::apply_focus_cycle(&ctx.windows, ctx.hwnd, false),
        WmAction::ToggleTopmost => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            overlays::TopmostState {
                enabled: !ctx.is_topmost,
            }
            .apply(ctx.hwnd)
        }
        WmAction::IncreaseOpacity | WmAction::DecreaseOpacity => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            let up = command.action == WmAction::IncreaseOpacity;
            let mut state = overlays::OpacityState::new(ctx.opacity);
            state.step(up);
            state.apply(ctx.hwnd)
        }
        action => {
            let outcome = plan_command(action, ctx, half_cycle)?;
            apply_layout(&outcome, ctx, stack)
        }
    }
}

// Env lock is the crate-root `env_lock` (process-wide lab mode).
#[cfg(test)]
fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    crate::env_lock()
}

#[cfg(test)]
fn fixture_ctx() -> ExecContext {
    let monitors = win32::fixture_monitors();
    let monitor = monitors[0];
    ExecContext::new(
        0x1001_A001,
        WindowRect::new(40, 40, 800, 600),
        monitor,
        monitors,
        0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::HalfStep;

    #[test]
    fn catalogue_covers_every_command_and_ids_are_unique() {
        let commands = all_wm_commands();
        // WIN-01…07 (44) + WIN-08…16,19 (17 new).
        assert_eq!(commands.len(), 61);
        let mut ids: Vec<_> = commands.iter().map(|command| command.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), commands.len(), "command ids must be unique");
        // Every feature is represented.
        for feature in [
            "WIN-01", "WIN-02", "WIN-03", "WIN-04", "WIN-05", "WIN-06", "WIN-07", "WIN-08",
            "WIN-10", "WIN-11", "WIN-12", "WIN-13", "WIN-14", "WIN-15", "WIN-16", "WIN-17",
            "WIN-19",
        ] {
            assert!(
                commands.iter().any(|command| command.feature == feature),
                "missing {feature}"
            );
        }
        // Id lookup round-trips.
        assert_eq!(
            command_by_id("window-left-half").unwrap().title,
            "Move Window to Left Half"
        );
        assert_eq!(command_by_id("nope"), None);
    }

    #[test]
    fn every_command_is_found_by_its_name_and_keywords() {
        // Exact title search hits the command first.
        for command in all_wm_commands() {
            let hits = find_commands(command.title);
            assert_eq!(
                hits.first().map(|hit| hit.command.id),
                Some(command.id),
                "title {:?}",
                command.title
            );
        }
        // Keyword spot checks from the spec keyword tables.
        for (query, want) in [
            ("left half", "window-left-half"),
            ("snap right", "window-right-half"),
            ("first third", "window-first-third"),
            ("quarter", "window-top-left-quarter"),
            ("maximize", "maximize-window"),
            ("almost maximize", "almost-maximize-window"),
            ("fullscreen", "toggle-fullscreen"),
            ("reasonable size", "reasonable-window-size"),
            ("next display", "window-next-display"),
            ("undo", "restore-window-position"),
            ("switch windows", "switch-windows"),
            ("top edge", "move-window-to-top-edge"),
            ("move window to position", "move-window-to-position"),
            ("resize window to size", "resize-window-to-size"),
            ("toggle grid overlay", "toggle-grid-overlay"),
            ("set window gaps", "set-window-gaps"),
            ("place window custom", "place-window-custom"),
            ("save current layout", "save-current-layout"),
            ("apply two column layout", "apply-two-column-layout"),
            (
                "minimize windows on this display",
                "minimize-windows-on-display",
            ),
            ("focus next app window", "focus-next-app-window"),
            ("focus previous app window", "focus-previous-app-window"),
            ("toggle always on top", "toggle-always-on-top"),
            ("increase window opacity", "increase-window-opacity"),
            ("decrease window opacity", "decrease-window-opacity"),
        ] {
            let hits = find_commands(query);
            assert_eq!(
                hits.first().map(|hit| hit.command.id),
                Some(want),
                "query {query:?}"
            );
        }
        // "two thirds" ties between first/last two-thirds; both must rank top-2.
        let hits = find_commands("two thirds");
        let top_two: Vec<_> = hits.iter().take(2).map(|hit| hit.command.id).collect();
        assert_eq!(
            top_two,
            vec!["window-last-two-thirds", "window-first-two-thirds"]
        );
    }

    #[test]
    fn plan_half_cycles_on_repeat_and_starts_at_one_half() {
        let ctx = fixture_ctx();
        let first = plan_command(WmAction::Half(HalfSide::Left), &ctx, None).unwrap();
        assert_eq!(first.target, WindowRect::new(0, 0, 960, 1040));
        let second = plan_command(
            WmAction::Half(HalfSide::Left),
            &ctx,
            Some(HalfStep {
                fraction: 0.5,
                index: 0,
            }),
        )
        .unwrap();
        assert_eq!(second.target, WindowRect::new(0, 0, 1280, 1040));
        let third = plan_command(
            WmAction::Half(HalfSide::Left),
            &ctx,
            Some(HalfStep {
                fraction: 2.0 / 3.0,
                index: 1,
            }),
        )
        .unwrap();
        assert_eq!(third.target, WindowRect::new(0, 0, 640, 1040));
    }

    #[test]
    fn dry_run_logs_the_expected_win32_call_for_left_half() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let mut ctx = fixture_ctx();
        ctx.frame_inset = FrameInset {
            left: 8,
            right: 8,
            bottom: 3,
            ..Default::default()
        };
        let mut stack = RestoreStack::new();
        let outcome = plan_command(WmAction::Half(HalfSide::Left), &ctx, None).unwrap();
        let applied = apply_layout(&outcome, &ctx, &mut stack).unwrap();
        assert!(applied.dry_run);
        assert_eq!(applied.target, Some(WindowRect::new(0, 0, 960, 1040)));
        // Border-compensated placement: x=-8, cx=976 (960 + 16).
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].api, "SetWindowPos");
        assert!(
            entries[0].detail.contains("x=-8"),
            "{:?}",
            entries[0].detail
        );
        assert!(
            entries[0].detail.contains("cx=976"),
            "{:?}",
            entries[0].detail
        );
        assert_eq!(stack.depth(ctx.hwnd), 1, "the move is Undo-able");
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn maximized_windows_are_restored_before_moving() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let mut ctx = fixture_ctx();
        ctx.is_maximized = true;
        let mut stack = RestoreStack::new();
        let cmd = command_by_id("window-left-half").unwrap();
        let mut tracker = FullscreenTracker::new();
        execute(&cmd, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        // SW_RESTORE must precede SetWindowPos.
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].api, "ShowWindow");
        assert!(
            entries[0].detail.contains("SW_RESTORE"),
            "{:?}",
            entries[0].detail
        );
        assert_eq!(entries[1].api, "SetWindowPos");
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn undo_and_fullscreen_toggle_round_trip_through_execute() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let ctx = fixture_ctx();
        let mut stack = RestoreStack::new();
        let mut tracker = FullscreenTracker::new();
        let half = command_by_id("window-left-half").unwrap();
        execute(&half, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(stack.depth(ctx.hwnd), 1);
        let undo = command_by_id("restore-window-position").unwrap();
        let restored = execute(&undo, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(
            restored.target,
            Some(crate::types::WindowRect::new(40, 40, 800, 600))
        );
        assert_eq!(stack.depth(ctx.hwnd), 0);
        // Undo with an empty stack is an honest refusal.
        assert_eq!(
            execute(&undo, &ctx, &mut stack, &mut tracker, None),
            Err(WmError::NothingToUndo)
        );
        // Fullscreen twice returns to the start.
        let fs = command_by_id("toggle-fullscreen").unwrap();
        let entered = execute(&fs, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(entered.target, Some(planner::fullscreen_rect(&ctx.monitor)));
        let left = execute(&fs, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(left.target, Some(ctx.current));
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn uipi_blocks_elevated_targets_before_any_call() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let mut ctx = fixture_ctx();
        ctx.window_elevated = true;
        let mut stack = RestoreStack::new();
        let outcome = plan_command(WmAction::Half(HalfSide::Left), &ctx, None).unwrap();
        assert_eq!(
            apply_layout(&outcome, &ctx, &mut stack),
            Err(WmError::UipiBlocked)
        );
        assert!(
            zug_platform::log().is_empty(),
            "no Win32 call may be logged"
        );
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn next_display_plans_the_proportional_rect() {
        let ctx = fixture_ctx();
        let outcome = plan_command(WmAction::NextDisplay, &ctx, None).unwrap();
        assert_eq!(outcome.monitor_index, 1);
        // 40..840 of 1920 -> proportionally inside 1920..3360 (width 1440).
        assert_eq!(outcome.target.left, 1950);
        assert_eq!(outcome.target.width, 600);
        // Single-monitor setups refuse honestly.
        let single = ExecContext::new(ctx.hwnd, ctx.current, ctx.monitor, vec![ctx.monitor], 0);
        assert_eq!(
            plan_command(WmAction::NextDisplay, &single, None),
            Err(WmError::NoMonitor)
        );
    }

    #[test]
    fn next_display_scales_for_dpi_across_monitors() {
        // WIN-09: hi-DPI primary -> lo-DPI secondary shrinks the size.
        let monitors = vec![
            MonitorWorkArea::with_dpi(0, 0, 1920, 1040, 192),
            MonitorWorkArea::with_dpi(1920, 0, 1920, 1040, 96),
        ];
        let ctx = ExecContext::new(
            0x1001_A001,
            WindowRect::new(0, 0, 960, 1040),
            monitors[0],
            monitors.clone(),
            0,
        );
        let outcome = plan_command(WmAction::NextDisplay, &ctx, None).unwrap();
        assert_eq!(outcome.monitor_index, 1);
        assert_eq!(outcome.target, WindowRect::new(2160, 260, 480, 520));
        // Prev returns toward the hi-DPI panel and doubles again.
        let back = ExecContext::new(0x1001_A001, outcome.target, monitors[1], monitors, 1);
        let prev = plan_command(WmAction::PrevDisplay, &back, None).unwrap();
        assert_eq!(prev.monitor_index, 0);
        assert_eq!(prev.target.width, 960);
        assert_eq!(prev.target.height, 1040);
    }

    #[test]
    fn edge_exact_custom_and_demo_plans_are_expected_rects() {
        let ctx = fixture_ctx();
        // WIN-08: size preserved, screen-gap-aware (ctx has zero gaps).
        let edge = plan_command(WmAction::MoveToEdge(MoveDirection::Right), &ctx, None).unwrap();
        assert_eq!(edge.target, WindowRect::new(1120, 40, 800, 600));
        let mut gapped = fixture_ctx();
        gapped.gaps = WmGaps::new(8, 8);
        let gapped_edge =
            plan_command(WmAction::MoveToEdge(MoveDirection::Right), &gapped, None).unwrap();
        assert_eq!(gapped_edge.target, WindowRect::new(1112, 40, 800, 600));
        // WIN-12: gaps inset the snap plans.
        let half = plan_command(WmAction::Half(HalfSide::Left), &gapped, None).unwrap();
        assert_eq!(half.target, WindowRect::new(8, 8, 948, 1024));
        let plain_half = plan_command(WmAction::Half(HalfSide::Left), &ctx, None).unwrap();
        assert_eq!(plain_half.target, WindowRect::new(0, 0, 960, 1040));
        // WIN-10: exact values verbatim.
        let moved = plan_command(WmAction::MoveToPosition { x: 100, y: 100 }, &ctx, None).unwrap();
        assert_eq!(moved.target, WindowRect::new(100, 100, 800, 600));
        let resized = plan_command(
            WmAction::ResizeTo {
                width: 640,
                height: 480,
            },
            &ctx,
            None,
        )
        .unwrap();
        assert_eq!(resized.target, WindowRect::new(40, 40, 640, 480));
        // WIN-13: centred-half custom preset.
        let custom = plan_command(
            WmAction::CustomPlace(CustomSpec::centred_half()),
            &ctx,
            None,
        )
        .unwrap();
        assert_eq!(custom.target, WindowRect::new(480, 260, 960, 520));
        // Execute-only actions have no planner target.
        for action in [
            WmAction::ToggleGridOverlay,
            WmAction::SetWindowGaps {
                screen_gap: 8,
                window_gap: 8,
            },
            WmAction::SaveCurrentLayout,
            WmAction::MinimizeOnDisplay,
            WmAction::FocusNextApp,
            WmAction::ToggleTopmost,
        ] {
            assert_eq!(plan_command(action, &ctx, None), Err(WmError::Unsupported));
        }
    }

    fn fs_window(hwnd: isize, app: &str, monitor_index: usize) -> DesktopWindow {
        let mut window = DesktopWindow::fixture(
            hwnd,
            format!("{app} doc"),
            app,
            WindowRect::new(0, 0, 800, 600),
        );
        window.monitor_index = monitor_index;
        window
    }

    #[test]
    fn edge_exact_custom_and_layout_moves_log_setwindowpos() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let ctx = fixture_ctx();
        let mut stack = RestoreStack::new();
        let mut tracker = FullscreenTracker::new();
        let cases = [
            (
                "move-window-to-right-edge",
                WindowRect::new(1120, 40, 800, 600),
            ),
            (
                "move-window-to-position",
                WindowRect::new(100, 100, 800, 600),
            ),
            ("resize-window-to-size", WindowRect::new(40, 40, 800, 600)),
            ("place-window-custom", WindowRect::new(480, 260, 960, 520)),
            ("apply-two-column-layout", WindowRect::new(0, 0, 960, 1040)),
        ];
        for (id, want) in cases {
            zug_platform::log().clear();
            let cmd = command_by_id(id).unwrap();
            let outcome = execute(&cmd, &ctx, &mut stack, &mut tracker, None).unwrap();
            assert!(outcome.dry_run, "{id}");
            assert_eq!(outcome.target, Some(want), "{id}");
            let entries = zug_platform::log().entries();
            assert_eq!(entries.len(), 1, "{id}: {entries:?}");
            assert_eq!(entries[0].api, "SetWindowPos", "{id}");
            assert!(
                entries[0].detail.contains(&format!("x={}", want.left)),
                "{id}: {:?}",
                entries[0].detail
            );
        }
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn grid_gaps_and_save_return_dry_run_records_without_moving() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let ctx = fixture_ctx();
        let mut stack = RestoreStack::new();
        let mut tracker = FullscreenTracker::new();
        let grid = command_by_id("toggle-grid-overlay").unwrap();
        let outcome = execute(&grid, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(outcome.api, "ToggleGridOverlay");
        let gaps = command_by_id("set-window-gaps").unwrap();
        let outcome = execute(&gaps, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(outcome.api, "SetWindowGaps");
        assert!(outcome.detail.contains("screen_gap=8"));
        assert!(outcome.detail.contains("window_gap=8"));
        let save = command_by_id("save-current-layout").unwrap();
        let outcome = execute(&save, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(outcome.api, "SaveLayout");
        assert!(
            zug_platform::log().is_empty(),
            "no Win32 write for state-only commands"
        );
        assert_eq!(
            stack.depth(ctx.hwnd),
            0,
            "state-only commands are not Undo-pushed"
        );
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn minimize_focus_and_overlay_commands_log_the_expected_calls() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let mut ctx = fixture_ctx();
        ctx.windows = vec![
            fs_window(0x1001_A001, "Arc", 0),
            fs_window(2, "Arc", 0),
            fs_window(3, "Arc", 1),
        ];
        let mut stack = RestoreStack::new();
        let mut tracker = FullscreenTracker::new();
        // WIN-15: two visible windows on monitor 0 minimize.
        let minimize = command_by_id("minimize-windows-on-display").unwrap();
        let outcome = execute(&minimize, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert!(outcome.dry_run);
        assert!(outcome.detail.contains("count=2"), "{}", outcome.detail);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert!(entries.iter().all(|e| e.api == "ShowWindow"));
        assert!(entries.iter().all(|e| e.detail.contains("SW_MINIMIZE")));
        // WIN-16: focus next Arc window.
        zug_platform::log().clear();
        let next = command_by_id("focus-next-app-window").unwrap();
        let outcome = execute(&next, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert!(outcome.dry_run);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].api, "SetForegroundWindow");
        // Previous wraps back the other way.
        zug_platform::log().clear();
        let prev = command_by_id("focus-previous-app-window").unwrap();
        execute(&prev, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].api, "SetForegroundWindow");
        // Missing same-app windows refuse honestly.
        let mut lonely = fixture_ctx();
        lonely.windows = vec![fs_window(0x1001_A001, "Arc", 0)];
        lonely.hwnd = 99;
        assert_eq!(
            execute(&next, &lonely, &mut stack, &mut tracker, None),
            Err(WmError::NoWindow)
        );
        // WIN-19: topmost + opacity steps.
        zug_platform::log().clear();
        let topmost = command_by_id("toggle-always-on-top").unwrap();
        execute(&topmost, &ctx, &mut stack, &mut tracker, None).unwrap();
        let mut clear = fixture_ctx();
        clear.is_topmost = true;
        execute(&topmost, &clear, &mut stack, &mut tracker, None).unwrap();
        let dim = command_by_id("decrease-window-opacity").unwrap();
        execute(&dim, &ctx, &mut stack, &mut tracker, None).unwrap();
        let mut translucent = fixture_ctx();
        translucent.opacity = 230;
        let brighten = command_by_id("increase-window-opacity").unwrap();
        execute(&brighten, &translucent, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 4, "{entries:?}");
        assert!(
            entries[0].detail.contains("HWND_TOPMOST"),
            "{:?}",
            entries[0].detail
        );
        assert!(
            entries[1].detail.contains("HWND_NOTOPMOST"),
            "{:?}",
            entries[1].detail
        );
        assert_eq!(entries[2].api, "SetLayeredWindowAttributes");
        assert!(
            entries[2].detail.contains("opacity=230"),
            "{:?}",
            entries[2].detail
        );
        assert_eq!(entries[3].api, "SetLayeredWindowAttributes");
        assert!(
            entries[3].detail.contains("opacity=255"),
            "{:?}",
            entries[3].detail
        );
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
