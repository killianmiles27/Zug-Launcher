//! Unified `SubView` descriptor trait for desktop sub-views.
//!
//! Centralises view-transition tags, human titles, and sub-view classification
//! so `LauncherView` no longer duplicates parallel `match` tables across
//! `lib.rs` and `shell/state.rs`.

use crate::desktop_shell::ActiveSubView;

/// Metadata contract implemented by every mountable desktop view.
pub trait SubViewMeta: Copy {
    /// Stable non-zero transition tag used by the 90 ms view cross-fade
    /// (`0` is reserved for root search).
    fn view_tag(self) -> u8;

    /// Human-readable title shown in diagnostics, a11y, and headers.
    fn title(self) -> &'static str;

    /// Whether this view is a nested sub-view (i.e. `Esc` returns to Root).
    fn is_nested(self) -> bool {
        self.view_tag() != 0
    }
}

impl SubViewMeta for ActiveSubView {
    fn view_tag(self) -> u8 {
        match self {
            Self::Root => 0,
            Self::QuickAi => 1,
            Self::ClipboardHistory => 2,
            Self::FileSearch => 3,
            Self::EmojiPicker => 5,
            Self::Notes => 6,
            Self::Snippets => 7,
            Self::Extension => 8,
            Self::AiChat => 9,
            Self::AiCommands => 10,
            Self::Translator => 11,
            Self::Calendar => 12,
            Self::FocusSession => 13,
            Self::Dictation => 14,
            Self::Browser => 15,
            Self::Games => 16,
            Self::Screenshots => 17,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Root => "Zug Launcher",
            Self::QuickAi => "Quick AI",
            Self::ClipboardHistory => "Clipboard History",
            Self::FileSearch => "Search Files",
            Self::EmojiPicker => "Search Emoji & Symbols",
            Self::Notes => "Notes",
            Self::Snippets => "Snippets",
            Self::Extension => "Extension",
            Self::AiChat => "AI Chat",
            Self::AiCommands => "AI Commands",
            Self::Translator => "Translate Text",
            Self::Calendar => "Calendar",
            Self::FocusSession => "Focus Session",
            Self::Dictation => "Dictation",
            Self::Browser => "Search Browser",
            Self::Games => "Games Launcher",
            Self::Screenshots => "Search Screenshots",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const ALL_VIEWS: [ActiveSubView; 17] = [
        ActiveSubView::Root,
        ActiveSubView::QuickAi,
        ActiveSubView::ClipboardHistory,
        ActiveSubView::FileSearch,
        ActiveSubView::EmojiPicker,
        ActiveSubView::Notes,
        ActiveSubView::Snippets,
        ActiveSubView::Extension,
        ActiveSubView::AiChat,
        ActiveSubView::AiCommands,
        ActiveSubView::Translator,
        ActiveSubView::Calendar,
        ActiveSubView::FocusSession,
        ActiveSubView::Dictation,
        ActiveSubView::Browser,
        ActiveSubView::Games,
        ActiveSubView::Screenshots,
    ];

    #[test]
    fn every_subview_has_unique_tag_and_non_empty_title() {
        let mut seen = HashSet::new();
        for view in ALL_VIEWS {
            assert!(
                seen.insert(view.view_tag()),
                "duplicate view_tag {} for {view:?}",
                view.view_tag()
            );
            assert!(!view.title().is_empty(), "empty title for {view:?}");
            // Tag 4 is reserved for Settings overlay in LauncherView.
            assert_ne!(view.view_tag(), 4);
        }
        assert!(!ActiveSubView::Root.is_nested());
        assert!(ActiveSubView::AiChat.is_nested());
        assert!(ActiveSubView::Extension.is_nested());
    }
}
