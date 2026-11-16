//! Virtual desktops (WIN-18): open/close/rename/switch/move plus
//! pin-to-all and Auto Close Empty Desktops.
//!
//! The pure half is [`DesktopModel`]: an in-memory ordered list of
//! [`VirtualDesktop`]s (positions `1..=9`), the active desktop, the
//! pinned-to-all window set and the Auto Close Empty Desktops rule.
//! It is total and side-effect free, so it is unit-tested over
//! injected fixtures on any host — the same split as the planner and
//! the switcher.
//!
//! The Win32 half lives in [`crate::win32`] behind its gated
//! helpers: the *public* `IVirtualDesktopManager`
//! (`MoveWindowToDesktop` / `GetWindowDesktopId` /
//! `IsWindowOnCurrentVirtualDesktop`) for window moves and queries,
//! and the build-adaptive raw-COM `IVirtualDesktopManagerInternal` /
//! `IVirtualDesktopPinnedApps` for switch/create/rename/pin. Every
//! gated helper consults `zug_platform::skip_if_dry_run` first, so
//! lab and tests (always dry-run) never touch real desktops
//! (AGENTS.md §2.4). We deliberately do **not** depend on `winvd`:
//! it targets only build 26100.2605, while the raw-COM probing in
//! [`crate::win32`] adapts across Windows 11 builds and reports the
//! GUIDs it tried when none match.

use crate::errors::WmError;

/// Largest virtual desktop index the launcher addresses (`1..=9`).
pub const MAX_DESKTOPS: u8 = 9;

/// Longest desktop name kept (chars, after trimming).
pub const MAX_DESKTOP_NAME_CHARS: usize = 64;

/// Default name for desktop `index` (`"Desktop 1"`, …).
pub fn default_desktop_name(index: u8) -> String {
    format!("Desktop {index}")
}

/// Validates a `1..=9` desktop number; anything else is
/// [`WmError::InvalidDesktop`].
pub fn validate_desktop_number(index: u8) -> Result<u8, WmError> {
    if (1..=MAX_DESKTOPS).contains(&index) {
        Ok(index)
    } else {
        Err(WmError::InvalidDesktop)
    }
}

/// Validates a desktop name and returns its trimmed form.
///
/// Empty/blank names, NUL bytes and names over
/// [`MAX_DESKTOP_NAME_CHARS`] chars are
/// [`WmError::InvalidDesktopName`].
pub fn validate_desktop_name(name: &str) -> Result<String, WmError> {
    if name.contains('\0') {
        return Err(WmError::InvalidDesktopName);
    }
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_DESKTOP_NAME_CHARS {
        return Err(WmError::InvalidDesktopName);
    }
    Ok(trimmed.to_owned())
}

/// One virtual desktop: its ordered position, display name and the
/// HWNDs hosted on it. Pinned-to-all windows live in
/// [`DesktopModel::pinned`] instead (they are visible everywhere, so
/// they are not owned by any single desktop).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualDesktop {
    /// Ordered position, `1..=9`.
    pub index: u8,
    /// Display name (`"Desktop 1"` until renamed).
    pub name: String,
    /// HWNDs hosted here, in arrival order (no duplicates).
    pub windows: Vec<isize>,
}

impl VirtualDesktop {
    /// An empty desktop with the default name.
    pub fn new(index: u8) -> Self {
        Self {
            index,
            name: default_desktop_name(index),
            windows: Vec::new(),
        }
    }

    /// An empty desktop with an explicit (validated) name.
    pub fn named(index: u8, name: &str) -> Result<Self, WmError> {
        validate_desktop_number(index)?;
        Ok(Self {
            index,
            name: validate_desktop_name(name)?,
            windows: Vec::new(),
        })
    }

    /// Whether the desktop hosts no window.
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// How many windows the desktop hosts.
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }
}

/// Pure ordered model of the user's virtual desktops.
///
/// * `desktops` is ordered; `desktops[i].index == (i + 1) as u8`
///   holds after every mutation (closing shifts later desktops down).
/// * `active` is one of the existing indices.
/// * `pinned` is the set of HWNDs shown on every desktop, in
///   insertion order (no duplicates).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopModel {
    /// Ordered desktops, always non-empty, at most 9.
    pub desktops: Vec<VirtualDesktop>,
    /// Active desktop index (`1..=desktops.len()`).
    pub active: u8,
    /// HWNDs pinned to all desktops.
    pub pinned: Vec<isize>,
}

impl DesktopModel {
    /// One empty desktop (`"Desktop 1"`), active.
    pub fn new() -> Self {
        Self {
            desktops: vec![VirtualDesktop::new(1)],
            active: 1,
            pinned: Vec::new(),
        }
    }

    /// `count` empty desktops (`1..=count`, clamped to `1..=9`),
    /// active `1`.
    pub fn with_desktops(count: usize) -> Self {
        let count = count.clamp(1, MAX_DESKTOPS as usize);
        let desktops: Vec<VirtualDesktop> = (1..=count as u8).map(VirtualDesktop::new).collect();
        Self {
            desktops,
            active: 1,
            pinned: Vec::new(),
        }
    }

    /// Number of existing desktops.
    pub fn len(&self) -> usize {
        self.desktops.len()
    }

    /// Whether there are no desktops (never true by construction,
    /// kept for `clippy::len_without_is_empty` hygiene callers).
    pub fn is_empty(&self) -> bool {
        self.desktops.is_empty()
    }

    /// The desktop at ordered position `index` (`1..=len`), if any.
    pub fn desktop(&self, index: u8) -> Option<&VirtualDesktop> {
        self.desktops.get((index as usize).checked_sub(1)?)
    }

    fn desktop_mut(&mut self, index: u8) -> Option<&mut VirtualDesktop> {
        self.desktops.get_mut((index as usize).checked_sub(1)?)
    }

    fn renumber(&mut self) {
        for (offset, desktop) in self.desktops.iter_mut().enumerate() {
            desktop.index = (offset + 1) as u8;
        }
    }

    /// Ensures desktops exist up to `index` (creating intermediate
    /// ones with default names) and makes it active.
    pub fn open_desktop(&mut self, index: u8) -> Result<(), WmError> {
        validate_desktop_number(index)?;
        while (self.desktops.len() as u8) < index {
            let next = self.desktops.len() as u8 + 1;
            self.desktops.push(VirtualDesktop::new(next));
        }
        self.active = index;
        Ok(())
    }

    /// Switches to an existing desktop.
    pub fn switch_desktop(&mut self, index: u8) -> Result<(), WmError> {
        validate_desktop_number(index)?;
        if self.desktop(index).is_none() {
            return Err(WmError::InvalidDesktop);
        }
        self.active = index;
        Ok(())
    }

    /// Switches to the next desktop, wrapping past the end.
    pub fn switch_next(&mut self) -> Result<u8, WmError> {
        let target = self.active % self.desktops.len() as u8 + 1;
        self.switch_desktop(target)?;
        Ok(target)
    }

    /// Switches to the previous desktop, wrapping before the start.
    pub fn switch_prev(&mut self) -> Result<u8, WmError> {
        let len = self.desktops.len() as u8;
        let target = if self.active <= 1 {
            len
        } else {
            self.active - 1
        };
        self.switch_desktop(target)?;
        Ok(target)
    }

    /// Closes the desktop at `index`.
    ///
    /// Refuses with [`WmError::InvalidDesktop`] when the desktop does
    /// not exist or it is the last remaining one (Windows always
    /// keeps at least one desktop). The closed desktop's windows move
    /// to the desktop that becomes active — the closed desktop's
    /// predecessor, or the successor when closing `1`. Closing a
    /// non-active desktop leaves the active desktop on its window.
    pub fn close_desktop(&mut self, index: u8) -> Result<Vec<isize>, WmError> {
        validate_desktop_number(index)?;
        if self.desktop(index).is_none() || self.desktops.len() <= 1 {
            return Err(WmError::InvalidDesktop);
        }
        let closing = self.desktops.remove((index - 1) as usize);
        let fallback = if index <= 1 {
            // Closed `1`: the old `2` (now `1`) takes over.
            1
        } else {
            index - 1
        };
        if self.active == index {
            self.active = fallback;
        } else if self.active > index {
            self.active -= 1;
        }
        if let Some(survivor) = self.desktop_mut(self.active) {
            for hwnd in &closing.windows {
                if !survivor.windows.contains(hwnd) {
                    survivor.windows.push(*hwnd);
                }
            }
        }
        self.renumber();
        Ok(closing.windows)
    }

    /// Closes the active desktop.
    pub fn close_active_desktop(&mut self) -> Result<Vec<isize>, WmError> {
        self.close_desktop(self.active)
    }

    /// Renames the desktop at `index`.
    pub fn rename_desktop(&mut self, index: u8, name: &str) -> Result<String, WmError> {
        validate_desktop_number(index)?;
        let name = validate_desktop_name(name)?;
        let desktop = self.desktop_mut(index).ok_or(WmError::InvalidDesktop)?;
        desktop.name = name.clone();
        Ok(name)
    }

    /// Renames the active desktop.
    pub fn rename_active_desktop(&mut self, name: &str) -> Result<String, WmError> {
        let active = self.active;
        self.rename_desktop(active, name)
    }

    /// Moves `hwnd` onto the desktop at `to`.
    ///
    /// The window is removed from whichever desktop hosts it (if
    /// any) and appended to the target (no duplicates). A pinned
    /// window stays pinned: it remains on every desktop, and the
    /// move only records the hosted copy on the target.
    pub fn move_window(&mut self, hwnd: isize, to: u8) -> Result<(), WmError> {
        if hwnd == 0 {
            return Err(WmError::InvalidHwnd);
        }
        validate_desktop_number(to)?;
        if self.desktop(to).is_none() {
            return Err(WmError::InvalidDesktop);
        }
        for desktop in &mut self.desktops {
            desktop.windows.retain(|&hosted| hosted != hwnd);
        }
        if let Some(target) = self.desktop_mut(to) {
            if !target.windows.contains(&hwnd) {
                target.windows.push(hwnd);
            }
        }
        Ok(())
    }

    /// Pins `hwnd` to all desktops (idempotent).
    pub fn pin_window(&mut self, hwnd: isize) -> Result<(), WmError> {
        if hwnd == 0 {
            return Err(WmError::InvalidHwnd);
        }
        if !self.pinned.contains(&hwnd) {
            self.pinned.push(hwnd);
        }
        Ok(())
    }

    /// Unpins `hwnd` from all desktops (idempotent).
    pub fn unpin_window(&mut self, hwnd: isize) -> Result<(), WmError> {
        if hwnd == 0 {
            return Err(WmError::InvalidHwnd);
        }
        self.pinned.retain(|&pinned| pinned != hwnd);
        Ok(())
    }

    /// Whether `hwnd` is pinned to all desktops.
    pub fn is_pinned(&self, hwnd: isize) -> bool {
        self.pinned.contains(&hwnd)
    }

    /// Indices (original positions, ascending) that Auto Close
    /// Empty Desktops would close: every empty desktop except the
    /// active one, in an order that is safe to apply highest-first.
    pub fn auto_close_candidates(&self) -> Vec<u8> {
        if self.desktops.len() <= 1 {
            return Vec::new();
        }
        self.desktops
            .iter()
            .filter(|desktop| desktop.is_empty() && desktop.index != self.active)
            .map(|desktop| desktop.index)
            .collect()
    }

    /// Auto Close Empty Desktops: closes every empty non-active
    /// desktop, highest position first so indices stay valid while
    /// applying. Returns the closed indices (original positions).
    pub fn auto_close_empty_desktops(&mut self) -> Vec<u8> {
        let mut closed = Vec::new();
        for index in self.auto_close_candidates().into_iter().rev() {
            if self.close_desktop(index).is_ok() {
                // `index` was the position before any higher closes;
                // after closing higher ones the same position still
                // names the same desktop.
                closed.push(index);
            }
        }
        // Return ascending for stable assertions/logs.
        closed.sort_unstable();
        closed
    }
}

impl Default for DesktopModel {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure Auto Close Empty Desktops plan from per-desktop window
/// counts: positions (`1`-based) of empty desktops to close, never
/// including `active` and never the last remaining desktop.
///
/// `window_counts[i]` is the window count of desktop `i + 1`.
/// Out-of-range `active` simply keeps every desktop (an honest
/// "nothing to do" instead of guessing).
pub fn auto_close_plan(window_counts: &[u32], active: u8) -> Vec<u8> {
    if window_counts.len() <= 1 || active == 0 || (active as usize) > window_counts.len() {
        return Vec::new();
    }
    window_counts
        .iter()
        .enumerate()
        .filter_map(|(offset, &count)| {
            let index = (offset + 1) as u8;
            (count == 0 && index != active).then_some(index)
        })
        .collect()
}

/// Next active position when switching forward (wraps).
pub fn next_desktop(active: u8, count: u8) -> Result<u8, WmError> {
    validate_desktop_number(active)?;
    if count == 0 || count > MAX_DESKTOPS {
        return Err(WmError::InvalidDesktop);
    }
    if (active as usize) > (count as usize) {
        return Err(WmError::InvalidDesktop);
    }
    Ok(active % count + 1)
}

/// Previous active position when switching backward (wraps).
pub fn prev_desktop(active: u8, count: u8) -> Result<u8, WmError> {
    validate_desktop_number(active)?;
    if count == 0 || count > MAX_DESKTOPS {
        return Err(WmError::InvalidDesktop);
    }
    if (active as usize) > (count as usize) {
        return Err(WmError::InvalidDesktop);
    }
    Ok(if active <= 1 { count } else { active - 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_names_validate() {
        assert_eq!(validate_desktop_number(1), Ok(1));
        assert_eq!(validate_desktop_number(9), Ok(9));
        assert_eq!(validate_desktop_number(0), Err(WmError::InvalidDesktop));
        assert_eq!(validate_desktop_number(10), Err(WmError::InvalidDesktop));
        assert_eq!(
            validate_desktop_name(" Work "),
            Ok("Work".to_owned()),
            "trims"
        );
        assert_eq!(
            validate_desktop_name("  "),
            Err(WmError::InvalidDesktopName)
        );
        assert_eq!(
            validate_desktop_name("a\0b"),
            Err(WmError::InvalidDesktopName)
        );
        let long = "x".repeat(MAX_DESKTOP_NAME_CHARS + 1);
        assert_eq!(
            validate_desktop_name(&long),
            Err(WmError::InvalidDesktopName)
        );
        assert_eq!(default_desktop_name(3), "Desktop 3");
    }

    #[test]
    fn open_ensures_desktops_and_switches() {
        let mut model = DesktopModel::new();
        model.open_desktop(3).unwrap();
        assert_eq!(model.len(), 3);
        assert_eq!(model.active, 3);
        assert_eq!(model.desktop(2).unwrap().name, "Desktop 2");
        assert_eq!(model.desktop(1).unwrap().name, "Desktop 1");
        // Switching to a non-existent desktop refuses.
        assert_eq!(model.switch_desktop(4), Err(WmError::InvalidDesktop));
        assert_eq!(model.open_desktop(0), Err(WmError::InvalidDesktop));
        assert_eq!(model.open_desktop(10), Err(WmError::InvalidDesktop));
    }

    #[test]
    fn switch_next_prev_wrap_around() {
        let mut model = DesktopModel::with_desktops(3);
        model.switch_desktop(3).unwrap();
        assert_eq!(model.switch_next().unwrap(), 1, "wraps past the end");
        assert_eq!(model.switch_prev().unwrap(), 3, "wraps before the start");
        assert_eq!(model.switch_prev().unwrap(), 2);
        assert_eq!(next_desktop(2, 3), Ok(3));
        assert_eq!(next_desktop(3, 3), Ok(1));
        assert_eq!(prev_desktop(1, 3), Ok(3));
        assert_eq!(prev_desktop(0, 3), Err(WmError::InvalidDesktop));
        assert_eq!(next_desktop(4, 3), Err(WmError::InvalidDesktop));
    }

    #[test]
    fn close_moves_windows_and_refuses_the_last_desktop() {
        let mut model = DesktopModel::with_desktops(3);
        model.move_window(10, 2).unwrap();
        model.move_window(11, 2).unwrap();
        model.switch_desktop(2).unwrap();
        let moved = model.close_desktop(2).unwrap();
        assert_eq!(moved, vec![10, 11]);
        // Closed the active desktop: the predecessor takes the windows.
        assert_eq!(model.active, 1);
        assert_eq!(model.len(), 2);
        assert_eq!(model.desktop(1).unwrap().windows, vec![10, 11]);
        // Closing `1` hands the windows to the old `2` (now `1`).
        model.close_desktop(1).unwrap();
        assert_eq!(model.active, 1);
        // One desktop left: closing it refuses.
        assert_eq!(model.close_desktop(1), Err(WmError::InvalidDesktop));
        assert_eq!(model.close_active_desktop(), Err(WmError::InvalidDesktop));
        assert_eq!(model.close_desktop(0), Err(WmError::InvalidDesktop));
    }

    #[test]
    fn rename_trims_and_validates() {
        let mut model = DesktopModel::with_desktops(2);
        assert_eq!(
            model.rename_desktop(1, " Work ").unwrap(),
            "Work".to_owned()
        );
        model.rename_active_desktop("Play").unwrap();
        assert_eq!(model.desktop(1).unwrap().name, "Play");
        assert_eq!(
            model.rename_desktop(1, "   "),
            Err(WmError::InvalidDesktopName)
        );
        assert_eq!(
            model.rename_desktop(9, "Nope"),
            Err(WmError::InvalidDesktop)
        );
    }

    #[test]
    fn move_pin_and_unpin_round_trip() {
        let mut model = DesktopModel::with_desktops(2);
        model.move_window(10, 1).unwrap();
        model.move_window(10, 2).unwrap();
        assert!(model.desktop(1).unwrap().windows.is_empty());
        assert_eq!(model.desktop(2).unwrap().windows, vec![10]);
        // A pinned window survives moves and closes the set.
        model.pin_window(10).unwrap();
        model.pin_window(10).unwrap();
        assert!(model.is_pinned(10));
        assert_eq!(model.pinned.len(), 1, "pin is idempotent");
        model.move_window(10, 1).unwrap();
        assert!(model.is_pinned(10), "moving keeps the pin");
        model.unpin_window(10).unwrap();
        model.unpin_window(10).unwrap();
        assert!(!model.is_pinned(10), "unpin is idempotent");
        assert_eq!(model.move_window(0, 1), Err(WmError::InvalidHwnd));
        assert_eq!(model.pin_window(0), Err(WmError::InvalidHwnd));
        assert_eq!(model.unpin_window(0), Err(WmError::InvalidHwnd));
        assert_eq!(model.move_window(10, 5), Err(WmError::InvalidDesktop));
    }

    #[test]
    fn auto_close_keeps_active_and_removes_only_empty() {
        let mut model = DesktopModel::with_desktops(4);
        model.move_window(10, 1).unwrap();
        model.move_window(20, 3).unwrap();
        // Active 1 hosts a window; 2 and 4 are empty.
        assert_eq!(model.auto_close_candidates(), vec![2, 4]);
        assert_eq!(model.auto_close_empty_desktops(), vec![2, 4]);
        assert_eq!(model.len(), 2);
        assert_eq!(model.active, 1);
        // Nothing left to close; a lone desktop never closes.
        assert!(model.auto_close_empty_desktops().is_empty());
        assert_eq!(DesktopModel::new().auto_close_empty_desktops().len(), 0);
    }

    #[test]
    fn auto_close_plan_ignores_active_and_degenerate_inputs() {
        assert_eq!(auto_close_plan(&[2, 0, 1, 0], 1), vec![2, 4]);
        assert_eq!(auto_close_plan(&[0, 0], 1), vec![2]);
        assert!(auto_close_plan(&[0], 1).is_empty(), "last desktop stays");
        assert!(auto_close_plan(&[0, 0], 0).is_empty(), "bad active");
        assert!(auto_close_plan(&[0, 0], 9).is_empty(), "bad active");
        assert!(auto_close_plan(&[], 1).is_empty());
    }
}
