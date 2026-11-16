//! Window commands: catalogue + search + dry-run-aware executor
//! (WIN-01…07, WIN-08…16, WIN-17, WIN-18, WIN-19).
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
use crate::desktops;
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
    /// Open virtual desktop `1..=9`: ensure it exists and switch
    /// to it (WIN-18; no layout target).
    OpenDesktop(u8),
    /// Close virtual desktop `1..=9` (WIN-18; no layout target).
    CloseDesktop(u8),
    /// Close the active virtual desktop (WIN-18; no layout target).
    CloseActiveDesktop,
    /// Rename virtual desktop `1..=9` (WIN-18; catalogue carries a
    /// preset name for the dry-run log).
    RenameDesktop {
        /// Desktop number (`1..=9`).
        index: u8,
        /// Preset name for the dry-run log.
        name: &'static str,
    },
    /// Rename the active virtual desktop (WIN-18; preset name).
    RenameActiveDesktop(&'static str),
    /// Switch to virtual desktop `1..=9` (WIN-18; no layout target).
    SwitchDesktop(u8),
    /// Switch to the next virtual desktop, wrapping (WIN-18).
    SwitchNextDesktop,
    /// Switch to the previous virtual desktop, wrapping (WIN-18).
    SwitchPrevDesktop,
    /// Move the target window to virtual desktop `1..=9` (WIN-18).
    MoveWindowToDesktop(u8),
    /// Pin the target window to all desktops (WIN-18).
    PinWindowToAllDesktops,
    /// Unpin the target window from all desktops (WIN-18).
    UnpinWindowFromAllDesktops,
    /// Auto Close Empty Desktops (WIN-18; closes every empty
    /// non-active desktop).
    AutoCloseEmptyDesktops,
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

/// Every window command (WIN-01…07, WIN-08…16, WIN-17, WIN-18, WIN-19).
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
        // WIN-18 — Virtual desktops: open (`1..=9`).
        WmCommand {
            id: "open-desktop-1",
            title: "Open Virtual Desktop 1",
            subtitle: "Ensure desktop 1 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 1"],
            aliases: &["open desktop 1", "new desktop 1"],
            action: WmAction::OpenDesktop(1),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-2",
            title: "Open Virtual Desktop 2",
            subtitle: "Ensure desktop 2 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 2"],
            aliases: &["open desktop 2", "new desktop 2"],
            action: WmAction::OpenDesktop(2),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-3",
            title: "Open Virtual Desktop 3",
            subtitle: "Ensure desktop 3 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 3"],
            aliases: &["open desktop 3", "new desktop 3"],
            action: WmAction::OpenDesktop(3),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-4",
            title: "Open Virtual Desktop 4",
            subtitle: "Ensure desktop 4 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 4"],
            aliases: &["open desktop 4", "new desktop 4"],
            action: WmAction::OpenDesktop(4),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-5",
            title: "Open Virtual Desktop 5",
            subtitle: "Ensure desktop 5 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 5"],
            aliases: &["open desktop 5", "new desktop 5"],
            action: WmAction::OpenDesktop(5),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-6",
            title: "Open Virtual Desktop 6",
            subtitle: "Ensure desktop 6 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 6"],
            aliases: &["open desktop 6", "new desktop 6"],
            action: WmAction::OpenDesktop(6),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-7",
            title: "Open Virtual Desktop 7",
            subtitle: "Ensure desktop 7 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 7"],
            aliases: &["open desktop 7", "new desktop 7"],
            action: WmAction::OpenDesktop(7),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-8",
            title: "Open Virtual Desktop 8",
            subtitle: "Ensure desktop 8 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 8"],
            aliases: &["open desktop 8", "new desktop 8"],
            action: WmAction::OpenDesktop(8),
            feature: "WIN-18",
        },
        WmCommand {
            id: "open-desktop-9",
            title: "Open Virtual Desktop 9",
            subtitle: "Ensure desktop 9 exists and switch to it",
            keywords: &["virtual desktop", "workspace", "open", "desktop 9"],
            aliases: &["open desktop 9", "new desktop 9"],
            action: WmAction::OpenDesktop(9),
            feature: "WIN-18",
        },
        // WIN-18 — Virtual desktops: close (`1..=9` + active).
        WmCommand {
            id: "close-desktop-1",
            title: "Close Virtual Desktop 1",
            subtitle: "Close desktop 1; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 1"],
            aliases: &["close desktop 1"],
            action: WmAction::CloseDesktop(1),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-2",
            title: "Close Virtual Desktop 2",
            subtitle: "Close desktop 2; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 2"],
            aliases: &["close desktop 2"],
            action: WmAction::CloseDesktop(2),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-3",
            title: "Close Virtual Desktop 3",
            subtitle: "Close desktop 3; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 3"],
            aliases: &["close desktop 3"],
            action: WmAction::CloseDesktop(3),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-4",
            title: "Close Virtual Desktop 4",
            subtitle: "Close desktop 4; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 4"],
            aliases: &["close desktop 4"],
            action: WmAction::CloseDesktop(4),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-5",
            title: "Close Virtual Desktop 5",
            subtitle: "Close desktop 5; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 5"],
            aliases: &["close desktop 5"],
            action: WmAction::CloseDesktop(5),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-6",
            title: "Close Virtual Desktop 6",
            subtitle: "Close desktop 6; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 6"],
            aliases: &["close desktop 6"],
            action: WmAction::CloseDesktop(6),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-7",
            title: "Close Virtual Desktop 7",
            subtitle: "Close desktop 7; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 7"],
            aliases: &["close desktop 7"],
            action: WmAction::CloseDesktop(7),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-8",
            title: "Close Virtual Desktop 8",
            subtitle: "Close desktop 8; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 8"],
            aliases: &["close desktop 8"],
            action: WmAction::CloseDesktop(8),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-desktop-9",
            title: "Close Virtual Desktop 9",
            subtitle: "Close desktop 9; its windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "desktop 9"],
            aliases: &["close desktop 9"],
            action: WmAction::CloseDesktop(9),
            feature: "WIN-18",
        },
        WmCommand {
            id: "close-active-desktop",
            title: "Close Active Virtual Desktop",
            subtitle: "Close the desktop you are on; windows move to the survivor",
            keywords: &["virtual desktop", "workspace", "close", "active", "current"],
            aliases: &["close active desktop", "close current desktop"],
            action: WmAction::CloseActiveDesktop,
            feature: "WIN-18",
        },
        // WIN-18 — Virtual desktops: rename (`1..=9` + active).
        WmCommand {
            id: "rename-desktop-1",
            title: "Rename Virtual Desktop 1",
            subtitle: "Rename desktop 1 to Work",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 1"],
            aliases: &["rename desktop 1"],
            action: WmAction::RenameDesktop {
                index: 1,
                name: "Work",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-2",
            title: "Rename Virtual Desktop 2",
            subtitle: "Rename desktop 2 to Play",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 2"],
            aliases: &["rename desktop 2"],
            action: WmAction::RenameDesktop {
                index: 2,
                name: "Play",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-3",
            title: "Rename Virtual Desktop 3",
            subtitle: "Rename desktop 3 to Web",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 3"],
            aliases: &["rename desktop 3"],
            action: WmAction::RenameDesktop {
                index: 3,
                name: "Web",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-4",
            title: "Rename Virtual Desktop 4",
            subtitle: "Rename desktop 4 to Code",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 4"],
            aliases: &["rename desktop 4"],
            action: WmAction::RenameDesktop {
                index: 4,
                name: "Code",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-5",
            title: "Rename Virtual Desktop 5",
            subtitle: "Rename desktop 5 to Notes",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 5"],
            aliases: &["rename desktop 5"],
            action: WmAction::RenameDesktop {
                index: 5,
                name: "Notes",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-6",
            title: "Rename Virtual Desktop 6",
            subtitle: "Rename desktop 6 to Music",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 6"],
            aliases: &["rename desktop 6"],
            action: WmAction::RenameDesktop {
                index: 6,
                name: "Music",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-7",
            title: "Rename Virtual Desktop 7",
            subtitle: "Rename desktop 7 to Mail",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 7"],
            aliases: &["rename desktop 7"],
            action: WmAction::RenameDesktop {
                index: 7,
                name: "Mail",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-8",
            title: "Rename Virtual Desktop 8",
            subtitle: "Rename desktop 8 to Design",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 8"],
            aliases: &["rename desktop 8"],
            action: WmAction::RenameDesktop {
                index: 8,
                name: "Design",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-desktop-9",
            title: "Rename Virtual Desktop 9",
            subtitle: "Rename desktop 9 to Games",
            keywords: &["virtual desktop", "workspace", "rename", "desktop 9"],
            aliases: &["rename desktop 9"],
            action: WmAction::RenameDesktop {
                index: 9,
                name: "Games",
            },
            feature: "WIN-18",
        },
        WmCommand {
            id: "rename-active-desktop",
            title: "Rename Active Virtual Desktop",
            subtitle: "Rename the desktop you are on",
            keywords: &[
                "virtual desktop",
                "workspace",
                "rename",
                "active",
                "current",
            ],
            aliases: &["rename active desktop", "rename current desktop"],
            action: WmAction::RenameActiveDesktop("Renamed"),
            feature: "WIN-18",
        },
        // WIN-18 — Virtual desktops: switch (`1..=9` + next/prev).
        // Titles spell the number ("One"…"Nine"): a title with both
        // "to" and a digit (e.g. "Switch to Virtual Desktop 1") is
        // hijacked by zug-search's calculator detector
        // (`"to"` + digit = currency conversion) and can never be
        // found; digit forms stay in keywords/aliases.
        WmCommand {
            id: "switch-desktop-1",
            title: "Switch to Virtual Desktop One",
            subtitle: "Switch to desktop 1 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 1"],
            aliases: &["switch desktop 1", "goto desktop 1"],
            action: WmAction::SwitchDesktop(1),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-2",
            title: "Switch to Virtual Desktop Two",
            subtitle: "Switch to desktop 2 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 2"],
            aliases: &["switch desktop 2", "goto desktop 2"],
            action: WmAction::SwitchDesktop(2),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-3",
            title: "Switch to Virtual Desktop Three",
            subtitle: "Switch to desktop 3 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 3"],
            aliases: &["switch desktop 3", "goto desktop 3"],
            action: WmAction::SwitchDesktop(3),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-4",
            title: "Switch to Virtual Desktop Four",
            subtitle: "Switch to desktop 4 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 4"],
            aliases: &["switch desktop 4", "goto desktop 4"],
            action: WmAction::SwitchDesktop(4),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-5",
            title: "Switch to Virtual Desktop Five",
            subtitle: "Switch to desktop 5 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 5"],
            aliases: &["switch desktop 5", "goto desktop 5"],
            action: WmAction::SwitchDesktop(5),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-6",
            title: "Switch to Virtual Desktop Six",
            subtitle: "Switch to desktop 6 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 6"],
            aliases: &["switch desktop 6", "goto desktop 6"],
            action: WmAction::SwitchDesktop(6),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-7",
            title: "Switch to Virtual Desktop Seven",
            subtitle: "Switch to desktop 7 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 7"],
            aliases: &["switch desktop 7", "goto desktop 7"],
            action: WmAction::SwitchDesktop(7),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-8",
            title: "Switch to Virtual Desktop Eight",
            subtitle: "Switch to desktop 8 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 8"],
            aliases: &["switch desktop 8", "goto desktop 8"],
            action: WmAction::SwitchDesktop(8),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-desktop-9",
            title: "Switch to Virtual Desktop Nine",
            subtitle: "Switch to desktop 9 without creating it",
            keywords: &["virtual desktop", "workspace", "switch", "desktop 9"],
            aliases: &["switch desktop 9", "goto desktop 9"],
            action: WmAction::SwitchDesktop(9),
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-next-desktop",
            title: "Switch to Next Virtual Desktop",
            subtitle: "Next desktop, wrapping past the end",
            keywords: &["virtual desktop", "workspace", "switch", "next"],
            aliases: &["next desktop", "switch next desktop"],
            action: WmAction::SwitchNextDesktop,
            feature: "WIN-18",
        },
        WmCommand {
            id: "switch-previous-desktop",
            title: "Switch to Previous Virtual Desktop",
            subtitle: "Previous desktop, wrapping before the start",
            keywords: &["virtual desktop", "workspace", "switch", "previous", "prev"],
            aliases: &[
                "previous desktop",
                "prev desktop",
                "switch previous desktop",
            ],
            action: WmAction::SwitchPrevDesktop,
            feature: "WIN-18",
        },
        // WIN-18 — Virtual desktops: move window (`1..=9`).
        // (Number words in titles for the same calculator reason.)
        WmCommand {
            id: "move-window-to-desktop-1",
            title: "Move Window to Virtual Desktop One",
            subtitle: "Move this window to desktop 1",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 1",
            ],
            aliases: &["move to desktop 1"],
            action: WmAction::MoveWindowToDesktop(1),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-2",
            title: "Move Window to Virtual Desktop Two",
            subtitle: "Move this window to desktop 2",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 2",
            ],
            aliases: &["move to desktop 2"],
            action: WmAction::MoveWindowToDesktop(2),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-3",
            title: "Move Window to Virtual Desktop Three",
            subtitle: "Move this window to desktop 3",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 3",
            ],
            aliases: &["move to desktop 3"],
            action: WmAction::MoveWindowToDesktop(3),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-4",
            title: "Move Window to Virtual Desktop Four",
            subtitle: "Move this window to desktop 4",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 4",
            ],
            aliases: &["move to desktop 4"],
            action: WmAction::MoveWindowToDesktop(4),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-5",
            title: "Move Window to Virtual Desktop Five",
            subtitle: "Move this window to desktop 5",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 5",
            ],
            aliases: &["move to desktop 5"],
            action: WmAction::MoveWindowToDesktop(5),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-6",
            title: "Move Window to Virtual Desktop Six",
            subtitle: "Move this window to desktop 6",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 6",
            ],
            aliases: &["move to desktop 6"],
            action: WmAction::MoveWindowToDesktop(6),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-7",
            title: "Move Window to Virtual Desktop Seven",
            subtitle: "Move this window to desktop 7",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 7",
            ],
            aliases: &["move to desktop 7"],
            action: WmAction::MoveWindowToDesktop(7),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-8",
            title: "Move Window to Virtual Desktop Eight",
            subtitle: "Move this window to desktop 8",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 8",
            ],
            aliases: &["move to desktop 8"],
            action: WmAction::MoveWindowToDesktop(8),
            feature: "WIN-18",
        },
        WmCommand {
            id: "move-window-to-desktop-9",
            title: "Move Window to Virtual Desktop Nine",
            subtitle: "Move this window to desktop 9",
            keywords: &[
                "window",
                "virtual desktop",
                "workspace",
                "move",
                "desktop 9",
            ],
            aliases: &["move to desktop 9"],
            action: WmAction::MoveWindowToDesktop(9),
            feature: "WIN-18",
        },
        // WIN-18 — Virtual desktops: pin to all + auto close.
        WmCommand {
            id: "pin-window-to-all-desktops",
            title: "Pin Window to All Virtual Desktops",
            subtitle: "Show this window on every desktop (pin)",
            keywords: &[
                "pin",
                "window",
                "virtual desktop",
                "workspace",
                "all",
                "keep",
            ],
            aliases: &["pin window", "pin to all desktops", "show on all desktops"],
            action: WmAction::PinWindowToAllDesktops,
            feature: "WIN-18",
        },
        WmCommand {
            id: "unpin-window-from-all-desktops",
            title: "Unpin Window from All Virtual Desktops",
            subtitle: "Stop showing this window on every desktop (unpin)",
            keywords: &[
                "unpin",
                "pin",
                "window",
                "virtual desktop",
                "workspace",
                "all",
                "remove",
            ],
            aliases: &[
                "unpin window",
                "unpin from all desktops",
                "stop showing on all",
            ],
            action: WmAction::UnpinWindowFromAllDesktops,
            feature: "WIN-18",
        },
        WmCommand {
            id: "auto-close-empty-desktops",
            title: "Auto Close Empty Desktops",
            subtitle: "Close every empty desktop except the active one",
            keywords: &[
                "virtual desktop",
                "workspace",
                "auto",
                "close",
                "empty",
                "cleanup",
            ],
            aliases: &[
                "auto close empty",
                "clean up desktops",
                "close empty desktops",
            ],
            action: WmAction::AutoCloseEmptyDesktops,
            feature: "WIN-18",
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
    /// Active virtual desktop number `1..=9` (WIN-18; `1` default).
    /// Used by close-active/rename-active and next/previous switch.
    pub active_desktop: u8,
    /// Number of existing virtual desktops `1..=9` (WIN-18; `1`
    /// default). Next/previous switching wraps over this count.
    pub desktop_count: u8,
    /// Whether the target window is pinned to all desktops (WIN-18).
    pub pinned_to_all: bool,
    /// Window counts per desktop for Auto Close Empty Desktops
    /// (WIN-18; `desktop_window_counts[i]` is Desktop `i + 1`'s
    /// count). Empty means "nothing known" (nothing to close).
    pub desktop_window_counts: Vec<u32>,
    /// Production virtual-desktop snapshot (WIN-18; `None` until a
    /// session attaches one). When present, it is authoritative for
    /// active/next/prev/auto-close (see `effective_*`); the scalar
    /// mirrors above are kept coherent from it.
    pub desktop_model: Option<desktops::DesktopModel>,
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
            active_desktop: 1,
            desktop_count: 1,
            pinned_to_all: false,
            desktop_window_counts: vec![1],
            desktop_model: None,
        }
    }

    /// Builder: attach a production [`desktops::DesktopModel`]
    /// snapshot. The scalar mirrors are synced from the model so
    /// both views start coherent.
    pub fn with_desktop_model(mut self, model: desktops::DesktopModel) -> Self {
        self.desktop_model = Some(model);
        self.sync_desktop_fields_from_model();
        self
    }

    /// Queries the live Windows desktop snapshot via [`win32::desktop_snapshot_gated`]
    /// and attaches it to this context so production callers start with current
    /// desktop counts, active index, and window occupancy instead of defaults.
    pub fn refresh_desktops(&mut self) -> Result<(), WmError> {
        let model = win32::desktop_snapshot_gated(&self.windows)?;
        self.desktop_model = Some(model);
        self.sync_desktop_fields_from_model();
        Ok(())
    }

    /// Builder: attaches a live/dry-run desktop snapshot immediately.
    pub fn with_live_desktop_snapshot(mut self) -> Result<Self, WmError> {
        self.refresh_desktops()?;
        Ok(self)
    }

    /// Updates the attached [`desktops::DesktopModel`] (and scalar mirrors)
    /// after a virtual-desktop [`WmAction`] succeeds so sequential actions
    /// observe coherent desktop count, active desktop, names, and pins.
    pub fn record_desktop_action(&mut self, action: &WmAction) {
        let Some(model) = self.desktop_model.as_mut() else {
            return;
        };
        match action {
            WmAction::OpenDesktop(index) => {
                let _ = model.open_desktop(*index);
            }
            WmAction::CloseDesktop(index) => {
                let _ = model.close_desktop(*index);
            }
            WmAction::CloseActiveDesktop => {
                let _ = model.close_active_desktop();
            }
            WmAction::RenameDesktop { index, name } => {
                let _ = model.rename_desktop(*index, name);
            }
            WmAction::RenameActiveDesktop(name) => {
                let _ = model.rename_active_desktop(name);
            }
            WmAction::SwitchDesktop(index) => {
                let _ = model.switch_desktop(*index);
            }
            WmAction::SwitchNextDesktop => {
                let _ = model.switch_next();
            }
            WmAction::SwitchPrevDesktop => {
                let _ = model.switch_prev();
            }
            WmAction::MoveWindowToDesktop(index) => {
                let _ = model.move_window(self.hwnd, *index);
            }
            WmAction::PinWindowToAllDesktops => {
                let _ = model.pin_window(self.hwnd);
            }
            WmAction::UnpinWindowFromAllDesktops => {
                let _ = model.unpin_window(self.hwnd);
            }
            WmAction::AutoCloseEmptyDesktops => {
                let _ = model.auto_close_empty_desktops();
            }
            _ => {}
        }
        self.sync_desktop_fields_from_model();
    }

    /// Re-syncs the scalar mirrors from the stored model. Call
    /// after mutating the model outside [`execute`] (execute
    /// itself never mutates the context).
    pub fn sync_desktop_fields_from_model(&mut self) {
        if let Some(model) = &self.desktop_model {
            self.active_desktop = model.active;
            self.desktop_count = model.len() as u8;
            self.desktop_window_counts = model
                .desktops
                .iter()
                .map(|desktop| desktop.windows.len() as u32)
                .collect();
            self.pinned_to_all = model.is_pinned(self.hwnd);
        }
    }

    /// Effective active desktop: the model when present, else the
    /// scalar mirror (fixture path).
    pub fn effective_active_desktop(&self) -> u8 {
        self.desktop_model
            .as_ref()
            .map(|model| model.active)
            .unwrap_or(self.active_desktop)
    }

    /// Effective desktop count: the model when present, else the
    /// scalar mirror (fixture path).
    pub fn effective_desktop_count(&self) -> u8 {
        self.desktop_model
            .as_ref()
            .map(|model| model.len() as u8)
            .unwrap_or(self.desktop_count)
    }

    /// Effective per-desktop window counts: the model when
    /// present, else the scalar mirror (fixture path).
    pub fn effective_desktop_window_counts(&self) -> Vec<u32> {
        match &self.desktop_model {
            Some(model) => model
                .desktops
                .iter()
                .map(|desktop| desktop.windows.len() as u32)
                .collect(),
            None => self.desktop_window_counts.clone(),
        }
    }

    /// Effective pinned flag for the target window: the model
    /// when present, else the scalar mirror (fixture path).
    pub fn effective_pinned_to_all(&self) -> bool {
        self.desktop_model
            .as_ref()
            .map(|model| model.is_pinned(self.hwnd))
            .unwrap_or(self.pinned_to_all)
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
        // / display minimize / focus / topmost / opacity / virtual
        // desktops).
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
        | WmAction::DecreaseOpacity
        | WmAction::OpenDesktop(_)
        | WmAction::CloseDesktop(_)
        | WmAction::CloseActiveDesktop
        | WmAction::RenameDesktop { .. }
        | WmAction::RenameActiveDesktop(_)
        | WmAction::SwitchDesktop(_)
        | WmAction::SwitchNextDesktop
        | WmAction::SwitchPrevDesktop
        | WmAction::MoveWindowToDesktop(_)
        | WmAction::PinWindowToAllDesktops
        | WmAction::UnpinWindowFromAllDesktops
        | WmAction::AutoCloseEmptyDesktops => Err(WmError::Unsupported),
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
/// WIN-15/16/18/19 perform their gated Win32 writes directly.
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
        WmAction::OpenDesktop(index) => win32::open_desktop_gated(index),
        WmAction::CloseDesktop(index) => win32::close_desktop_gated(index),
        WmAction::CloseActiveDesktop => {
            let active = ctx.effective_active_desktop();
            desktops::validate_desktop_number(active)?;
            win32::close_desktop_gated(active)
        }
        WmAction::RenameDesktop { index, name } => win32::rename_desktop_gated(index, name),
        WmAction::RenameActiveDesktop(name) => {
            let active = ctx.effective_active_desktop();
            desktops::validate_desktop_number(active)?;
            win32::rename_desktop_gated(active, name)
        }
        WmAction::SwitchDesktop(index) => win32::switch_desktop_gated(index),
        WmAction::SwitchNextDesktop => {
            let target = desktops::next_desktop(
                ctx.effective_active_desktop(),
                ctx.effective_desktop_count(),
            )?;
            win32::switch_desktop_gated(target)
        }
        WmAction::SwitchPrevDesktop => {
            let target = desktops::prev_desktop(
                ctx.effective_active_desktop(),
                ctx.effective_desktop_count(),
            )?;
            win32::switch_desktop_gated(target)
        }
        WmAction::MoveWindowToDesktop(index) => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            // With an authoritative model, the target must exist
            // (the scalar-only fixture path still allows any 1..=9,
            // matching the gated dry-run log contract).
            if ctx.desktop_model.is_some() {
                desktops::validate_desktop_number(index)?;
                if (index as usize) > (ctx.effective_desktop_count() as usize) {
                    return Err(WmError::InvalidDesktop);
                }
            }
            win32::move_window_to_desktop_gated(ctx.hwnd, index)
        }
        WmAction::PinWindowToAllDesktops => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            win32::pin_window_to_all_desktops_gated(ctx.hwnd)
        }
        WmAction::UnpinWindowFromAllDesktops => {
            if ctx.hwnd == 0 {
                return Err(WmError::InvalidHwnd);
            }
            check_uipi(ctx.window_elevated, ctx.self_elevated)?;
            win32::unpin_window_from_all_desktops_gated(ctx.hwnd)
        }
        WmAction::AutoCloseEmptyDesktops => {
            let counts = ctx.effective_desktop_window_counts();
            let active = ctx.effective_active_desktop();
            let plan = desktops::auto_close_plan(&counts, active);
            if plan.is_empty() {
                Ok(ApplyOutcome::dry_run("AutoCloseEmptyDesktops", "closed=0"))
            } else {
                let mut last = None;
                for index in plan.iter().rev() {
                    last = Some(win32::close_desktop_gated(*index)?);
                }
                let last = last.expect("plan is non-empty");
                Ok(ApplyOutcome {
                    api: last.api.clone(),
                    detail: format!("closed={} {}", plan.len(), last.detail),
                    dry_run: last.dry_run,
                    target: None,
                })
            }
        }
        action => {
            let outcome = plan_command(action, ctx, half_cycle)?;
            apply_layout(&outcome, ctx, stack)
        }
    }
}

/// Production-aware wrapper over [`execute`] that lazily ensures
/// `ctx.desktop_model` is populated via [`ExecContext::refresh_desktops`] and
/// advances the model state after every virtual-desktop command succeeds.
pub fn execute_session(
    command: &WmCommand,
    ctx: &mut ExecContext,
    stack: &mut RestoreStack,
    fullscreen: &mut FullscreenTracker,
    half_cycle: Option<HalfStep>,
) -> Result<ApplyOutcome, WmError> {
    if ctx.desktop_model.is_none()
        && matches!(
            command.action,
            WmAction::OpenDesktop(_)
                | WmAction::CloseDesktop(_)
                | WmAction::CloseActiveDesktop
                | WmAction::RenameDesktop { .. }
                | WmAction::RenameActiveDesktop(_)
                | WmAction::SwitchDesktop(_)
                | WmAction::SwitchNextDesktop
                | WmAction::SwitchPrevDesktop
                | WmAction::MoveWindowToDesktop(_)
                | WmAction::PinWindowToAllDesktops
                | WmAction::UnpinWindowFromAllDesktops
                | WmAction::AutoCloseEmptyDesktops
        )
    {
        ctx.refresh_desktops()?;
    }
    let outcome = execute(command, ctx, stack, fullscreen, half_cycle)?;
    ctx.record_desktop_action(&command.action);
    Ok(outcome)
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
        // WIN-01…07 (44) + WIN-08…16,19 (17 new) + WIN-18 (52 new).
        assert_eq!(commands.len(), 113);
        let mut ids: Vec<_> = commands.iter().map(|command| command.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), commands.len(), "command ids must be unique");
        // Every feature is represented.
        for feature in [
            "WIN-01", "WIN-02", "WIN-03", "WIN-04", "WIN-05", "WIN-06", "WIN-07", "WIN-08",
            "WIN-10", "WIN-11", "WIN-12", "WIN-13", "WIN-14", "WIN-15", "WIN-16", "WIN-17",
            "WIN-18", "WIN-19",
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
            ("open virtual desktop 1", "open-desktop-1"),
            ("close virtual desktop 2", "close-desktop-2"),
            ("close active virtual desktop", "close-active-desktop"),
            ("rename virtual desktop 3", "rename-desktop-3"),
            ("rename active virtual desktop", "rename-active-desktop"),
            ("switch to virtual desktop four", "switch-desktop-4"),
            ("switch to next virtual desktop", "switch-next-desktop"),
            (
                "switch to previous virtual desktop",
                "switch-previous-desktop",
            ),
            (
                "move window to virtual desktop five",
                "move-window-to-desktop-5",
            ),
            (
                "pin window to all virtual desktops",
                "pin-window-to-all-desktops",
            ),
            (
                "unpin window from all virtual desktops",
                "unpin-window-from-all-desktops",
            ),
            ("auto close empty desktops", "auto-close-empty-desktops"),
            ("pin to all desktops", "pin-window-to-all-desktops"),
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
        // WIN-18: "virtual desktop" / "workspace" / "pin" all surface
        // the virtual-desktop commands (52 of them).
        for query in ["virtual desktop", "workspace"] {
            let hits = find_commands(query);
            let win18: Vec<_> = hits
                .iter()
                .filter(|hit| hit.command.feature == "WIN-18")
                .collect();
            assert_eq!(
                win18.len(),
                52,
                "query {query:?} must find every WIN-18 command"
            );
        }
        let pin_hits = find_commands("pin");
        let pin_ids: Vec<_> = pin_hits.iter().take(3).map(|hit| hit.command.id).collect();
        // Toggle Always on Top carries an exact "pin window" alias
        // (WIN-19) and ranks between the two WIN-18 pin commands.
        assert_eq!(pin_ids.first(), Some(&"pin-window-to-all-desktops"));
        assert!(
            pin_ids.contains(&"unpin-window-from-all-desktops"),
            "query \"pin\" must surface unpin in the top 3: {pin_hits:?}"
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

    #[test]
    fn virtual_desktop_commands_log_the_expected_com_calls() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let mut ctx = fixture_ctx();
        ctx.active_desktop = 2;
        ctx.desktop_count = 3;
        ctx.desktop_window_counts = vec![2, 1, 0];
        let mut stack = RestoreStack::new();
        let mut tracker = FullscreenTracker::new();
        // Open / switch / close / rename log one COM call each.
        let cases: [(&str, &str, &str); 7] = [
            (
                "open-desktop-2",
                "IVirtualDesktopManagerInternal::CreateDesktop",
                "desktop=2",
            ),
            (
                "switch-desktop-3",
                "IVirtualDesktopManagerInternal::SwitchDesktop",
                "desktop=3",
            ),
            (
                "close-desktop-3",
                "IVirtualDesktopManagerInternal::RemoveDesktop",
                "desktop=3",
            ),
            (
                "rename-desktop-1",
                "IVirtualDesktopManagerInternal::SetName",
                "desktop=1",
            ),
            (
                "rename-active-desktop",
                "IVirtualDesktopManagerInternal::SetName",
                "desktop=2",
            ),
            (
                "close-active-desktop",
                "IVirtualDesktopManagerInternal::RemoveDesktop",
                "desktop=2",
            ),
            (
                "close-desktop-1",
                "IVirtualDesktopManagerInternal::RemoveDesktop",
                "desktop=1",
            ),
        ];
        for (id, api, detail_part) in cases {
            zug_platform::log().clear();
            let cmd = command_by_id(id).unwrap();
            let outcome = execute(&cmd, &ctx, &mut stack, &mut tracker, None).unwrap();
            assert!(outcome.dry_run, "{id}");
            assert_eq!(outcome.api, api, "{id}");
            let entries = zug_platform::log().entries();
            assert_eq!(entries.len(), 1, "{id}: {entries:?}");
            assert_eq!(entries[0].api, api, "{id}");
            assert!(
                entries[0].detail.contains(detail_part),
                "{id}: {:?}",
                entries[0].detail
            );
        }
        // Next/previous wrap over desktop_count (active 2 of 3).
        zug_platform::log().clear();
        let next = command_by_id("switch-next-desktop").unwrap();
        execute(&next, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(
            entries[0].api,
            "IVirtualDesktopManagerInternal::SwitchDesktop"
        );
        assert!(
            entries[0].detail.contains("desktop=3"),
            "{:?}",
            entries[0].detail
        );
        zug_platform::log().clear();
        let prev = command_by_id("switch-previous-desktop").unwrap();
        execute(&prev, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert!(
            entries[0].detail.contains("desktop=1"),
            "{:?}",
            entries[0].detail
        );
        // Wrap: active 3 -> next is 1; active 1 -> prev is 3.
        ctx.active_desktop = 3;
        zug_platform::log().clear();
        execute(&next, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert!(
            entries[0].detail.contains("desktop=1"),
            "{:?}",
            entries[0].detail
        );
        ctx.active_desktop = 1;
        zug_platform::log().clear();
        execute(&prev, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert!(
            entries[0].detail.contains("desktop=3"),
            "{:?}",
            entries[0].detail
        );
        ctx.active_desktop = 2;
        // Move / pin / unpin log the public/pinned COM calls.
        zug_platform::log().clear();
        let move_cmd = command_by_id("move-window-to-desktop-3").unwrap();
        let outcome = execute(&move_cmd, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert!(outcome.dry_run);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(
            entries[0].api,
            "IVirtualDesktopManager::MoveWindowToDesktop"
        );
        assert!(
            entries[0].detail.contains("desktop=3"),
            "{:?}",
            entries[0].detail
        );
        assert!(
            entries[0]
                .detail
                .contains(&format!("hwnd=0x{:X}", ctx.hwnd)),
            "{:?}",
            entries[0].detail
        );
        zug_platform::log().clear();
        let pin = command_by_id("pin-window-to-all-desktops").unwrap();
        execute(&pin, &ctx, &mut stack, &mut tracker, None).unwrap();
        let unpin = command_by_id("unpin-window-from-all-desktops").unwrap();
        execute(&unpin, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].api, "IVirtualDesktopPinnedApps::PinView");
        assert_eq!(entries[1].api, "IVirtualDesktopPinnedApps::UnpinView");
        // Auto Close Empty Desktops closest every empty non-active
        // (counts [2,1,0] with active 2 closes only desktop 3).
        zug_platform::log().clear();
        let auto = command_by_id("auto-close-empty-desktops").unwrap();
        let outcome = execute(&auto, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert!(outcome.dry_run);
        assert!(outcome.detail.contains("closed=1"), "{}", outcome.detail);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(
            entries[0].api,
            "IVirtualDesktopManagerInternal::RemoveDesktop"
        );
        assert!(
            entries[0].detail.contains("desktop=3"),
            "{:?}",
            entries[0].detail
        );
        // Nothing empty -> a dry-run record with no COM call.
        ctx.desktop_window_counts = vec![1, 1, 1];
        zug_platform::log().clear();
        let outcome = execute(&auto, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(outcome.api, "AutoCloseEmptyDesktops");
        assert_eq!(outcome.detail, "closed=0");
        assert!(
            zug_platform::log().is_empty(),
            "no COM call when nothing to close"
        );
        ctx.desktop_window_counts = vec![2, 1, 0];
        // Planner refuses desktop actions (they have no rect).
        assert_eq!(
            plan_command(WmAction::MoveWindowToDesktop(2), &ctx, None),
            Err(WmError::Unsupported)
        );
        assert_eq!(
            plan_command(WmAction::PinWindowToAllDesktops, &ctx, None),
            Err(WmError::Unsupported)
        );
        // Invalid desktop numbers / handles refuse before any call.
        zug_platform::log().clear();
        let bad = command_by_id("open-desktop-1").unwrap();
        let bad_action = WmAction::OpenDesktop(0);
        let mut bad_cmd = bad;
        bad_cmd.action = bad_action;
        assert_eq!(
            execute(&bad_cmd, &ctx, &mut stack, &mut tracker, None),
            Err(WmError::InvalidDesktop)
        );
        let mut no_hwnd = fixture_ctx();
        no_hwnd.hwnd = 0;
        assert_eq!(
            execute(&move_cmd, &no_hwnd, &mut stack, &mut tracker, None),
            Err(WmError::InvalidHwnd)
        );
        assert_eq!(
            execute(&pin, &no_hwnd, &mut stack, &mut tracker, None),
            Err(WmError::InvalidHwnd)
        );
        // UIPI blocks moving/pinning an elevated window.
        let mut elevated = fixture_ctx();
        elevated.window_elevated = true;
        assert_eq!(
            execute(&move_cmd, &elevated, &mut stack, &mut tracker, None),
            Err(WmError::UipiBlocked)
        );
        assert_eq!(
            execute(&pin, &elevated, &mut stack, &mut tracker, None),
            Err(WmError::UipiBlocked)
        );
        // Invalid active/count for next/previous refuses honestly.
        let mut bad_ctx = fixture_ctx();
        bad_ctx.active_desktop = 9;
        bad_ctx.desktop_count = 3;
        assert_eq!(
            execute(&next, &bad_ctx, &mut stack, &mut tracker, None),
            Err(WmError::InvalidDesktop)
        );
        assert!(
            zug_platform::log().is_empty(),
            "no COM call after these refusals: {:?}",
            zug_platform::log().entries()
        );
        // Desktop ops never touch the restore stack.
        assert_eq!(stack.depth(ctx.hwnd), 0);
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }

    #[test]
    fn desktop_model_snapshot_drives_next_prev_and_auto_close() {
        let _guard = env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        // Production snapshot: three desktops, active 2, windows
        // [2 on 1, 1 on 2, 0 on 3]. The scalar mirrors are synced
        // from the model at construction.
        let mut model = desktops::DesktopModel::with_desktops(3);
        model.move_window(0x1001_A001, 1).unwrap();
        model.move_window(0x1001_A002, 1).unwrap();
        model.move_window(0x1001_A003, 2).unwrap();
        model.switch_desktop(2).unwrap();
        let ctx = fixture_ctx().with_desktop_model(model);
        assert_eq!(ctx.active_desktop, 2);
        assert_eq!(ctx.desktop_count, 3);
        assert_eq!(ctx.desktop_window_counts, vec![2, 1, 0]);
        assert!(!ctx.desktop_model.as_ref().unwrap().is_pinned(ctx.hwnd));
        let mut stack = RestoreStack::new();
        let mut tracker = FullscreenTracker::new();
        // Next/prev wrap over the model's count (active 2 of 3).
        let next = command_by_id("switch-next-desktop").unwrap();
        zug_platform::log().clear();
        execute(&next, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert!(
            entries[0].detail.contains("desktop=3"),
            "{:?}",
            entries[0].detail
        );
        // Close-active / rename-active resolve through the model.
        let close_active = command_by_id("close-active-desktop").unwrap();
        zug_platform::log().clear();
        execute(&close_active, &ctx, &mut stack, &mut tracker, None).unwrap();
        let entries = zug_platform::log().entries();
        assert!(
            entries[0].detail.contains("desktop=2"),
            "{:?}",
            entries[0].detail
        );
        // Auto-close uses the model's counts (only desktop 3 empty).
        let auto = command_by_id("auto-close-empty-desktops").unwrap();
        zug_platform::log().clear();
        let outcome = execute(&auto, &ctx, &mut stack, &mut tracker, None).unwrap();
        assert!(outcome.dry_run);
        assert!(outcome.detail.contains("closed=1"), "{}", outcome.detail);
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert!(
            entries[0].detail.contains("desktop=3"),
            "{:?}",
            entries[0].detail
        );
        // With a model, moving beyond its count refuses honestly.
        let far = command_by_id("move-window-to-desktop-9").unwrap();
        assert_eq!(
            execute(&far, &ctx, &mut stack, &mut tracker, None),
            Err(WmError::InvalidDesktop)
        );
        // The scalar-only fixture path still allows any 1..=9.
        let mut stale = fixture_ctx();
        stale.active_desktop = 2;
        stale.desktop_count = 3;
        stale.desktop_window_counts = vec![2, 1, 0];
        let near = command_by_id("move-window-to-desktop-3").unwrap();
        assert!(execute(&near, &stale, &mut stack, &mut tracker, None).is_ok());
        // Mutating the model and re-syncing updates the mirrors.
        let mut live = fixture_ctx().with_desktop_model(desktops::DesktopModel::with_desktops(2));
        live.desktop_model
            .as_mut()
            .unwrap()
            .move_window(7, 1)
            .unwrap();
        live.sync_desktop_fields_from_model();
        assert_eq!(live.desktop_window_counts, vec![1, 0]);
        assert_eq!(live.effective_desktop_window_counts(), vec![1, 0]);
        // Production session execution refreshes and advances model state cleanly.
        let open2 = command_by_id("open-desktop-2").unwrap();
        let next_d = command_by_id("switch-next-desktop").unwrap();
        let mut session = fixture_ctx();
        execute_session(&open2, &mut session, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(session.effective_desktop_count(), 2);
        assert_eq!(session.effective_active_desktop(), 2);
        execute_session(&next_d, &mut session, &mut stack, &mut tracker, None).unwrap();
        assert_eq!(session.effective_active_desktop(), 1);
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
