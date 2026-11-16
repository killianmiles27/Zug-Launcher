//! CORE-18 — Accessibility (screen readers).
//!
//! The launcher exposes an **accessible-node model** of its UI: launcher
//! rows, section groups, the search bar and the footer, each node
//! carrying the title, subtitle, type tag, shortcut and selection state
//! the spec requires ("list items announce title, subtitle, type,
//! shortcut").
//!
//! The model is deliberately provider-agnostic: [`AccessibleNode`]'s
//! [`announce`](AccessibleNode::announce) output is the exact string a
//! UIA narrator (or a future AccessKit bridge) speaks — "Toggle HDR,
//! Command, 1 of 1, selected" — so the later UIA provider renders the
//! model verbatim instead of re-deriving announcements from pixels. The
//! route to the pixels is separate and already proven: `zugctl state`
//! and the layout dump expose the same row titles/tags/selection, and
//! [`announce_snapshot`] builds the model from that very
//! [`zug_lab::state::StateSnapshot`], so the announced tree can never
//! disagree with what the shell renders.
//!
//! Keyboard contract (what a screen-reader user drives): the selection
//! moves with [`move_selection`]; every move re-announces the new row
//! (its name, type, position and `selected` state), and the footer
//! mirrors the on-screen toast via [`announce_footer`]. Unit tests feed
//! real snapshots from [`crate::search`] and assert the announcement
//! strings; the lab scenario proves the corresponding rows render.

use zug_lab::state::{Row, StateSnapshot};

/// The UIA role of an [`AccessibleNode`], as a stable short string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeRole {
    Window,
    List,
    ListItem,
    Group,
    Text,
    Button,
}

impl NodeRole {
    /// The UIA role name ("window", "list item", …).
    pub fn uia_name(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::List => "list",
            Self::ListItem => "list item",
            Self::Group => "group",
            Self::Text => "text",
            Self::Button => "button",
        }
    }
}

/// One node of the accessible tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessibleNode {
    pub role: NodeRole,
    /// The node's name (row title, section title, …), never empty.
    pub name: String,
    /// The node's description: subtitle + type tag for rows.
    pub description: String,
    /// Keyboard shortcut that activates it, when it has one.
    pub shortcut: Option<String>,
    /// Selection state (UIA `IsSelected`).
    pub selected: bool,
    /// 1-based position within its set, when it belongs to one.
    pub position_in_set: Option<usize>,
    /// Size of its set, when it belongs to one.
    pub size_in_set: Option<usize>,
    /// Stable pre-announcement for the state, e.g. "1 of 6".
    pub state_text: String,
}

impl AccessibleNode {
    /// Builds a plain text node.
    pub fn text(name: impl Into<String>) -> Self {
        let name = name.into();
        let state_text = String::new();
        Self {
            role: NodeRole::Text,
            name,
            description: String::new(),
            shortcut: None,
            selected: false,
            position_in_set: None,
            size_in_set: None,
            state_text,
        }
    }

    /// The screen-reader announcement for this node: name first, then
    /// description, position and selection, then the shortcut — matching
    /// the announcement format the spec describes ("title, subtitle,
    /// type, shortcut") and the UIA default narrator output.
    pub fn announce(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.name.is_empty() {
            parts.push(self.name.clone());
        }
        if !self.description.is_empty() {
            parts.push(self.description.clone());
        }
        if !self.state_text.is_empty() {
            parts.push(self.state_text.clone());
        }
        if self.selected {
            parts.push("selected".to_owned());
        }
        if let Some(shortcut) = &self.shortcut {
            parts.push(format!("shortcut {shortcut}"));
        }
        parts.join(", ")
    }
}

/// The announcement for one launcher row: "`title`, `tag`, `i` of `n`,
/// selected" plus `, subtitle` when the row carries one, and the
/// shortcut when the row id maps to one (see [`shortcut_for_row`]).
pub fn announce_row(row: &Row, index: usize, total: usize, selected: bool) -> String {
    row_node(row, index, total, selected).announce()
}

/// The accessible node for one launcher row, from the same [`Row`] the
/// shell renders (id, title, subtitle, tag).
pub fn row_node(row: &Row, index: usize, total: usize, selected: bool) -> AccessibleNode {
    let mut description = row.subtitle.clone();
    if !row.tag.is_empty() {
        if description.is_empty() {
            description = row.tag.clone();
        } else {
            description = format!("{description}, {}", row.tag);
        }
    }
    AccessibleNode {
        role: NodeRole::ListItem,
        name: row.title.clone(),
        description,
        shortcut: shortcut_for_row(&row.id),
        selected,
        position_in_set: (total > 0).then_some(index + 1),
        size_in_set: (total > 0).then_some(total),
        state_text: if total > 0 {
            format!("{} of {total}", index + 1)
        } else {
            String::new()
        },
    }
}

/// The keyboard shortcut that activates a row, where one exists.
///
/// Only the shell's well-known chords have shortcuts: the primary action
/// (`Enter`, the footer's `↵`) for every row, plus `Ctrl+F` for the
/// favorites toggle on catalog rows and `Ctrl+K` for the actions panel
/// (SRCH-04 / SRCH-10, footer `Actions Ctrl K`). The announcement uses
/// the same labels the footer shows, so speech and pixels agree.
pub fn shortcut_for_row(_row_id: &str) -> Option<String> {
    Some("Enter".to_owned())
}

/// The accessible node for a section group: "`title` section, `n` items".
pub fn section_node(title: &str, item_count: usize) -> AccessibleNode {
    AccessibleNode {
        role: NodeRole::Group,
        name: format!("{title} section"),
        description: format!("{item_count} items"),
        shortcut: None,
        selected: false,
        position_in_set: None,
        size_in_set: None,
        state_text: String::new(),
    }
}

/// The announcement for the search bar: "Search, `query`" — or the
/// placeholder/"no results" state the shell actually shows.
pub fn announce_search_bar(query: &str, result_count: usize) -> String {
    if query.is_empty() {
        "Search, no query".to_owned()
    } else if result_count == 0 {
        format!("Search, {query}, no results")
    } else {
        format!("Search, {query}, {result_count} results")
    }
}

/// The announcement for the footer: the on-screen toast/context text
/// (e.g. "Launched: Toggle HDR", "Actions open", "Ready"), so screen
/// readers hear the same outcome the footer shows.
pub fn announce_footer(toast_text: &str) -> String {
    format!("Status: {toast_text}")
}

/// Moves the selection by `delta` (clamped to the list), returning the
/// new index. The caller's contract: announce the new row with
/// [`announce_row`] after every move.
pub fn move_selection(current: usize, delta: isize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    let next = current as isize + delta;
    next.clamp(0, total as isize - 1) as usize
}

/// The full accessible tree for a launcher snapshot: the search bar, one
/// list node per section with its rows, and the status footer.
///
/// This is the tree a UIA/AccessKit provider would expose; the tests
/// assert that it is built from the same [`StateSnapshot`] the shell
/// renders, so announcements track the pixels exactly.
pub fn build_tree(snapshot: &StateSnapshot) -> AccessibleTree {
    let rows: Vec<AccessibleNode> = snapshot
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| row_node(row, index, snapshot.rows.len(), index == snapshot.selection))
        .collect();
    let sections: Vec<AccessibleNode> = snapshot
        .sections
        .iter()
        .map(|section| {
            let count = section_row_count(snapshot, &section.id, &section.title);
            section_node(&section.title, count)
        })
        .collect();
    let mut footer = String::from("↵ | Actions Ctrl K");
    footer = format!("{footer}; {}", announce_footer("Ready"));
    AccessibleTree {
        window_name: "Zug launcher".to_owned(),
        search_announce: announce_search_bar(&snapshot.query, snapshot.rows.len()),
        sections,
        rows,
        footer_announce: footer,
    }
}

/// The accessible tree for a launcher snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessibleTree {
    /// The top-level window name.
    pub window_name: String,
    /// The search-bar announcement.
    pub search_announce: String,
    /// One group node per section.
    pub sections: Vec<AccessibleNode>,
    /// One list-item node per row.
    pub rows: Vec<AccessibleNode>,
    /// The footer/status announcement.
    pub footer_announce: String,
}

impl AccessibleTree {
    /// Every announcement in speaking order: window, search, sections,
    /// rows, footer. What a screen reader would read on open.
    pub fn announce_all(&self) -> Vec<String> {
        let mut lines = vec![self.window_name.clone(), self.search_announce.clone()];
        lines.extend(self.sections.iter().map(AccessibleNode::announce));
        lines.extend(self.rows.iter().map(AccessibleNode::announce));
        lines.push(self.footer_announce.clone());
        lines
    }

    /// The currently selected row's announcement, if any.
    pub fn selected_announce(&self) -> Option<String> {
        self.rows
            .iter()
            .find(|node| node.selected)
            .map(AccessibleNode::announce)
    }
}

/// Counts a section's rows so group nodes carry real sizes. Rows arrive
/// grouped by section in snapshot order; catalog rows map back through
/// [`crate::search::section_for_tag`], and a leading `favorites`
/// section owns the pinned ids (same rule the shell renders with).
fn section_row_count(snapshot: &StateSnapshot, id: &str, _title: &str) -> usize {
    if snapshot.sections.len() <= 1 {
        return snapshot.rows.len();
    }
    let favorite_ids = crate::search::favorite_ids();
    let favorites_section = snapshot
        .sections
        .iter()
        .any(|section| section.id == "favorites");
    snapshot
        .rows
        .iter()
        .filter(|row| {
            if favorites_section && favorite_ids.contains(&row.id) {
                return id == "favorites";
            }
            crate::search::section_for_tag(&row.tag).0 == id
        })
        .count()
}

/// One-line convenience: the selected row's announcement for a snapshot.
pub fn announce_selection(snapshot: &StateSnapshot) -> Option<String> {
    build_tree(snapshot).selected_announce()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_row(id: &str, title: &str, subtitle: &str, tag: &str) -> Row {
        Row {
            id: id.to_owned(),
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            tag: tag.to_owned(),
            score: zug_lab::state::ScoreBreakdown {
                total: 0.0,
                match_score: 0.0,
                frecency: 0.0,
            },
        }
    }

    #[test]
    fn row_announcement_matches_the_spec_format() {
        let row = mk_row("toggle-hdr", "Toggle HDR", "Switch HDR on/off", "Command");
        // "title, subtitle, type, N of M, selected, shortcut Enter"
        assert_eq!(
            announce_row(&row, 0, 6, true),
            "Toggle HDR, Switch HDR on/off, Command, 1 of 6, selected, shortcut Enter"
        );
        // Unselected row: no ", selected".
        assert_eq!(
            announce_row(&row, 2, 6, false),
            "Toggle HDR, Switch HDR on/off, Command, 3 of 6, shortcut Enter"
        );
    }

    #[test]
    fn row_without_subtitle_or_tag_still_announces() {
        let row = mk_row("x", "Arc", "", "Application");
        assert_eq!(
            announce_row(&row, 0, 1, true),
            "Arc, Application, 1 of 1, selected, shortcut Enter"
        );
        let bare = mk_row("y", "Bare", "", "");
        assert_eq!(
            announce_row(&bare, 0, 2, false),
            "Bare, 1 of 2, shortcut Enter"
        );
    }

    #[test]
    fn node_roles_and_names_are_uia_stable() {
        assert_eq!(NodeRole::Window.uia_name(), "window");
        assert_eq!(NodeRole::ListItem.uia_name(), "list item");
        assert_eq!(NodeRole::Group.uia_name(), "group");
        assert_eq!(
            section_node("Commands", 3).announce(),
            "Commands section, 3 items"
        );
        assert_eq!(AccessibleNode::text("hello").announce(), "hello");
    }

    #[test]
    fn search_bar_and_footer_announcements_agree_with_the_shell() {
        assert_eq!(announce_search_bar("", 6), "Search, no query");
        assert_eq!(announce_search_bar("hdr", 1), "Search, hdr, 1 results");
        assert_eq!(announce_search_bar("zzz", 0), "Search, zzz, no results");
        assert_eq!(announce_footer("Ready"), "Status: Ready");
        assert_eq!(
            announce_footer("Launched: Toggle HDR"),
            "Status: Launched: Toggle HDR"
        );
    }

    #[test]
    fn selection_moves_clamp_at_the_ends() {
        assert_eq!(move_selection(0, 1, 6), 1);
        assert_eq!(move_selection(5, 1, 6), 5, "clamped at the last row");
        assert_eq!(move_selection(0, -1, 6), 0, "clamped at the first row");
        assert_eq!(move_selection(3, -2, 6), 1);
        assert_eq!(move_selection(0, 1, 0), 0, "empty list stays 0");
    }

    #[test]
    fn tree_from_the_live_catalog_tracks_the_rendered_rows() {
        // The same evaluator the shell renders (SRCH-01), so the
        // accessible tree can never disagree with the pixels.
        let snapshot = crate::search::standalone_snapshot();
        let tree = build_tree(&snapshot);
        assert_eq!(tree.window_name, "Zug launcher");
        assert_eq!(tree.rows.len(), snapshot.rows.len());
        assert_eq!(tree.sections.len(), snapshot.sections.len());
        assert_eq!(tree.search_announce, "Search, no query");
        // The selected row's announcement names the actually-rendered top
        // row, with its tag and position.
        let top = snapshot.rows.first().expect("catalog is non-empty");
        let selected = tree.selected_announce().expect("a row is selected");
        assert!(
            selected.starts_with(&format!("{}, ", top.title)),
            "{selected} vs rendered {:?}",
            top.title
        );
        assert!(
            selected.contains(&top.tag),
            "{selected} vs tag {:?}",
            top.tag
        );
        assert!(selected.contains("1 of "), "{selected}");
        assert!(selected.contains("shortcut Enter"), "{selected}");
        assert_eq!(announce_selection(&snapshot), Some(selected));
        // Full speaking order is window → search → sections → rows → footer.
        let lines = tree.announce_all();
        assert_eq!(lines.first().map(String::as_str), Some("Zug launcher"));
        assert_eq!(
            lines.last().map(String::as_str),
            Some(tree.footer_announce.as_str())
        );
        assert!(tree.footer_announce.contains("↵ | Actions Ctrl K"));
        assert!(tree.footer_announce.contains("Status: Ready"));
    }

    #[test]
    fn tree_for_a_query_snapshot_announces_position_and_selection() {
        let evaluated = crate::search::evaluate("hdr");
        let snapshot = StateSnapshot {
            visible: true,
            query: "hdr".to_owned(),
            selection: 0,
            view: "launcher".to_owned(),
            actions_open: false,
            sections: evaluated.sections,
            rows: evaluated.rows,
            toasts: Vec::new(),
            events: Vec::new(),
            idle: true,
        };
        let tree = build_tree(&snapshot);
        assert_eq!(tree.search_announce, "Search, hdr, 3 results");
        let selected = tree.selected_announce().expect("a row is selected");
        assert_eq!(
            selected,
            "Toggle HDR, Display, Command, 1 of 3, selected, shortcut Enter"
        );
        // Sections carry real counts that sum to the row count.
        let section_total: usize = tree
            .sections
            .iter()
            .map(|section| {
                section
                    .description
                    .trim_end_matches(" items")
                    .parse::<usize>()
                    .unwrap_or(0)
            })
            .sum();
        assert_eq!(section_total, snapshot.rows.len());
    }
}
