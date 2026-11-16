//! Layout-dump entry point on the app side (LAB-04).
//!
//! The dump contract lives in [`zug_lab::layout`]: a [`LayoutNode`] tree
//! over the pipe, checked by `xtask ui-lint`. This module is the thin
//! app-side door to that contract so the future GPUI views (SRCH-*) have a
//! stable place to replace the synthetic [`build_layout`] projection with
//! the real view tree, without changing the wire format or the lint rules.
//!
//! Today it simply delegates: [`layout_for`] returns the same tree the
//! pipe serves. The headless test below pins the projection to the token
//! window geometry so a token change cannot silently desync the two.

pub use zug_lab::layout::{build_layout, Bounds, Font, LayoutNode};

use zug_lab::StateSnapshot;

/// Layout tree for `state`, as `zugctl layout --json` prints it.
///
/// Delegates to the canonical lab builder; SRCH-* views will build the
/// tree from the live GPUI view instead, node by node.
pub fn layout_for(state: &StateSnapshot) -> LayoutNode {
    build_layout(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use zug_ui::Tokens;

    use crate::window_options;

    #[test]
    fn app_layout_matches_the_lab_builder() {
        let state = zug_lab::LabAppState::new();
        let snapshot = state.open();
        assert_eq!(layout_for(&snapshot), build_layout(&snapshot));
    }

    #[test]
    fn dump_window_matches_the_gpui_window_geometry() {
        let cx = TestAppContext::single();
        let options = cx.update(|cx| window_options(cx));
        let bounds = options
            .window_bounds
            .expect("bootstrap window has explicit bounds")
            .get_bounds();
        let tokens = Tokens::get();

        let state = zug_lab::LabAppState::new();
        let snapshot = state.open();
        let tree = layout_for(&snapshot);

        assert_eq!(tree.role, "window");
        assert_eq!(f64::from(bounds.size.width), f64::from(tree.bounds.width));
        assert_eq!(f64::from(bounds.size.height), f64::from(tree.bounds.height));
        assert_eq!(tree.bounds.width, tokens.layout.window_width);
        assert_eq!(tree.bounds.height, tokens.layout.window_height);
    }
}
