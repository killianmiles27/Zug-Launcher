//! Sectioned display for ranked results (SRCH-01 root shell).
//!
//! The ranker returns one flat best-first list (tiers, then blended
//! score). The root shell shows that list grouped under a header per
//! [`ItemKind`] (`Applications`, `Commands`, `Windows Settings`, …) with
//! the per-row type tag ([`ItemKind::type_tag`]) on the right.
//!
//! Grouping preserves the flat rank order inside each group and orders
//! groups by first appearance, so the global #1 row always stays on
//! screen first. Callers truncate to the visible row budget first
//! ([`MAX_DISPLAY_ROWS`]) and then group, so grouping can never pull a
//! row the flat ranking had already cut. The lab snapshot keeps the same
//! grouped flat order, so `zugctl state` and the rendered rows agree.

use crate::rank::ScoredItem;

/// Rows shown before grouping (matches the lab snapshot budget of 6, so
/// the layout dump and the rendered list carry the same rows).
pub const MAX_DISPLAY_ROWS: usize = 6;

/// One section: a header plus its rows in rank order.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchSection {
    /// Stable id (see [`ItemKind::section_id`]).
    pub id: String,
    /// Header text (see [`ItemKind::section_title`]).
    pub title: String,
    /// Rows in relative rank order.
    pub rows: Vec<ScoredItem>,
}

impl SearchSection {
    /// Whether this section holds at least one row.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Groups `scored` (already best-first) into sections by
/// [`ItemKind::section_id`], preserving rank order within each section
/// and ordering sections by first appearance.
pub fn group_into_sections(scored: Vec<ScoredItem>) -> Vec<SearchSection> {
    let mut sections: Vec<SearchSection> = Vec::new();
    for item in scored {
        let kind = item.kind();
        let id = kind.section_id();
        let at = sections.iter().position(|section| section.id == id);
        match at {
            Some(index) => sections[index].rows.push(item),
            None => sections.push(SearchSection {
                id: id.to_owned(),
                title: kind.section_title().to_owned(),
                rows: vec![item],
            }),
        }
    }
    sections
}

/// Concatenates sections back to the grouped flat order
/// ([`group_into_sections`] round-trips through this).
pub fn flatten_sections(sections: &[SearchSection]) -> Vec<ScoredItem> {
    sections
        .iter()
        .flat_map(|section| section.rows.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{ItemKind, SearchItem};

    fn scored(id: &str, title: &str, kind: ItemKind) -> ScoredItem {
        use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};
        ScoredItem {
            item: SearchItem::new(id, title, kind),
            breakdown: ScoreBreakdown {
                total: 1.0,
                tier: 2,
                match_score: 0.9,
                field: FieldKind::Title,
                field_weight: 0.9,
                position_bonus: 0.25,
                typo_penalty: 0.0,
                gap_penalty: 0.0,
                length_penalty: 0.0,
                frecency: 0.0,
                query_learning: 0.0,
                type_prior: kind.type_prior(),
                popularity_prior: 0.0,
                vendor_penalty: 0.0,
                sensitivity_min: Sensitivity::Medium.min_score(),
            },
        }
    }

    #[test]
    fn section_and_tag_labels_follow_the_root_shell() {
        assert_eq!(ItemKind::App.type_tag(), "Application");
        assert_eq!(ItemKind::Command.type_tag(), "Command");
        assert_eq!(ItemKind::Setting.type_tag(), "Windows Settings");
        assert_eq!(ItemKind::File.type_tag(), "File");
        assert_eq!(ItemKind::Folder.type_tag(), "Folder");
        assert_eq!(ItemKind::Calculator.type_tag(), "Calculator");
        assert_eq!(ItemKind::App.section_title(), "Applications");
        assert_eq!(ItemKind::Command.section_title(), "Commands");
        assert_eq!(ItemKind::Setting.section_title(), "Windows Settings");
    }

    #[test]
    fn grouping_preserves_top_and_rank_order_within_groups() {
        let flat = vec![
            scored("vscode", "Visual Studio Code", ItemKind::App),
            scored("toggle-hdr", "Toggle HDR", ItemKind::Command),
            scored("arc", "Arc", ItemKind::App),
        ];
        let sections = group_into_sections(flat);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].id, "applications");
        assert_eq!(sections[0].title, "Applications");
        assert_eq!(sections[0].rows.len(), 2);
        assert_eq!(sections[0].rows[0].title(), "Visual Studio Code");
        assert_eq!(sections[0].rows[1].title(), "Arc");
        assert_eq!(sections[1].id, "commands");
        assert_eq!(sections[1].rows[0].title(), "Toggle HDR");
        assert_eq!(MAX_DISPLAY_ROWS, 6);
    }

    #[test]
    fn flatten_round_trips_grouped_order() {
        let flat = vec![
            scored("toggle-hdr", "Toggle HDR", ItemKind::Command),
            scored("hdr-settings", "HDR Settings", ItemKind::Setting),
        ];
        let sections = group_into_sections(flat.clone());
        assert_eq!(flatten_sections(&sections), flat);
        assert!(group_into_sections(vec![]).is_empty());
    }
}
