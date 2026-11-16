//! Restore stack + fullscreen toggle state (WIN-07).
//!
//! Spec WIN-07: "restore stack (multi-level undo)" — every applied
//! layout records the window's *previous* rect, and Undo pops the last
//! one per HWND. Fullscreen remembers the rect it covered, so toggling
//! twice returns to the exact earlier geometry. Both are pure stores:
//! executors push before every move and pop for undo.

use std::collections::HashMap;

use crate::types::WindowRect;

/// Per-HWND undo stack of previous rects.
#[derive(Clone, Debug, Default)]
pub struct RestoreStack {
    stacks: HashMap<isize, Vec<WindowRect>>,
}

impl RestoreStack {
    /// Empty stack set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the window's current rect before a move is applied.
    pub fn push(&mut self, hwnd: isize, rect: WindowRect) {
        if hwnd == 0 || rect.is_empty() {
            return;
        }
        self.stacks.entry(hwnd).or_default().push(rect);
    }

    /// Pops the most recent previous rect (Undo), if any.
    pub fn pop(&mut self, hwnd: isize) -> Option<WindowRect> {
        let stack = self.stacks.get_mut(&hwnd)?;
        let rect = stack.pop();
        if stack.is_empty() {
            self.stacks.remove(&hwnd);
        }
        rect
    }

    /// Peeks at the next rect Undo would restore, without popping.
    pub fn peek(&self, hwnd: isize) -> Option<WindowRect> {
        self.stacks
            .get(&hwnd)
            .and_then(|stack| stack.last().copied())
    }

    /// How many entries the window's stack holds.
    pub fn depth(&self, hwnd: isize) -> usize {
        self.stacks.get(&hwnd).map_or(0, Vec::len)
    }

    /// Drops every stack for one window (e.g. after the window closed).
    pub fn clear(&mut self, hwnd: isize) {
        self.stacks.remove(&hwnd);
    }

    /// How many windows hold a stack.
    pub fn window_count(&self) -> usize {
        self.stacks.len()
    }
}

/// Remembers the rect a HWND had before fullscreen, per HWND.
#[derive(Clone, Debug, Default)]
pub struct FullscreenTracker {
    saved: HashMap<isize, WindowRect>,
}

impl FullscreenTracker {
    /// Empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `hwnd` is currently fullscreen-tracked.
    pub fn is_fullscreen(&self, hwnd: isize) -> bool {
        self.saved.contains_key(&hwnd)
    }

    /// Toggles fullscreen for `hwnd`: when notFullscreen, remembers
    /// `current` and returns `fullscreen`; when fullscreen, forgets and
    /// returns the remembered rect.
    pub fn toggle(
        &mut self,
        hwnd: isize,
        current: WindowRect,
        fullscreen: WindowRect,
    ) -> WindowRect {
        if let Some(previous) = self.saved.remove(&hwnd) {
            previous
        } else {
            self.saved.insert(hwnd, current);
            fullscreen
        }
    }

    /// The rect fullscreen covered, if tracked.
    pub fn saved_rect(&self, hwnd: isize) -> Option<WindowRect> {
        self.saved.get(&hwnd).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_stack_pops_in_reverse_order_per_window() {
        let mut stack = RestoreStack::new();
        let a = WindowRect::new(0, 0, 800, 600);
        let b = WindowRect::new(0, 0, 960, 1040);
        let c = WindowRect::new(960, 0, 960, 1040);
        stack.push(1, a);
        stack.push(1, b);
        stack.push(1, c);
        stack.push(2, a);
        assert_eq!(stack.depth(1), 3);
        assert_eq!(stack.peek(1), Some(c));
        assert_eq!(stack.pop(1), Some(c));
        assert_eq!(stack.pop(1), Some(b));
        assert_eq!(stack.peek(1), Some(a));
        assert_eq!(stack.pop(1), Some(a));
        assert_eq!(stack.pop(1), None);
        assert_eq!(stack.pop(99), None);
        // Window 2 is untouched by window 1's pops.
        assert_eq!(stack.depth(2), 1);
        // Invalid entries never land.
        stack.push(0, a);
        stack.push(1, WindowRect::new(0, 0, 0, 0));
        assert_eq!(stack.depth(0), 0);
        assert_eq!(stack.depth(1), 0);
        stack.clear(2);
        assert_eq!(stack.depth(2), 0);
    }

    #[test]
    fn fullscreen_toggle_round_trips() {
        let mut tracker = FullscreenTracker::new();
        let current = WindowRect::new(100, 100, 800, 600);
        let full = WindowRect::new(0, 0, 1920, 1080);
        assert!(!tracker.is_fullscreen(7));
        let entered = tracker.toggle(7, current, full);
        assert_eq!(entered, full);
        assert!(tracker.is_fullscreen(7));
        assert_eq!(tracker.saved_rect(7), Some(current));
        let left = tracker.toggle(7, full, full);
        assert_eq!(left, current, "toggling twice restores the exact rect");
        assert!(!tracker.is_fullscreen(7));
    }
}
