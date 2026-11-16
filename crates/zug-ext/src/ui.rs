//! Declarative UI primitives (EXT-03).
//!
//! A pure, UI-free description of every Raycast-style surface an
//! extension can return: `List` (sections, accessories, detail),
//! `SearchList` (inline results), `Grid`, `Detail` (markdown +
//! metadata), `Form` (fields + validation), `ActionPanel`,
//! `MenuBarExtra` (Windows tray model), `Table`, `Chart`
//! (sparkline/bar) and `KanbanLite`. The host (GPUI in `zug-ui`)
//! renders the [`ExtensionView`] tree with design tokens; nothing in
//! this module hard-codes a colour or size.
//!
//! Every view round-trips through JSON ([`ExtensionView::to_json`] /
//! [`ExtensionView::from_json`]), which is also the wire format an
//! inline result provider streams into root search.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Kind of row accessory (right-aligned chip on a list row).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessoryKind {
    /// Plain text chip.
    #[default]
    Text,
    /// `Copy` hint (copies the value).
    Copy,
    /// `Paste` hint (pastes the value).
    Paste,
    /// Icon chip (glyph name in `value`).
    Icon,
}

/// A right-aligned chip on a list row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Accessory {
    /// Chip label (`↵`, `Copy`, value text).
    pub label: String,
    /// Chip kind.
    pub kind: AccessoryKind,
    /// Value behind the chip (copy/paste target, icon glyph).
    pub value: String,
}

impl Accessory {
    /// Plain-text accessory.
    pub fn text(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind: AccessoryKind::Text,
            value: String::new(),
        }
    }

    /// Copyable accessory (value is the copy target).
    pub fn copy(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind: AccessoryKind::Copy,
            value: value.into(),
        }
    }

    /// Icon accessory (value is the glyph name).
    pub fn icon(label: impl Into<String>, glyph: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind: AccessoryKind::Icon,
            value: glyph.into(),
        }
    }
}

/// One actionable entry (`Actions Ctrl+K` panel or row action).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UiAction {
    /// Verb + Object title (`Open in Browser`).
    pub title: String,
    /// Shortcut label (`⌘O`, `Ctrl+K`).
    pub shortcut: String,
    /// Whether this is the default (`↵`) action.
    pub is_default: bool,
}

impl UiAction {
    /// Builds an action.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            shortcut: String::new(),
            is_default: false,
        }
    }

    /// Builder: shortcut label.
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = shortcut.into();
        self
    }

    /// Builder: marks the default action.
    pub fn default_action(mut self) -> Self {
        self.is_default = true;
        self
    }
}

/// One row in a [`ListView`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListItem {
    /// Row title (14 pt medium in the host render).
    pub title: String,
    /// Subtitle under the title.
    pub subtitle: String,
    /// Right-aligned chips.
    pub accessories: Vec<Accessory>,
    /// Extra fuzzy match terms.
    pub keywords: Vec<String>,
    /// Expanded detail text (shown when the row is selected/`→`).
    pub detail: String,
}

impl ListItem {
    /// Builds a row.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    /// Builder: subtitle.
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Builder: appends an accessory.
    pub fn accessory(mut self, accessory: Accessory) -> Self {
        self.accessories.push(accessory);
        self
    }

    /// Builder: match keywords.
    pub fn keywords(mut self, keywords: impl IntoIterator<Item = String>) -> Self {
        self.keywords.extend(keywords);
        self
    }
}

/// A titled group of rows inside a [`ListView`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListSection {
    /// Section header (`Commands`, `Results`).
    pub title: String,
    /// Rows in display order.
    pub items: Vec<ListItem>,
}

impl ListSection {
    /// Builds an empty section.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            items: Vec::new(),
        }
    }

    /// Builder: appends a row.
    pub fn item(mut self, item: ListItem) -> Self {
        self.items.push(item);
        self
    }
}

/// `List` — the default surface: sections of rows with accessories.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListView {
    /// Placeholder shown in the empty search field.
    pub placeholder: String,
    /// Sections in display order.
    pub sections: Vec<ListSection>,
}

impl ListView {
    /// Total number of rows across all sections.
    pub fn row_count(&self) -> usize {
        self.sections
            .iter()
            .map(|section| section.items.len())
            .sum()
    }

    /// All rows in display order.
    pub fn rows(&self) -> impl Iterator<Item = &ListItem> {
        self.sections
            .iter()
            .flat_map(|section| section.items.iter())
    }
}

/// `SearchList` — inline result list used for root-search providers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchListView {
    /// Placeholder (`Search GitHub issues…`).
    pub placeholder: String,
    /// Result sections.
    pub sections: Vec<ListSection>,
    /// Footer hint (`↵ Open`).
    pub footer_hint: String,
}

impl SearchListView {
    /// Total number of result rows.
    pub fn row_count(&self) -> usize {
        self.sections
            .iter()
            .map(|section| section.items.len())
            .sum()
    }
}

/// One tile in a [`GridView`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GridItem {
    /// Tile title.
    pub title: String,
    /// Tile subtitle.
    pub subtitle: String,
    /// Icon glyph name.
    pub icon: String,
    /// Extra fuzzy match terms.
    pub keywords: Vec<String>,
}

/// `Grid` — tiled surface (`Image Picsum` style picker).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridView {
    /// View title.
    pub title: String,
    /// Grid column count (must be non-zero).
    pub columns: u8,
    /// Tiles in display order.
    pub items: Vec<GridItem>,
}

impl GridView {
    /// Number of grid rows needed for `items` (`ceil(items / columns)`).
    pub fn grid_rows(&self) -> usize {
        let columns = usize::from(self.columns.max(1));
        self.items.len().div_ceil(columns)
    }
}

/// One `label → value` pair in [`DetailView::metadata`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DetailMetadata {
    /// Metadata label (`Status`).
    pub label: String,
    /// Metadata value (`Open`).
    pub value: String,
}

/// `Detail` — markdown body + metadata table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DetailView {
    /// Detail title.
    pub title: String,
    /// Markdown body (rendered by the host, not by this crate).
    pub markdown: String,
    /// Metadata rows.
    pub metadata: Vec<DetailMetadata>,
}

/// Field kinds supported by [`FormView`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormFieldKind {
    /// Single-line text.
    #[default]
    Text,
    /// Masked text.
    Password,
    /// On/off checkbox (`true`/`false`).
    Checkbox,
    /// Pick-one dropdown (must be in `options`).
    Dropdown,
}

/// One field in a [`FormView`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FormField {
    /// Stable field id (`repo`, `destructive`).
    pub id: String,
    /// Visible label.
    pub label: String,
    /// Field kind.
    pub kind: FormFieldKind,
    /// Placeholder (`username/repo`).
    pub placeholder: String,
    /// Whether an empty value is an error.
    pub required: bool,
    /// Allowed values for [`FormFieldKind::Dropdown`].
    pub options: Vec<String>,
}

impl FormField {
    /// Builds a text field.
    pub fn text(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind: FormFieldKind::Text,
            placeholder: String::new(),
            required: false,
            options: Vec::new(),
        }
    }

    /// Builder: marks the field required.
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

/// `Form` — ordered fields with validation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FormView {
    /// Form title.
    pub title: String,
    /// Fields in display order.
    pub fields: Vec<FormField>,
    /// Submit button label (`Create`).
    pub submit_title: String,
}

/// Validates `values` (field id → raw string) against `fields`. Returns
/// one message per problem (`field <id>: …`); empty means valid.
/// Unknown ids are rejected; required fields must be non-blank;
/// dropdowns must pick an option; checkboxes must be `true`/`false`.
pub fn validate_form(fields: &[FormField], values: &HashMap<String, String>) -> Vec<String> {
    let mut errors = Vec::new();
    let known: std::collections::HashSet<&str> =
        fields.iter().map(|field| field.id.as_str()).collect();
    for id in values.keys() {
        if !known.contains(id.as_str()) {
            errors.push(format!("unknown field {id:?}"));
        }
    }
    for field in fields {
        let value = values
            .get(&field.id)
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        if field.required && value.is_empty() {
            errors.push(format!("field {:?} is required", field.id));
            continue;
        }
        if value.is_empty() {
            continue;
        }
        match field.kind {
            FormFieldKind::Dropdown => {
                if !field.options.iter().any(|option| option == value) {
                    errors.push(format!(
                        "field {:?} must be one of {}",
                        field.id,
                        field.options.join(", ")
                    ));
                }
            }
            FormFieldKind::Checkbox => {
                if value != "true" && value != "false" {
                    errors.push(format!("field {:?} must be true or false", field.id));
                }
            }
            FormFieldKind::Text | FormFieldKind::Password => {}
        }
    }
    errors
}

/// `ActionPanel` — `Actions Ctrl+K` menu.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionPanel {
    /// Panel title (`Actions`).
    pub title: String,
    /// Offered actions.
    pub actions: Vec<UiAction>,
}

/// `MenuBarExtra` — the tray model (Windows equivalent of the macOS
/// menu-bar extra). The host maps `items` onto the tray context menu.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MenuBarExtra {
    /// Tray title.
    pub title: String,
    /// Tooltip text.
    pub tooltip: String,
    /// Menu entries.
    pub items: Vec<String>,
    /// Id of the `onClick` action.
    pub default_action: String,
}

/// `Table` — plain rows/columns.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableView {
    /// Column headers.
    pub columns: Vec<String>,
    /// Rows (each must have one cell per column).
    pub rows: Vec<Vec<String>>,
}

impl TableView {
    /// Total cell count.
    pub fn cell_count(&self) -> usize {
        self.rows.len() * self.columns.len()
    }

    /// `Ok(())` when every row matches the column count; otherwise the
    /// first offending row index and its width.
    pub fn validate(&self) -> Result<(), String> {
        for (index, row) in self.rows.iter().enumerate() {
            if row.len() != self.columns.len() {
                return Err(format!(
                    "row {index} has {} cells, expected {}",
                    row.len(),
                    self.columns.len()
                ));
            }
        }
        Ok(())
    }
}

/// Chart styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    /// Line sparkline.
    #[default]
    Sparkline,
    /// Bar chart.
    Bar,
}

/// `Chart` — sparkline or bars over series `data`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChartView {
    /// Chart style.
    pub kind: ChartKind,
    /// Chart title.
    pub title: String,
    /// Series values (finite preferred; non-finite render as `0.0`).
    pub data: Vec<f64>,
}

impl ChartView {
    /// Series normalized to `0..=1` for rendering (min→0, max→1; a flat
    /// or empty series renders as the midline `0.5`).
    pub fn normalize(&self) -> Vec<f64> {
        let clean: Vec<f64> = self
            .data
            .iter()
            .map(|value| if value.is_finite() { *value } else { 0.0 })
            .collect();
        if clean.is_empty() {
            return Vec::new();
        }
        let min = clean.iter().fold(f64::INFINITY, |a, b| a.min(*b));
        let max = clean.iter().fold(f64::NEG_INFINITY, |a, b| a.max(*b));
        if (max - min).abs() < f64::EPSILON {
            return vec![0.5; clean.len()];
        }
        clean
            .iter()
            .map(|value| (value - min) / (max - min))
            .collect()
    }

    /// `(min, max)` of the finite values, or `None` when empty.
    pub fn min_max(&self) -> Option<(f64, f64)> {
        let mut values = self.data.iter().copied().filter(|value| value.is_finite());
        let first = values.next()?;
        let mut min = first;
        let mut max = first;
        for value in values {
            min = min.min(value);
            max = max.max(value);
        }
        Some((min, max))
    }
}

/// One column of [`KanbanLite`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KanbanColumn {
    /// Column name (`To Do`).
    pub name: String,
    /// Card titles.
    pub cards: Vec<String>,
}

/// `KanbanLite` — minimal board (columns of card titles).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KanbanLite {
    /// Board title.
    pub title: String,
    /// Columns in display order.
    pub columns: Vec<KanbanColumn>,
}

impl KanbanLite {
    /// Total card count across all columns.
    pub fn card_count(&self) -> usize {
        self.columns.iter().map(|column| column.cards.len()).sum()
    }

    /// Column by name, if present.
    pub fn column(&self, name: &str) -> Option<&KanbanColumn> {
        self.columns.iter().find(|column| column.name == name)
    }
}

/// One inline result streamed into root search.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InlineResult {
    /// Result title.
    pub title: String,
    /// Result subtitle.
    pub subtitle: String,
    /// Fuzzy match keywords.
    pub keywords: Vec<String>,
    /// Ranking prior (`-0.15..=0.10`, same range as `zug-search`).
    pub prior: f32,
}

/// Descriptor + results for an inline result provider.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InlineResultProvider {
    /// Provider id (`gh-prs`).
    pub id: String,
    /// Provider title (`GitHub PRs`).
    pub title: String,
    /// Trigger keywords (`pr`, `pull`).
    pub keywords: Vec<String>,
    /// Default prior for results without their own.
    pub default_prior: f32,
    /// Streamed results.
    pub results: Vec<InlineResult>,
}

/// Every declarative surface an extension can return. Adjacently
/// tagged (`type` + `data`) so the JSON form names the variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ExtensionView {
    /// `List`.
    List(ListView),
    /// Inline/search list.
    SearchList(SearchListView),
    /// `Grid`.
    Grid(GridView),
    /// `Detail`.
    Detail(DetailView),
    /// `Form`.
    Form(FormView),
    /// `ActionPanel`.
    ActionPanel(ActionPanel),
    /// `MenuBarExtra`.
    MenuBarExtra(MenuBarExtra),
    /// `Table`.
    Table(TableView),
    /// `Chart`.
    Chart(ChartView),
    /// `KanbanLite`.
    Kanban(KanbanLite),
}

impl ExtensionView {
    /// Stable variant name (`list`, `grid`, …).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::List(_) => "list",
            Self::SearchList(_) => "search_list",
            Self::Grid(_) => "grid",
            Self::Detail(_) => "detail",
            Self::Form(_) => "form",
            Self::ActionPanel(_) => "action_panel",
            Self::MenuBarExtra(_) => "menubar_extra",
            Self::Table(_) => "table",
            Self::Chart(_) => "chart",
            Self::Kanban(_) => "kanban",
        }
    }

    /// Serializes to JSON.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|err| err.to_string())
    }

    /// Deserializes from JSON (inverse of [`ExtensionView::to_json`]).
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|err| err.to_string())
    }

    /// Cheap structural validity: tables must be rectangular; forms must
    /// have at least one field; grids must declare ≥1 column. Other
    /// views are always valid.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Table(view) => view.validate().is_ok(),
            Self::Form(view) => !view.fields.is_empty(),
            Self::Grid(view) => view.columns >= 1,
            Self::List(_)
            | Self::SearchList(_)
            | Self::Detail(_)
            | Self::ActionPanel(_)
            | Self::MenuBarExtra(_)
            | Self::Chart(_)
            | Self::Kanban(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_list() -> ListView {
        ListView {
            placeholder: "Search…".to_owned(),
            sections: vec![ListSection::new("Commands")
                .item(
                    ListItem::new("Toggle HDR")
                        .subtitle("Command")
                        .accessory(Accessory::text("↵"))
                        .keywords(["hdr".to_owned()]),
                )
                .item(
                    ListItem::new("Arc")
                        .subtitle("Application")
                        .accessory(Accessory::copy("Copy", "arc")),
                )],
        }
    }

    fn sample_form() -> FormView {
        FormView {
            title: "New Issue".to_owned(),
            fields: vec![
                FormField::text("repo", "Repository").required(),
                FormField {
                    id: "priority".to_owned(),
                    label: "Priority".to_owned(),
                    kind: FormFieldKind::Dropdown,
                    placeholder: String::new(),
                    required: true,
                    options: vec!["low".to_owned(), "high".to_owned()],
                },
                FormField {
                    id: "breaking".to_owned(),
                    label: "Breaking change".to_owned(),
                    kind: FormFieldKind::Checkbox,
                    ..FormField::default()
                },
            ],
            submit_title: "Create".to_owned(),
        }
    }

    fn roundtrip(view: ExtensionView) -> ExtensionView {
        let json = view.to_json().expect("serialize");
        let back = ExtensionView::from_json(&json).expect("deserialize");
        assert_eq!(view, back);
        back
    }

    #[test]
    fn list_view_counts_and_iterates_rows() {
        let view = sample_list();
        assert_eq!(view.row_count(), 2);
        let titles: Vec<&str> = view.rows().map(|row| row.title.as_str()).collect();
        assert_eq!(titles, vec!["Toggle HDR", "Arc"]);
    }

    #[test]
    fn every_variant_roundtrips_through_json() {
        let views = vec![
            ExtensionView::List(sample_list()),
            ExtensionView::SearchList(SearchListView {
                placeholder: "Search…".to_owned(),
                sections: vec![ListSection::new("Results").item(ListItem::new("One"))],
                footer_hint: "↵ Open".to_owned(),
            }),
            ExtensionView::Grid(GridView {
                title: "Images".to_owned(),
                columns: 3,
                items: vec![GridItem {
                    title: "a".to_owned(),
                    subtitle: "0".to_owned(),
                    icon: "pic".to_owned(),
                    keywords: vec!["x".to_owned()],
                }],
            }),
            ExtensionView::Detail(DetailView {
                title: "PR 42".to_owned(),
                markdown: "# PR\n\nBody".to_owned(),
                metadata: vec![DetailMetadata {
                    label: "Status".to_owned(),
                    value: "Open".to_owned(),
                }],
            }),
            ExtensionView::Form(sample_form()),
            ExtensionView::ActionPanel(ActionPanel {
                title: "Actions".to_owned(),
                actions: vec![UiAction::new("Open").shortcut("⌘O").default_action()],
            }),
            ExtensionView::MenuBarExtra(MenuBarExtra {
                title: "Zug".to_owned(),
                tooltip: "Zug".to_owned(),
                items: vec!["Quit".to_owned()],
                default_action: "quit".to_owned(),
            }),
            ExtensionView::Table(TableView {
                columns: vec!["Name".to_owned(), "Size".to_owned()],
                rows: vec![vec!["a.txt".to_owned(), "4 KB".to_owned()]],
            }),
            ExtensionView::Chart(ChartView {
                kind: ChartKind::Bar,
                title: "Load".to_owned(),
                data: vec![1.0, 2.0, 3.0],
            }),
            ExtensionView::Kanban(KanbanLite {
                title: "Board".to_owned(),
                columns: vec![KanbanColumn {
                    name: "To Do".to_owned(),
                    cards: vec!["a".to_owned()],
                }],
            }),
        ];
        for view in &views {
            assert!(view.is_valid(), "expected valid: {}", view.kind());
            roundtrip(view.clone());
        }
    }

    #[test]
    fn invalid_json_is_rejected() {
        assert!(ExtensionView::from_json("not json").is_err());
        assert!(ExtensionView::from_json("{\"type\":\"nope\",\"data\":{}}").is_err());
    }

    #[test]
    fn form_validation_accepts_a_complete_submission() {
        let values: HashMap<String, String> = HashMap::from([
            ("repo".to_owned(), "zug/launcher".to_owned()),
            ("priority".to_owned(), "high".to_owned()),
            ("breaking".to_owned(), "false".to_owned()),
        ]);
        assert!(validate_form(&sample_form().fields, &values).is_empty());
    }

    #[test]
    fn form_validation_flags_missing_required() {
        let values: HashMap<String, String> =
            HashMap::from([("priority".to_owned(), "low".to_owned())]);
        let errors = validate_form(&sample_form().fields, &values);
        assert!(
            errors.iter().any(|err| err.contains("repo")),
            "got: {errors:?}"
        );
    }

    #[test]
    fn form_validation_flags_bad_dropdown_and_checkbox_values() {
        let values: HashMap<String, String> = HashMap::from([
            ("repo".to_owned(), "zug/launcher".to_owned()),
            ("priority".to_owned(), "urgent".to_owned()),
            ("breaking".to_owned(), "maybe".to_owned()),
        ]);
        let errors = validate_form(&sample_form().fields, &values);
        assert!(
            errors.iter().any(|err| err.contains("priority")),
            "got: {errors:?}"
        );
        assert!(
            errors.iter().any(|err| err.contains("breaking")),
            "got: {errors:?}"
        );
    }

    #[test]
    fn form_validation_rejects_unknown_fields() {
        let values: HashMap<String, String> = HashMap::from([
            ("repo".to_owned(), "zug/launcher".to_owned()),
            ("priority".to_owned(), "low".to_owned()),
            ("bogus".to_owned(), "x".to_owned()),
        ]);
        let errors = validate_form(&sample_form().fields, &values);
        assert!(
            errors.iter().any(|err| err.contains("bogus")),
            "got: {errors:?}"
        );
    }

    #[test]
    fn chart_normalization_maps_min_to_zero_and_max_to_one() {
        let chart = ChartView {
            kind: ChartKind::Sparkline,
            title: "Up".to_owned(),
            data: vec![10.0, 20.0, 30.0],
        };
        assert_eq!(chart.normalize(), vec![0.0, 0.5, 1.0]);
        assert_eq!(chart.min_max(), Some((10.0, 30.0)));
    }

    #[test]
    fn chart_flat_and_nonfinite_series_use_midline() {
        let flat = ChartView {
            kind: ChartKind::Bar,
            title: "Flat".to_owned(),
            data: vec![7.0, 7.0],
        };
        assert_eq!(flat.normalize(), vec![0.5, 0.5]);

        let mixed = ChartView {
            kind: ChartKind::Bar,
            title: "Mixed".to_owned(),
            data: vec![1.0, f64::NAN, f64::INFINITY, 3.0],
        };
        let normalized = mixed.normalize();
        assert!(
            normalized.iter().all(|value| (0.0..=1.0).contains(value)),
            "got: {normalized:?}"
        );
        assert_eq!(mixed.min_max(), Some((1.0, 3.0)));
    }

    #[test]
    fn table_rejects_ragged_rows() {
        let table = TableView {
            columns: vec!["A".to_owned(), "B".to_owned()],
            rows: vec![vec!["1".to_owned()]],
        };
        assert!(table.validate().is_err());
        assert_eq!(table.cell_count(), 2);
        assert!(!ExtensionView::Table(table).is_valid());
    }

    #[test]
    fn grid_counts_rows_with_ceil_division() {
        let grid = GridView {
            title: "G".to_owned(),
            columns: 3,
            items: vec![GridItem::default(); 7],
        };
        assert_eq!(grid.grid_rows(), 3);
        assert!(ExtensionView::Grid(grid).is_valid());
    }

    #[test]
    fn kanban_counts_cards_and_finds_columns() {
        let board = KanbanLite {
            title: "Board".to_owned(),
            columns: vec![
                KanbanColumn {
                    name: "To Do".to_owned(),
                    cards: vec!["a".to_owned(), "b".to_owned()],
                },
                KanbanColumn {
                    name: "Done".to_owned(),
                    cards: Vec::new(),
                },
            ],
        };
        assert_eq!(board.card_count(), 2);
        assert!(board.column("To Do").is_some());
        assert!(board.column("Nope").is_none());
    }

    #[test]
    fn inline_provider_roundtrips_through_json() {
        let provider = InlineResultProvider {
            id: "gh-prs".to_owned(),
            title: "GitHub PRs".to_owned(),
            keywords: vec!["pr".to_owned(), "pull".to_owned()],
            default_prior: 0.05,
            results: vec![InlineResult {
                title: "Fix launcher".to_owned(),
                subtitle: "zug/launcher#42".to_owned(),
                keywords: vec!["fix".to_owned()],
                prior: -0.05,
            }],
        };
        let json = serde_json::to_string(&provider).expect("serialize");
        let back: InlineResultProvider = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(provider, back);
    }
}
