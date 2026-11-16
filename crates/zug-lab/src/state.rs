//! The launcher state a lab instance exposes to `zugctl` (LAB-02).
//!
//! [`LabAppState`] is the mutable model behind the automation pipe: the query,
//! whether the launcher window is open, where the selection is, which section
//! and rows are visible, toasts, and every key/action it has seen. Both the
//! pipe server ([`crate::rpc`]) and a future GPUI view read and update the
//! same [`LabAppState`], so what `zugctl state --json` reports is what the
//! user would see.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// Why a row matched a query and how the list is ordered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScoreBreakdown {
    /// `0.6 * match_score + 0.4 * frecency`, in `0..=1`.
    pub total: f64,
    /// How well the query matches the row title: `1.0` means every query
    /// character matched as a subsequence, lower means a partial match.
    pub match_score: f64,
    /// How often the row is used (fixture).
    pub frecency: f64,
}

/// One command the launcher can offer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// Stable id used by `zugctl action <id>`.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub tag: String,
    pub score: ScoreBreakdown,
}

/// A named group the rows live under.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub id: String,
    pub title: String,
}

/// A transient message shown in the footer area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Toast {
    pub message: String,
}

/// One keyboard or action event the launcher received.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LabEvent {
    /// `"key"` or `"action"`.
    pub kind: String,
    /// The chord (for keys) or action id (for actions).
    pub detail: String,
}

/// Rows + sections one [`SearchEvaluator`] call returns for a query.
///
/// The section-splitting and scoring live in the evaluator (SRCH-01
/// wires `zug-search` here); the lab only stores what it returns. When
/// no evaluator is installed the snapshot keeps the 6-fixture shape
/// above, so lab-02/04/05/08 behaviour is unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchResults {
    /// Section headers in display order.
    pub sections: Vec<Section>,
    /// Rows in display order (flat across the sections).
    pub rows: Vec<Row>,
}

/// Replaces the fixture ranking for a query (see [`SearchResults`]).
///
/// Installed once by the app (`LabAppState::set_search_evaluator`) and
/// shared with the pipe; the evaluator must not call back into the
/// state (the pipe lock is held while it runs).
pub type SearchEvaluator = Arc<dyn Fn(&str) -> SearchResults + Send + Sync>;

/// Everything `zugctl state --json` reports about the launcher.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub visible: bool,
    pub query: String,
    pub selection: usize,
    /// `"launcher"` or `"actions"` (after `ctrl+k`).
    pub view: String,
    pub actions_open: bool,
    pub sections: Vec<Section>,
    pub rows: Vec<Row>,
    pub toasts: Vec<Toast>,
    pub events: Vec<LabEvent>,
    /// Whether the launcher is idle (nothing is loading).
    pub idle: bool,
}

/// A fixture command (the real search UI is SRCH-*, these are stand-ins that
/// give the automation a deterministic list to walk).
struct Fixture {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    tag: &'static str,
    frecency: f64,
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        id: "search-files",
        title: "Search Files",
        subtitle: "Find files by name",
        tag: "files",
        frecency: 0.90,
    },
    Fixture {
        id: "search-apps",
        title: "Search Applications",
        subtitle: "Launch an app",
        tag: "apps",
        frecency: 0.85,
    },
    Fixture {
        id: "toggle-hdr",
        title: "Toggle HDR",
        subtitle: "Switch HDR on/off",
        tag: "display",
        frecency: 0.80,
    },
    Fixture {
        id: "clipboard-history",
        title: "Clipboard History",
        subtitle: "Search copied items",
        tag: "clipboard",
        frecency: 0.70,
    },
    Fixture {
        id: "quick-ai",
        title: "Quick AI",
        subtitle: "Ask AI about selection",
        tag: "ai",
        frecency: 0.60,
    },
    Fixture {
        id: "open-settings",
        title: "Open Settings",
        subtitle: "Zug settings",
        tag: "settings",
        frecency: 0.50,
    },
];

/// Maximum rows kept after ranking.
pub const MAX_ROWS: usize = 6;

/// Shared launcher state (one per lab instance, behind a mutex so the pipe
/// thread and the GPUI thread can both use it).
#[derive(Debug)]
pub struct LabAppState {
    inner: Mutex<InnerState>,
}

struct InnerState {
    visible: bool,
    query: String,
    selection: usize,
    actions_open: bool,
    toasts: Vec<Toast>,
    events: Vec<LabEvent>,
    evaluator: Option<SearchEvaluator>,
    evaluator_generation: u64,
    evaluated_cache: Option<(String, u64, SearchResults)>,
    version: u64,
}

impl std::fmt::Debug for InnerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InnerState")
            .field("visible", &self.visible)
            .field("query", &self.query)
            .field("selection", &self.selection)
            .field("actions_open", &self.actions_open)
            .field("toasts", &self.toasts)
            .field("events", &self.events)
            .field("evaluator_set", &self.evaluator.is_some())
            .field("version", &self.version)
            .finish()
    }
}

impl LabAppState {
    /// A closed launcher with an empty query (the state a fresh lab instance
    /// opens in).
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(InnerState {
                visible: false,
                query: String::new(),
                selection: 0,
                actions_open: false,
                toasts: Vec::new(),
                events: Vec::new(),
                evaluator: None,
                evaluator_generation: 0,
                evaluated_cache: None,
                version: 0,
            }),
        }
    }

    /// Installs the search evaluator that replaces fixture ranking.
    ///
    /// Until one is installed every snapshot is computed from the 6
    /// fixtures exactly as before. Installing clears no query or
    /// selection; the next snapshot (and every mutating call) ranks
    /// through the evaluator. Call before serving the pipe, so no
    /// snapshot can race the swap.
    pub fn set_search_evaluator(&self, evaluator: SearchEvaluator) {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        inner.evaluator = Some(evaluator);
        inner.evaluator_generation += 1;
        inner.evaluated_cache = None;
        inner.version += 1;
    }

    /// Whether an evaluator is installed (fixtures otherwise).
    pub fn has_search_evaluator(&self) -> bool {
        self.inner
            .lock()
            .expect("lab app state mutex poisoned")
            .evaluator
            .is_some()
    }

    /// Monotonic mutation counter (`0` for a fresh state).
    ///
    /// The GPUI view polls this instead of snapshotting on every frame:
    /// it only re-ranks when the counter moves, so idle frames never run
    /// the evaluator.
    pub fn version(&self) -> u64 {
        self.inner
            .lock()
            .expect("lab app state mutex poisoned")
            .version
    }

    /// Current state as `zugctl state --json` reports it.
    pub fn snapshot(&self) -> StateSnapshot {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        snapshot_of(&mut inner)
    }

    /// Shows the launcher. Opening from closed starts a fresh search (empty
    /// query, selection at the top); opening while already open is a no-op.
    pub fn open(&self) -> StateSnapshot {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        if !inner.visible {
            inner.visible = true;
            inner.query.clear();
            inner.evaluated_cache = None;
            inner.selection = 0;
            inner.actions_open = false;
            inner.toasts.push(Toast {
                message: "Zug opened".to_owned(),
            });
            inner.version += 1;
        }
        snapshot_of(&mut inner)
    }

    /// Hides the launcher.
    pub fn close(&self) -> StateSnapshot {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        inner.visible = false;
        inner.actions_open = false;
        inner.version += 1;
        snapshot_of(&mut inner)
    }

    /// Appends `text` to the query (what typing into the search field does).
    pub fn type_text(&self, text: &str) -> Result<StateSnapshot, String> {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        if !inner.visible {
            return Err("launcher is not open".to_owned());
        }
        if text.is_empty() {
            return Err("type text must not be empty".to_owned());
        }
        inner.query.push_str(text);
        inner.selection = 0;
        inner.version += 1;
        Ok(snapshot_of(&mut inner))
    }

    /// Handles one key chord (`ctrl+k`, `down`, `enter`, `esc`, …).
    ///
    /// Every chord is recorded in the event log, then:
    ///
    /// * `esc`/`escape` closes the launcher;
    /// * `enter`/`return` launches the selected row (records an action event
    ///   and a toast);
    /// * `down`/`tab` move the selection down, `up`/`shift+tab` move it up;
    /// * `ctrl+k` toggles the actions overlay;
    /// * `ctrl+1`…`ctrl+9` jump the selection;
    /// * `backspace` deletes the last query character;
    /// * anything else is only recorded.
    pub fn press_key(&self, chord: &str) -> Result<StateSnapshot, String> {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        if !inner.visible {
            return Err("launcher is not open".to_owned());
        }
        let chord = chord.trim();
        if chord.is_empty() {
            return Err("key chord must not be empty".to_owned());
        }
        let normalized = chord.to_ascii_lowercase();
        inner.events.push(LabEvent {
            kind: "key".to_owned(),
            detail: normalized.clone(),
        });

        match normalized.as_str() {
            "esc" | "escape" => {
                inner.visible = false;
                inner.actions_open = false;
            }
            "enter" | "return" => {
                let rows = evaluated_parts(&mut inner).1;
                if let Some(row) = rows.get(inner.selection) {
                    inner.events.push(LabEvent {
                        kind: "action".to_owned(),
                        detail: row.id.clone(),
                    });
                    inner.toasts.push(Toast {
                        message: format!("Launched: {}", row.title),
                    });
                }
            }
            "down" | "j" | "tab" => {
                let count = evaluated_parts(&mut inner).1.len();
                if count > 0 {
                    inner.selection = (inner.selection + 1).min(count - 1);
                }
            }
            "up" | "k" | "shift+tab" => {
                inner.selection = inner.selection.saturating_sub(1);
            }
            "ctrl+k" => {
                inner.actions_open = !inner.actions_open;
                let message = if inner.actions_open {
                    "Actions open"
                } else {
                    "Actions closed"
                };
                inner.toasts.push(Toast {
                    message: message.to_owned(),
                });
            }
            "backspace" => {
                inner.query.pop();
                inner.selection = 0;
            }
            other => {
                if let Some(digit) = other.strip_prefix("ctrl+").and_then(|suffix| {
                    if suffix.len() == 1 {
                        suffix.parse::<usize>().ok()
                    } else {
                        None
                    }
                }) {
                    if (1..=9).contains(&digit) {
                        let count = evaluated_parts(&mut inner).1.len();
                        if digit - 1 < count {
                            inner.selection = digit - 1;
                        }
                    }
                }
            }
        }
        inner.version += 1;
        Ok(snapshot_of(&mut inner))
    }

    /// Moves the selection to `index`.
    pub fn select(&self, index: usize) -> Result<StateSnapshot, String> {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        if !inner.visible {
            return Err("launcher is not open".to_owned());
        }
        let count = evaluated_parts(&mut inner).1.len();
        if index >= count {
            return Err(format!(
                "selection index {index} is out of range ({count} rows)"
            ));
        }
        inner.selection = index;
        inner.version += 1;
        Ok(snapshot_of(&mut inner))
    }

    /// Invokes an action by id (a row id, or any other id as a generic action).
    pub fn invoke_action(&self, id: &str) -> Result<StateSnapshot, String> {
        let mut inner = self.inner.lock().expect("lab app state mutex poisoned");
        if !inner.visible {
            return Err("launcher is not open".to_owned());
        }
        let id = id.trim();
        if id.is_empty() {
            return Err("action id must not be empty".to_owned());
        }
        inner.events.push(LabEvent {
            kind: "action".to_owned(),
            detail: id.to_owned(),
        });
        let title = evaluated_parts(&mut inner)
            .1
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.title.clone());
        inner.toasts.push(Toast {
            message: title.map_or_else(
                || format!("Action {id} invoked"),
                |title| format!("Launched: {title}"),
            ),
        });
        inner.version += 1;
        Ok(snapshot_of(&mut inner))
    }
}

impl Default for LabAppState {
    fn default() -> Self {
        Self::new()
    }
}

fn snapshot_of(inner: &mut InnerState) -> StateSnapshot {
    let (sections, rows) = evaluated_parts(inner);
    StateSnapshot {
        visible: inner.visible,
        query: inner.query.clone(),
        selection: inner.selection,
        view: if inner.actions_open {
            "actions".to_owned()
        } else {
            "launcher".to_owned()
        },
        actions_open: inner.actions_open,
        sections,
        rows,
        toasts: inner.toasts.clone(),
        events: inner.events.clone(),
        idle: true,
    }
}

/// Rows + sections for the current query: the installed evaluator, or
/// the fixture shape (single `Commands` section) when none is set.
///
/// The default branch is byte-identical to the pre-SRCH-01 behaviour:
/// same section, same rows, same scores, same order.
fn evaluated_parts(inner: &mut InnerState) -> (Vec<Section>, Vec<Row>) {
    let valid = inner
        .evaluated_cache
        .as_ref()
        .is_some_and(|(query, generation, _)| {
            *query == inner.query && *generation == inner.evaluator_generation
        });
    if !valid {
        let results = if let Some(evaluator) = &inner.evaluator {
            evaluator(&inner.query)
        } else {
            SearchResults {
                sections: vec![Section {
                    id: "commands".to_owned(),
                    title: "Commands".to_owned(),
                }],
                rows: compute_rows(&inner.query),
            }
        };
        inner.evaluated_cache = Some((inner.query.clone(), inner.evaluator_generation, results));
    }
    let results = &inner.evaluated_cache.as_ref().expect("cache populated").2;
    (results.sections.clone(), results.rows.clone())
}

/// Ranked rows for `query`: fixtures whose title contains every query
/// character in order (subsequence match), best score first.
fn compute_rows(query: &str) -> Vec<Row> {
    let query = query.trim();
    let mut rows: Vec<Row> = Vec::new();
    for fixture in FIXTURES.iter().take(MAX_ROWS) {
        let match_score = subsequence_score(query, &fixture.title.to_ascii_lowercase());
        if !query.is_empty() && match_score < 1.0 {
            continue;
        }
        let total = match_score * 0.6 + fixture.frecency * 0.4;
        rows.push(Row {
            id: fixture.id.to_owned(),
            title: fixture.title.to_owned(),
            subtitle: fixture.subtitle.to_owned(),
            tag: fixture.tag.to_owned(),
            score: ScoreBreakdown {
                total,
                match_score,
                frecency: fixture.frecency,
            },
        });
    }
    rows.sort_by(|a, b| {
        b.score
            .total
            .partial_cmp(&a.score.total)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.title.cmp(&b.title))
    });
    rows
}

/// `1.0` when every character of `query` appears in `title` in order, else the
/// fraction that matched.
fn subsequence_score(query: &str, title: &str) -> f64 {
    if query.is_empty() {
        return 1.0;
    }
    let mut matched = 0_usize;
    let mut query_chars = query.chars();
    let mut next = query_chars.next();
    for title_char in title.chars() {
        if Some(title_char) == next {
            matched += 1;
            next = query_chars.next();
            if next.is_none() {
                let total = query.chars().count();
                return if matched == total { 1.0 } else { 0.0 };
            }
        }
    }
    matched as f64 / query.chars().count() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_state() -> LabAppState {
        let state = LabAppState::new();
        state.open();
        state
    }

    #[test]
    fn evaluator_cache_tracks_query_replacement_and_open_reset() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let state = LabAppState::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        state.set_search_evaluator(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            SearchResults {
                sections: Vec::new(),
                rows: Vec::new(),
            }
        }));
        state.open();
        state.snapshot();
        state.press_key("down").unwrap();
        state.press_key("enter").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        state.type_text("x").unwrap();
        state.snapshot();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        state.close();
        state.open();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let counter = calls.clone();
        state.set_search_evaluator(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            SearchResults {
                sections: Vec::new(),
                rows: Vec::new(),
            }
        }));
        state.snapshot();
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn fresh_state_is_closed_with_all_fixtures_ranked_by_frecency() {
        let state = LabAppState::new();
        let snapshot = state.snapshot();
        assert!(!snapshot.visible);
        assert_eq!(snapshot.query, "");
        assert_eq!(snapshot.selection, 0);
        assert_eq!(snapshot.view, "launcher");
        assert!(!snapshot.actions_open);
        assert!(snapshot.idle);
        assert_eq!(
            snapshot.rows.first().map(|row| row.id.as_str()),
            Some("search-files"),
            "most frequent fixture should rank first with no query"
        );
        assert_eq!(snapshot.rows.len(), FIXTURES.len());
        assert_eq!(snapshot.sections.len(), 1);
        assert_eq!(snapshot.sections[0].title, "Commands");
        for row in &snapshot.rows {
            assert!(row.score.total > 0.0 && row.score.total <= 1.0, "{row:?}");
            assert_eq!(row.score.match_score, 1.0);
        }
    }

    #[test]
    fn open_resets_the_query_and_close_hides_the_launcher() {
        let state = open_state();
        state.type_text("hdr").expect("type while open");
        let snapshot = state.snapshot();
        assert_eq!(snapshot.query, "hdr");

        let snapshot = state.close();
        assert!(!snapshot.visible);
        assert!(!snapshot.actions_open);

        let snapshot = state.open();
        assert!(snapshot.visible);
        assert_eq!(snapshot.query, "");
        assert_eq!(snapshot.selection, 0);
    }

    #[test]
    fn typing_hdr_ranks_toggle_hdr_first() {
        let state = open_state();
        let snapshot = state.type_text("hdr").expect("type while open");
        assert_eq!(snapshot.query, "hdr");
        assert_eq!(
            snapshot.rows.first().map(|row| row.id.as_str()),
            Some("toggle-hdr"),
            "only Toggle HDR contains h, d, r in order"
        );
        assert_eq!(snapshot.rows[0].title, "Toggle HDR");
        assert!(snapshot.rows[0].score.total > 0.0);
        assert_eq!(snapshot.rows[0].score.match_score, 1.0);
        assert_eq!(snapshot.selection, 0);
    }

    #[test]
    fn typing_appends_and_backspace_removes_one_character() {
        let state = open_state();
        state.type_text("h").expect("type h");
        let snapshot = state.type_text("dr").expect("type dr");
        assert_eq!(snapshot.query, "hdr");
        let snapshot = state.press_key("backspace").expect("backspace");
        assert_eq!(snapshot.query, "hd");
        assert_eq!(snapshot.selection, 0);
    }

    #[test]
    fn navigation_moves_the_selection_and_ctrl_number_jumps() {
        let state = open_state();
        let snapshot = state.press_key("down").expect("down");
        assert_eq!(snapshot.selection, 1);
        let snapshot = state.press_key("down").expect("down again");
        assert_eq!(snapshot.selection, 2);
        let snapshot = state.press_key("up").expect("up");
        assert_eq!(snapshot.selection, 1);
        let snapshot = state.select(3).expect("select 3");
        assert_eq!(snapshot.selection, 3);
        let snapshot = state.press_key("tab").expect("tab");
        assert_eq!(snapshot.selection, 4);
        let snapshot = state.press_key("shift+tab").expect("shift+tab");
        assert_eq!(snapshot.selection, 3);
        let snapshot = state.press_key("ctrl+1").expect("ctrl+1");
        assert_eq!(snapshot.selection, 0);
        // clamps at the bottom
        let snapshot = state.press_key("down").expect("down");
        assert_eq!(snapshot.selection, 1);
        for _ in 0..10 {
            state.press_key("down").expect("clamp at bottom");
        }
        let snapshot = state.snapshot();
        assert_eq!(snapshot.selection, FIXTURES.len() - 1);
        // events record every chord
        assert!(snapshot
            .events
            .iter()
            .any(|event| event.kind == "key" && event.detail == "ctrl+1"));
    }

    #[test]
    fn ctrl_k_toggles_the_actions_view() {
        let state = open_state();
        let snapshot = state.press_key("ctrl+k").expect("ctrl+k");
        assert!(snapshot.actions_open);
        assert_eq!(snapshot.view, "actions");
        let snapshot = state.press_key("ctrl+k").expect("ctrl+k again");
        assert!(!snapshot.actions_open);
        assert_eq!(snapshot.view, "launcher");
    }

    #[test]
    fn enter_launches_the_selected_row_and_esc_closes() {
        let state = open_state();
        state.type_text("hdr").expect("type hdr");
        let snapshot = state.press_key("enter").expect("enter");
        assert!(snapshot.visible);
        assert!(snapshot
            .events
            .iter()
            .any(|event| event.kind == "action" && event.detail == "toggle-hdr"));
        assert!(snapshot
            .toasts
            .iter()
            .any(|toast| toast.message == "Launched: Toggle HDR"));

        let snapshot = state.press_key("esc").expect("esc");
        assert!(!snapshot.visible);
        assert!(
            state.press_key("down").is_err(),
            "closed launcher refuses keys"
        );
    }

    #[test]
    fn commands_require_an_open_launcher() {
        let state = LabAppState::new();
        assert!(state.type_text("hdr").is_err());
        assert!(state.press_key("down").is_err());
        assert!(state.select(0).is_err());
        assert!(state.invoke_action("toggle-hdr").is_err());
    }

    #[test]
    fn select_rejects_out_of_range_indexes() {
        let state = open_state();
        assert!(state.select(FIXTURES.len()).is_err());
        state.type_text("hdr").expect("type hdr");
        assert!(state.select(1).is_err(), "only one row matches hdr");
        let snapshot = state.select(0).expect("row 0 exists");
        assert_eq!(snapshot.selection, 0);
    }

    #[test]
    fn action_records_events_and_toasts_for_known_and_unknown_ids() {
        let state = open_state();
        let snapshot = state.invoke_action("toggle-hdr").expect("known id");
        assert!(snapshot
            .events
            .iter()
            .any(|event| event.kind == "action" && event.detail == "toggle-hdr"));
        assert!(snapshot
            .toasts
            .iter()
            .any(|toast| toast.message == "Launched: Toggle HDR"));

        let snapshot = state.invoke_action("quick-ai").expect("second id");
        assert!(snapshot
            .events
            .iter()
            .any(|event| event.kind == "action" && event.detail == "quick-ai"));

        let snapshot = state
            .invoke_action("mystery")
            .expect("unknown id is a generic action");
        assert!(snapshot
            .toasts
            .iter()
            .any(|toast| toast.message == "Action mystery invoked"));
    }

    #[test]
    fn empty_arguments_are_rejected() {
        let state = open_state();
        assert!(state.type_text("").is_err());
        assert!(state.press_key("  ").is_err());
        assert!(state.invoke_action("  ").is_err());
    }

    #[test]
    fn snapshots_are_isolated_between_calls() {
        let state = open_state();
        let mut first = state.snapshot();
        first.query = "mutated".to_owned();
        first.rows.clear();
        let second = state.snapshot();
        assert_eq!(second.query, "");
        assert_eq!(second.rows.len(), FIXTURES.len());
    }

    #[test]
    fn evaluator_replaces_fixture_ranking_and_bumps_version() {
        let state = LabAppState::new();
        assert!(!state.has_search_evaluator());
        assert_eq!(state.version(), 0);
        state.open();
        assert_eq!(state.version(), 1, "open bumps the version");
        state.set_search_evaluator(Arc::new(|query: &str| SearchResults {
            sections: vec![Section {
                id: "commands".to_owned(),
                title: "Commands".to_owned(),
            }],
            rows: vec![Row {
                id: "arc".to_owned(),
                title: format!("Arc for {query}"),
                subtitle: "Browser".to_owned(),
                tag: "Application".to_owned(),
                score: ScoreBreakdown {
                    total: 0.99,
                    match_score: 1.0,
                    frecency: 1.0,
                },
            }],
        }));
        assert!(state.has_search_evaluator());
        let snapshot = state.type_text("a").expect("type with evaluator");
        assert_eq!(snapshot.rows.len(), 1);
        assert_eq!(snapshot.rows[0].title, "Arc for a");
        assert_eq!(snapshot.rows[0].tag, "Application");
        assert_eq!(snapshot.sections[0].title, "Commands");
        assert!(state.version() > 1);
        let version_before = state.version();
        state.press_key("down").expect("down clamps to one row");
        assert!(state.version() > version_before);
        assert!(
            state.select(1).is_err(),
            "evaluator row count bounds select"
        );
        let snapshot = state
            .press_key("enter")
            .expect("enter launches evaluated row");
        assert!(snapshot.events.iter().any(|event| event.detail == "arc"));
    }
}
