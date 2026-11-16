//! Layout-dump entry point on the app side (LAB-04).
//!
//! The dump contract lives in [`zug_lab::layout`]: a [`LayoutNode`] tree
//! over the pipe, checked by `xtask ui-lint`. This module is the thin
//! app-side door to that contract so the future GPUI views (SRCH-*) have a
//! stable place to replace the synthetic [`build_layout`] projection with
//! the real view tree, without changing the wire format or the lint rules.
//!
//! SRCH-01 keeps the delegation on purpose: the dump projects the live
//! snapshot (rows, selection, sections) through the same builder the
//! pipe serves, so `zugctl layout` and the rendered GPUI shell report
//! the same rows in the same order. Multi-section snapshots surface
//! their first header plus every row; per-section headers beyond the
//! first are rendered by the view but only projected for the first
//! group (see the SRCH-01 Notes follow-up). The headless tests below
//! pin the projection to the token window geometry so a token change
//! cannot silently desync the two.

pub use zug_lab::layout::{build_layout, Bounds, Font, LayoutNode};

use zug_lab::StateSnapshot;

/// Layout tree for `state`, as `zugctl layout --json` prints it.
///
/// Delegates to the canonical lab builder so the pipe dump and the app
/// dump cannot drift; the live GPUI view renders the same snapshot
/// (see `crate::LauncherView`).
pub fn layout_for(state: &StateSnapshot) -> LayoutNode {
    build_layout(state)
}

/// Whether `tree` contains a node with this exact text (layout test aid).
pub fn tree_has_text(tree: &LayoutNode, text: &str) -> bool {
    if tree.text.as_deref() == Some(text) {
        return true;
    }
    tree.children.iter().any(|child| tree_has_text(child, text))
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
    fn unified_search_layout_carries_ranked_rows() {
        let state = zug_lab::LabAppState::new();
        state.set_search_evaluator(crate::search::evaluator());
        state.open();
        let snapshot = state.type_text("hdr").expect("type hdr");
        assert_eq!(
            snapshot.rows.first().map(|row| row.title.as_str()),
            Some("Toggle HDR")
        );
        let tree = layout_for(&snapshot);
        assert!(tree_has_text(&tree, "hdr"));
        assert!(tree_has_text(&tree, "Toggle HDR"));
        assert!(tree_has_text(&tree, "Commands"));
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
