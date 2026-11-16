//! SRCH-10 — Action Panel (`Ctrl+K`): contextual [`ActionItem`] trees.
//!
//! Raycast parity (`docs/spec/features/SRCH-10.md`): one panel per
//! selected row, actions filterable by typing, shortcuts on chips,
//! `Enter` (primary) / `Ctrl+Enter` (secondary) /
//! `Ctrl+Shift+Enter` (tertiary), with sub-menus.
//!
//! * [`actions_for_item`] builds the panel for any [`SearchItem`]: the
//!   action set is a pure function of [`ItemKind`] (the item itself only
//!   supplies context strings like the file path). Side-effecting
//!   actions (launch, move to bin, quit) are dry-run in lab like every
//!   other Win32 call — they carry no side effects in this crate.
//! * [`ActionSlot`] is the invoke chord; [`ActionSlot::shortcut_label`]
//!   is the chip text (`Enter` / `Ctrl+Enter` / `Ctrl+Shift+Enter`).
//!   [`ActionItem::shortcut`] overrides the chip per action (e.g.
//!   `Ctrl+C` for copy actions, `Ctrl+F` for favorite toggling, the
//!   SRCH-04 chord) while [`ActionItem::shortcut_label`] resolves the
//!   effective chip for rendering.
//! * Sub-menus are [`ActionItem::submenu`] nodes whose `children` are
//!   more `ActionItem`s; [`find_action`] searches the whole tree.
//! * Filtering reuses the crate's own ranker: [`rank_actions`] maps
//!   actions to [`SearchItem`]s (kind `Command`, keywords as extra
//!   search terms) and calls [`rank`](crate::rank), so the panel
//!   fuzzy-matches with the same tiers, weights and typo budget as root
//!   search. An empty query returns the panel in definition order (the
//!   primary action first, so `Enter` works before typing anything).
//!
//! The coordinator renders the panel (GPUI overlay in `LauncherView`)
//! from [`actions_for_item`] + [`rank_actions`] and dispatching on the
//! returned ids; nothing UI-shaped lives here. No wall-clock reads.

use crate::item::{ItemKind, SearchItem};
use crate::rank::rank;
use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};

/// Which chord invokes an action (the panel's three slots).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionSlot {
    /// `Enter` — the default invoke.
    #[default]
    Primary,
    /// `Ctrl+Enter` — the alternate invoke.
    Secondary,
    /// `Ctrl+Shift+Enter` — the destructive / rare invoke.
    Tertiary,
}

impl ActionSlot {
    /// Stable label (`"primary"` / `"secondary"` / `"tertiary"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::Tertiary => "tertiary",
        }
    }

    /// Chip text for the slot (`Enter` / `Ctrl+Enter` /
    /// `Ctrl+Shift+Enter`), drawn on every action row without an
    /// override.
    pub fn shortcut_label(self) -> &'static str {
        match self {
            Self::Primary => "Enter",
            Self::Secondary => "Ctrl+Enter",
            Self::Tertiary => "Ctrl+Shift+Enter",
        }
    }

    /// Sort order within the panel: primary, then secondary, then
    /// tertiary (definition order already follows it; exposed so the
    /// shell can regroup without re-deriving it).
    pub fn sort_order(self) -> u8 {
        match self {
            Self::Primary => 0,
            Self::Secondary => 1,
            Self::Tertiary => 2,
        }
    }
}

impl std::fmt::Display for ActionSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One panel entry: a leaf action or a sub-menu node.
///
/// Leaf actions carry an `id` the shell dispatches on (dry-run in lab);
/// sub-menus carry `children` and are opened with the primary chord,
/// their children then filtered by [`rank_actions`] again. `has_submenu`
/// is derived from `children`, never stored, so it cannot go stale.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionItem {
    /// Stable dispatch id (`open`, `reveal`, `copy-path`, …) unique
    /// within one panel's tree.
    pub id: String,
    /// Display title (`Open`, `Reveal in File Explorer`, …).
    pub title: String,
    /// Short subtitle shown under the title (target hint, context).
    pub subtitle: String,
    /// Invoke chord for this entry.
    pub slot: ActionSlot,
    /// Chip override (`Ctrl+C`, `Ctrl+F`), or `None` for the slot's
    /// default label.
    pub shortcut: Option<String>,
    /// Extra search terms feeding [`rank_actions`] filters.
    pub keywords: Vec<String>,
    /// Sub-menu children (empty for leaf actions).
    pub children: Vec<ActionItem>,
}

impl ActionItem {
    /// A leaf action in `slot` with no subtitle/keywords/chip override.
    pub fn new(id: impl Into<String>, title: impl Into<String>, slot: ActionSlot) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            slot,
            shortcut: None,
            keywords: Vec::new(),
            children: Vec::new(),
        }
    }

    /// Builder: subtitle (short label under the title).
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Builder: shortcut chip override (replaces the slot's label).
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Builder: extra search keywords for panel filtering.
    pub fn keywords(mut self, keywords: impl IntoIterator<Item = String>) -> Self {
        self.keywords.extend(keywords);
        self
    }

    /// Builder: sub-menu children (makes this node a sub-menu).
    pub fn children(mut self, children: Vec<ActionItem>) -> Self {
        self.children = children;
        self
    }

    /// Whether this entry opens a sub-menu.
    pub fn is_submenu(&self) -> bool {
        !self.children.is_empty()
    }

    /// Whether this entry is the primary (`Enter`) action.
    pub fn is_primary(&self) -> bool {
        self.slot == ActionSlot::Primary
    }

    /// Effective chip text: the override when set, else the slot's
    /// default (`Enter` / `Ctrl+Enter` / `Ctrl+Shift+Enter`).
    pub fn shortcut_label(&self) -> String {
        self.shortcut
            .clone()
            .unwrap_or_else(|| self.slot.shortcut_label().to_owned())
    }
}

/// One filtered action with its full score (debug-overlay data).
#[derive(Clone, Debug, PartialEq)]
pub struct RankedAction {
    /// The action (cloned so filters never borrow the panel).
    pub action: ActionItem,
    /// Why it matched (same breakdown root search reports).
    pub breakdown: ScoreBreakdown,
}

impl RankedAction {
    /// Display title.
    pub fn title(&self) -> &str {
        &self.action.title
    }

    /// Dispatch id.
    pub fn id(&self) -> &str {
        &self.action.id
    }
}

/// Leaf action shorthand for the panel tables below.
fn leaf(
    id: &str,
    title: &str,
    slot: ActionSlot,
    subtitle: impl Into<String>,
    keywords: &[&str],
) -> ActionItem {
    ActionItem::new(id, title, slot)
        .subtitle(subtitle)
        .keywords(keywords.iter().map(|keyword| (*keyword).to_owned()))
}

/// The "toggle favorite" leaf every kind offers (`Ctrl+F`, the SRCH-04
/// chord — one shared id so the shell has one favorite toggle to wire).
fn toggle_favorite() -> ActionItem {
    leaf(
        "toggle-favorite",
        "Toggle Favorite",
        ActionSlot::Secondary,
        "Pin or unpin this item (Ctrl+F)",
        &["favorite", "pin", "star", "toggle favorite"],
    )
    .shortcut("Ctrl+F")
}

/// The "copy" sub-menu every non-file kind offers (`Ctrl+C` chip).
fn copy_submenu(title: &str, children: Vec<ActionItem>) -> ActionItem {
    ActionItem::new("copy", title, ActionSlot::Secondary)
        .subtitle("Copy a text representation")
        .keywords(["copy".to_owned(), "clipboard".to_owned()])
        .children(children)
}

/// The contextual panel for `item`, by [`ItemKind`], primary first.
///
/// Definition order is the display order for an empty filter: the
/// primary (`Enter`) action always leads, secondaries follow. Sub-menu
/// children are full [`ActionItem`]s (own slots, own chips) so a opened
/// sub-menu filters exactly like the panel itself.
pub fn actions_for_item(item: &SearchItem) -> Vec<ActionItem> {
    match item.kind {
        ItemKind::App => vec![
            leaf(
                "open",
                "Open",
                ActionSlot::Primary,
                item.subtitle.clone(),
                &["open", "launch", "run", "start"],
            ),
            leaf(
                "open-new-window",
                "Open in New Window",
                ActionSlot::Secondary,
                "Launch a second window",
                &["new window", "open", "second"],
            ),
            leaf(
                "reveal",
                "Show in File Explorer",
                ActionSlot::Secondary,
                "Reveal the app location",
                &["reveal", "explorer", "location", "show", "folder"],
            ),
            toggle_favorite(),
            leaf(
                "quit",
                "Quit App",
                ActionSlot::Tertiary,
                "Close the running app",
                &["quit", "close", "exit", "stop"],
            ),
            copy_submenu(
                "Copy",
                vec![
                    leaf(
                        "copy-name",
                        "Copy Name",
                        ActionSlot::Secondary,
                        item.title.clone(),
                        &["copy", "name", "clipboard"],
                    )
                    .shortcut("Ctrl+C"),
                    leaf(
                        "copy-exe",
                        "Copy Exe Name",
                        ActionSlot::Secondary,
                        item.exe.clone().unwrap_or_default(),
                        &["copy", "exe", "executable", "clipboard"],
                    )
                    .shortcut("Ctrl+Shift+C"),
                ],
            ),
        ],
        ItemKind::Command => vec![
            leaf(
                "run",
                "Run",
                ActionSlot::Primary,
                item.subtitle.clone(),
                &["run", "execute", "do"],
            ),
            toggle_favorite(),
            leaf(
                "copy-name",
                "Copy Command Name",
                ActionSlot::Secondary,
                item.title.clone(),
                &["copy", "name", "clipboard"],
            )
            .shortcut("Ctrl+C"),
            leaf(
                "edit-command",
                "Edit Command",
                ActionSlot::Tertiary,
                "Open the command definition",
                &["edit", "modify", "change", "settings"],
            ),
            copy_submenu(
                "Copy",
                vec![
                    leaf(
                        "copy-id",
                        "Copy Command ID",
                        ActionSlot::Secondary,
                        item.id.clone(),
                        &["copy", "id", "clipboard"],
                    )
                    .shortcut("Ctrl+C"),
                    leaf(
                        "copy-subtitle",
                        "Copy Details",
                        ActionSlot::Secondary,
                        item.subtitle.clone(),
                        &["copy", "details", "description", "clipboard"],
                    )
                    .shortcut("Ctrl+Shift+C"),
                ],
            ),
        ],
        ItemKind::Setting => vec![
            leaf(
                "open-setting",
                "Open Setting",
                ActionSlot::Primary,
                item.subtitle.clone(),
                &["open", "setting", "settings", "page"],
            ),
            toggle_favorite(),
            leaf(
                "copy-title",
                "Copy Page Title",
                ActionSlot::Secondary,
                item.title.clone(),
                &["copy", "title", "name", "clipboard"],
            )
            .shortcut("Ctrl+C"),
            leaf(
                "reset-setting",
                "Reset to Defaults",
                ActionSlot::Tertiary,
                "Restore this page's defaults",
                &["reset", "defaults", "restore"],
            ),
            copy_submenu(
                "Copy",
                vec![
                    leaf(
                        "copy-deep-link",
                        "Copy Deep Link",
                        ActionSlot::Secondary,
                        format!("zug://setting/{}", item.id),
                        &["copy", "link", "url", "clipboard"],
                    )
                    .shortcut("Ctrl+C"),
                    leaf(
                        "copy-id",
                        "Copy Setting ID",
                        ActionSlot::Secondary,
                        item.id.clone(),
                        &["copy", "id", "clipboard"],
                    )
                    .shortcut("Ctrl+Shift+C"),
                ],
            ),
        ],
        ItemKind::File => vec![
            leaf(
                "open",
                "Open",
                ActionSlot::Primary,
                item.title.clone(),
                &["open", "launch", "edit"],
            ),
            leaf(
                "reveal",
                "Reveal in File Explorer",
                ActionSlot::Secondary,
                "Show the file in its folder",
                &["reveal", "explorer", "location", "show", "folder"],
            ),
            leaf(
                "copy-path",
                "Copy Path",
                ActionSlot::Secondary,
                item.path.clone().unwrap_or_default(),
                &["copy", "path", "clipboard"],
            )
            .shortcut("Ctrl+C"),
            toggle_favorite(),
            leaf(
                "move-to-bin",
                "Move to Recycle Bin",
                ActionSlot::Tertiary,
                "Delete the file (dry-run in lab)",
                &["delete", "trash", "bin", "remove", "recycle"],
            ),
            ActionItem::new("open-with", "Open With…", ActionSlot::Secondary)
                .subtitle("Choose an application")
                .keywords([
                    "open with".to_owned(),
                    "app".to_owned(),
                    "editor".to_owned(),
                ])
                .children(vec![
                    leaf(
                        "open-with-notepad",
                        "Open with Notepad",
                        ActionSlot::Secondary,
                        "Text editor",
                        &["notepad", "text", "edit"],
                    ),
                    leaf(
                        "open-with-vscode",
                        "Open with Visual Studio Code",
                        ActionSlot::Secondary,
                        "Code editor",
                        &["code", "editor", "vscode"],
                    ),
                ]),
        ],
        ItemKind::Folder => vec![
            leaf(
                "open",
                "Open",
                ActionSlot::Primary,
                item.title.clone(),
                &["open", "browse", "folder"],
            ),
            leaf(
                "reveal",
                "Reveal in File Explorer",
                ActionSlot::Secondary,
                "Show the folder in its parent",
                &["reveal", "explorer", "location", "show", "folder"],
            ),
            leaf(
                "copy-path",
                "Copy Path",
                ActionSlot::Secondary,
                item.path.clone().unwrap_or_default(),
                &["copy", "path", "clipboard"],
            )
            .shortcut("Ctrl+C"),
            toggle_favorite(),
            leaf(
                "rename",
                "Rename",
                ActionSlot::Tertiary,
                "Rename the folder",
                &["rename", "move", "change name"],
            ),
            ActionItem::new("open-with", "Open With…", ActionSlot::Secondary)
                .subtitle("Choose an application")
                .keywords([
                    "open with".to_owned(),
                    "app".to_owned(),
                    "terminal".to_owned(),
                ])
                .children(vec![
                    leaf(
                        "open-with-explorer",
                        "Open with File Explorer",
                        ActionSlot::Secondary,
                        "File manager",
                        &["explorer", "files", "browse"],
                    ),
                    leaf(
                        "open-with-terminal",
                        "Open with Windows Terminal",
                        ActionSlot::Secondary,
                        "Shell in this folder",
                        &["terminal", "shell", "powershell", "cmd"],
                    ),
                ]),
        ],
        ItemKind::Calculator => vec![
            leaf(
                "copy-result",
                "Copy Result",
                ActionSlot::Primary,
                item.title.clone(),
                &["copy", "result", "clipboard"],
            )
            .shortcut("Ctrl+C"),
            leaf(
                "copy-expression",
                "Copy Expression",
                ActionSlot::Secondary,
                "Copy the typed expression",
                &["copy", "expression", "clipboard"],
            ),
            leaf(
                "open-calculator",
                "Open Calculator",
                ActionSlot::Tertiary,
                "Launch the Calculator app",
                &["calculator", "app", "open"],
            ),
            ActionItem::new("convert", "Convert To…", ActionSlot::Secondary)
                .subtitle("Copy the result in another currency")
                .keywords(["convert".to_owned(), "currency".to_owned()])
                .children(vec![
                    leaf(
                        "convert-usd",
                        "US Dollars",
                        ActionSlot::Secondary,
                        "USD",
                        &["usd", "dollars", "currency"],
                    ),
                    leaf(
                        "convert-eur",
                        "Euros",
                        ActionSlot::Secondary,
                        "EUR",
                        &["eur", "euros", "currency"],
                    ),
                    leaf(
                        "convert-gbp",
                        "Pounds",
                        ActionSlot::Secondary,
                        "GBP",
                        &["gbp", "pounds", "currency"],
                    ),
                ]),
        ],
    }
}

/// Filters `actions` (one panel level) by `query` through [`rank`].
///
/// Empty/blank queries return every action in definition order (so the
/// primary action is always first). Non-empty queries fuzzy-rank with
/// the root searcher — same tiers (exact title/alias), field weights
/// and typo budget — so typing in the panel feels like typing in the
/// launcher. Call with `&action.children` to filter an opened sub-menu.
pub fn rank_actions(actions: &[ActionItem], query: &str) -> Vec<RankedAction> {
    if query.trim().is_empty() {
        return actions
            .iter()
            .cloned()
            .map(|action| RankedAction {
                action,
                breakdown: empty_breakdown(),
            })
            .collect();
    }
    let items: Vec<SearchItem> = actions.iter().map(action_as_item).collect();
    rank(query, &items)
        .into_iter()
        .filter_map(|scored| {
            // The ranker clones items, so the full node (slot, chip,
            // children) is re-looked-up from the panel by id.
            find_action(actions, &scored.item.id).map(|action| RankedAction {
                action: action.clone(),
                breakdown: scored.breakdown,
            })
        })
        .collect()
}

/// Breakdown for the unfiltered (definition-order) panel rows.
fn empty_breakdown() -> ScoreBreakdown {
    ScoreBreakdown {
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

/// Maps an action onto a rankable item: title + subtitle fields, the
/// action keywords as match keywords, and the id as an alias so an exact
/// id query ("copy-path") also lands (Tier 0). Kind is `Command`, so
/// the type prior is the command prior for every panel row.
fn action_as_item(action: &ActionItem) -> SearchItem {
    SearchItem::new(action.id.clone(), action.title.clone(), ItemKind::Command)
        .subtitle(action.subtitle.clone())
        .keywords(action.keywords.clone())
        .aliases([action.id.clone()])
}

/// The panel's primary (`Enter`) action: the first node in `slot`
/// order among the top level, or `None` for an empty panel.
///
/// `rank_actions` with an empty query returns definition order with the
/// primary first; this is the direct helper for the same guarantee.
pub fn primary_action(actions: &[ActionItem]) -> Option<&ActionItem> {
    actions.iter().find(|action| action.is_primary())
}

/// Finds an action by id anywhere in the tree (top level first,
/// then sub-menu children, depth-first).
pub fn find_action<'a>(actions: &'a [ActionItem], id: &str) -> Option<&'a ActionItem> {
    for action in actions {
        if action.id == id {
            return Some(action);
        }
        if let Some(found) = find_action(&action.children, id) {
            return Some(found);
        }
    }
    None
}

/// Collects every id in the tree (depth-first, definition order).
/// Used to prove one panel never dispatches the same id twice.
pub fn all_action_ids(actions: &[ActionItem]) -> Vec<&str> {
    let mut ids = Vec::new();
    for action in actions {
        ids.push(action.id.as_str());
        ids.extend(all_action_ids(&action.children));
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::Sensitivity as TestSensitivity;

    fn app() -> SearchItem {
        SearchItem::new("arc", "Arc", ItemKind::App)
            .subtitle("Browser")
            .exe("arc.exe")
            .frecency(0.8)
    }

    fn file() -> SearchItem {
        SearchItem::new(r"C:\docs\invoice.pdf", "invoice.pdf", ItemKind::File)
            .path(r"C:\docs\invoice.pdf")
    }

    fn folder() -> SearchItem {
        SearchItem::new(r"C:\docs", "docs", ItemKind::Folder).path(r"C:\docs")
    }

    #[test]
    fn slots_carry_the_raycast_chords_and_chips() {
        assert_eq!(ActionSlot::Primary.shortcut_label(), "Enter");
        assert_eq!(ActionSlot::Secondary.shortcut_label(), "Ctrl+Enter");
        assert_eq!(ActionSlot::Tertiary.shortcut_label(), "Ctrl+Shift+Enter");
        assert_eq!(ActionSlot::Primary.as_str(), "primary");
        assert_eq!(ActionSlot::Primary.to_string(), "primary");
        assert_eq!(ActionSlot::Secondary.sort_order(), 1);
        assert_eq!(ActionSlot::Tertiary.sort_order(), 2);
        let action = ActionItem::new("x", "X", ActionSlot::Secondary);
        assert_eq!(action.shortcut_label(), "Ctrl+Enter");
        let chipped = action.clone().shortcut("Ctrl+C");
        assert_eq!(chipped.shortcut_label(), "Ctrl+C", "override wins");
        assert!(!action.is_submenu());
        assert!(ActionItem::new("s", "Sub", ActionSlot::Secondary)
            .children(vec![ActionItem::new("c", "Child", ActionSlot::Primary)])
            .is_submenu());
    }

    /// Every panel: unique ids, a primary first, one secondary and one
    /// tertiary at the top level, and ≥1 sub-menu with children.
    #[test]
    fn every_panel_is_complete_and_unique() {
        let items = [
            app(),
            SearchItem::new("toggle-hdr", "Toggle HDR", ItemKind::Command),
            SearchItem::new("hdr-settings", "HDR Settings", ItemKind::Setting),
            file(),
            folder(),
            SearchItem::new("__zug_calculator", "100 usd in eur", ItemKind::Calculator),
        ];
        for item in &items {
            let panel = actions_for_item(item);
            let first = panel.first().expect("panel is non-empty");
            assert!(first.is_primary(), "{}: primary leads", item.kind);
            assert_eq!(first.slot.shortcut_label(), "Enter");
            assert_eq!(primary_action(&panel), Some(first));
            let slots: Vec<ActionSlot> = panel.iter().map(|action| action.slot).collect();
            assert!(
                slots.contains(&ActionSlot::Secondary),
                "{}: has secondary",
                item.kind
            );
            assert!(
                slots.contains(&ActionSlot::Tertiary),
                "{}: has tertiary",
                item.kind
            );
            assert!(
                panel.iter().any(ActionItem::is_submenu),
                "{}: has a sub-menu",
                item.kind
            );
            let ids = all_action_ids(&panel);
            let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
            assert_eq!(
                unique.len(),
                ids.len(),
                "{}: duplicate ids in {ids:?}",
                item.kind
            );
            assert!(!panel.is_empty());
        }
    }

    #[test]
    fn file_panel_contextualizes_paths() {
        let panel = actions_for_item(&file());
        assert!(panel.iter().any(|a| a.id == "reveal"), "file has reveal");
        assert!(
            panel.iter().any(|a| a.id == "copy-path"),
            "file has copy-path"
        );
        assert!(
            panel.iter().any(|a| a.id == "open-with"),
            "file has open-with"
        );
        let copy = find_action(&panel, "copy-path").expect("copy-path exists");
        assert_eq!(copy.subtitle, r"C:\docs\invoice.pdf");
        let notepad = find_action(&panel, "open-with-notepad").expect("nested child found");
        assert_eq!(notepad.title, "Open with Notepad");
        assert!(find_action(&panel, "missing").is_none());
        let fav = find_action(&panel, "toggle-favorite").expect("favorite toggle");
        assert_eq!(fav.shortcut_label(), "Ctrl+F");
    }

    #[test]
    fn empty_query_preserves_definition_order_primary_first() {
        let panel = actions_for_item(&app());
        let ranked = rank_actions(&panel, "");
        assert_eq!(ranked.len(), panel.len());
        assert_eq!(ranked[0].id(), "open");
        assert_eq!(ranked[0].breakdown.match_score, 1.0);
        let ranked_blank = rank_actions(&panel, "   ");
        assert_eq!(ranked_blank.len(), panel.len());
    }

    #[test]
    fn typing_filters_the_panel_with_root_search() {
        let panel = actions_for_item(&app());
        let copied = rank_actions(&panel, "copy");
        // Copy sub-menu + copy children surface; unrelated actions drop.
        assert!(
            copied.iter().any(|a| a.id() == "copy"),
            "copy sub-menu matches"
        );
        assert!(copied[0].breakdown.total > 0.0);
        assert!(
            copied
                .iter()
                .all(|a| a.breakdown.total >= TestSensitivity::Medium.min_score()
                    || a.breakdown.tier < 2),
            "filtered rows clear the Medium minimum"
        );
        let quit = rank_actions(&panel, "quit");
        assert!(quit.iter().any(|a| a.id() == "quit"), "quit matches quit");
        let reveal = rank_actions(&panel, "reveal");
        assert_eq!(reveal[0].id(), "reveal");
        let nothing = rank_actions(&panel, "zzz-no-such-action");
        assert!(nothing.is_empty(), "unknown queries empty the panel");
    }

    #[test]
    fn fuzzy_typo_inside_the_panel() {
        // One typo at length 4-7 (Medium): "opeh" matches " Open".
        let panel = actions_for_item(&app());
        let ranked = rank_actions(&panel, "opeh");
        assert!(ranked.iter().any(|a| a.id() == "open"), "typo matches Open");
    }

    #[test]
    fn submenu_children_filter_like_the_panel() {
        let panel = actions_for_item(&file());
        let open_with = find_action(&panel, "open-with").expect("open-with exists");
        let children = rank_actions(&open_with.children, "notepad");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].id(), "open-with-notepad");
        // Full sub-menu ranking keeps slot chips re-resolvable by id.
        let full = find_action(&panel, "open-with-notepad").expect("full lookup");
        assert_eq!(full.slot, ActionSlot::Secondary);
        assert_eq!(full.shortcut_label(), "Ctrl+Enter");
    }
}
