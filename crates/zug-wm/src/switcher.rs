//! Fuzzy window switcher (WIN-17).
//!
//! Filter (`EnumWindows` survivors: visible, not cloaked, no
//! `WS_EX_TOOLWINDOW`, `owner == NULL`), MRU ordering, fuzzy search
//! over title + app (via `zug-search`, the same ranker the launcher
//! uses) and the per-window actions (focus / minimize / close /
//! fullscreen / minimize-to-tray).
//!
//! Everything here is pure except [`apply_switcher_action`], which
//! gates its Win32 calls the same way the layout executors do
//! ([`crate::win32`]).

use zug_search::{rank_with, ItemKind, RankConfig, ScoredItem, SearchItem, Sensitivity};

use crate::errors::WmError;
use crate::types::{compensate, DesktopWindow, WindowRect};
use crate::{planner, win32};

/// Every `EnumWindows` window that is a real top-level window
/// ([`DesktopWindow::is_real_window`]), order preserved.
pub fn filter_real_windows(windows: &[DesktopWindow]) -> Vec<DesktopWindow> {
    windows
        .iter()
        .filter(|window| window.is_real_window())
        .cloned()
        .collect()
}

/// Orders windows by most-recently-used: `focus_history` holds HWNDs
/// most-recent-first (e.g. from the live `GetForegroundWindow` trail);
/// windows absent from the history keep their EnumWindows order after
/// the history items. The result carries fresh `mru_rank` values.
pub fn mru_order(windows: &[DesktopWindow], focus_history: &[isize]) -> Vec<DesktopWindow> {
    let mut ranked: Vec<(usize, usize, DesktopWindow)> = windows
        .iter()
        .enumerate()
        .map(|(index, window)| {
            let history_pos = focus_history
                .iter()
                .position(|&hwnd| hwnd == window.hwnd)
                .unwrap_or(usize::MAX);
            (history_pos, index, window.clone())
        })
        .collect();
    ranked.sort_by_key(|(history, index, _)| (*history, *index));
    ranked
        .into_iter()
        .enumerate()
        .map(|(rank, (_, _, mut window))| {
            window.mru_rank = rank;
            window
        })
        .collect()
}

/// One switcher result: the window plus its rank breakdown.
#[derive(Clone, Debug, PartialEq)]
pub struct ScoredWindow {
    /// The ranked window.
    pub window: DesktopWindow,
    /// Why this window ranked here.
    pub score: ScoredItem,
}

/// Fuzzy-searches `windows` for `query` (title + app + monitor subtitle)
/// in MRU-aware order.
///
/// Candidates are exactly the filtered real windows; ranking is
/// `zug_search::rank` (empty query returns MRU order). Input order
/// should already be MRU order (see [`mru_order`]) so equal scores
/// fall back to recent-first via the frecency field.
pub fn search_windows(query: &str, windows: &[DesktopWindow]) -> Vec<ScoredWindow> {
    let candidates = filter_real_windows(windows);
    if candidates.is_empty() {
        return Vec::new();
    }
    if query.trim().is_empty() {
        // Empty query: MRU order, no scoring.
        return candidates
            .into_iter()
            .enumerate()
            .map(|(index, mut window)| {
                window.mru_rank = index;
                let score = mru_score(index, &window);
                ScoredWindow { window, score }
            })
            .collect();
    }
    let items: Vec<SearchItem> = candidates
        .iter()
        .map(|window| {
            let app_words: Vec<String> = window
                .app
                .split_whitespace()
                .map(|word| word.to_ascii_lowercase())
                .collect();
            SearchItem::new(
                format!("win-{:x}", window.hwnd),
                window.title.clone(),
                ItemKind::Command,
            )
            .subtitle(format!(
                "{} · Monitor {}",
                window.app,
                window.monitor_index + 1
            ))
            .keywords(app_words)
            .aliases(vec![window.app.clone()])
            .frecency(mru_frecency(window.mru_rank))
        })
        .collect();
    let hwnd_by_id = |id: &str| {
        candidates
            .iter()
            .find(|w| format!("win-{:x}", w.hwnd) == id)
            .cloned()
    };
    // Low sensitivity: a switcher must recall partial app-name matches.
    rank_with(
        query,
        &items,
        RankConfig::with_sensitivity(Sensitivity::Low),
    )
    .into_iter()
    .filter_map(|scored| {
        let window = hwnd_by_id(&scored.item.id)?;
        Some(ScoredWindow {
            window,
            score: scored,
        })
    })
    .collect()
}

/// Frecency prior from MRU rank: rank 0 is hottest.
fn mru_frecency(rank: usize) -> f32 {
    (1.0 - (rank as f32 * 0.1).min(0.9)).clamp(0.0, 1.0)
}

/// Builds a neutral [`ScoredItem`] for the empty-query case.
fn mru_score(index: usize, window: &DesktopWindow) -> ScoredItem {
    use zug_search::{FieldKind, ScoreBreakdown, Sensitivity};
    ScoredItem {
        item: SearchItem::new(
            format!("win-{:x}", window.hwnd),
            window.title.clone(),
            ItemKind::Command,
        )
        .frecency(mru_frecency(index)),
        breakdown: ScoreBreakdown {
            total: 1.0 - (index as f64 * 0.01).min(0.9),
            tier: 2,
            match_score: 1.0,
            field: FieldKind::Title,
            field_weight: FieldKind::Title.weight(),
            position_bonus: 0.0,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty: 0.0,
            frecency: mru_frecency(index) as f64,
            query_learning: 0.0,
            type_prior: ItemKind::Command.type_prior(),
            popularity_prior: 0.0,
            vendor_penalty: 0.0,
            sensitivity_min: Sensitivity::Medium.min_score(),
        },
    }
}

/// The switcher actions (spec WIN-17: minimize/close/fullscreen/
/// minimize-to-tray, plus focus).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SwitcherAction {
    /// Restore (if minimized) and focus the window.
    Focus,
    /// Minimize the window (`ShowWindow(SW_MINIMIZE)`).
    Minimize,
    /// Close the window (`PostMessageW WM_CLOSE`, so the owning app runs
    /// its own save/confirm handling).
    Close,
    /// Toggle fullscreen (planner fullscreen rect).
    Fullscreen,
    /// Hide the window (`ShowWindow(SW_HIDE)`); the tray icon that would
    /// bring it back lives in `zug-app`'s tray (out of scope here).
    MinimizeToTray,
}

/// What an action application needs to know about the window.
pub struct SwitcherContext {
    /// The window rect the action may move (fullscreen target base).
    pub current: WindowRect,
    /// Whether the window is currently minimized.
    pub is_minimized: bool,
    /// Whether the window is currently maximized.
    pub is_maximized: bool,
}

impl SwitcherContext {
    /// Context straight from a [`DesktopWindow`].
    pub fn from_window(window: &DesktopWindow) -> Self {
        Self {
            current: window.rect,
            is_minimized: window.is_minimized,
            is_maximized: window.is_maximized,
        }
    }
}

/// The frozen list of switcher action ids (for settings/help surfaces).
pub const SWITCHER_ACTION_IDS: &[&str] = &[
    "switch-focus",
    "switch-minimize",
    "switch-close",
    "switch-fullscreen",
    "switch-minimize-to-tray",
];

/// Stable id for one action (see [`SWITCHER_ACTION_IDS`]).
pub fn action_id(action: SwitcherAction) -> &'static str {
    match action {
        SwitcherAction::Focus => SWITCHER_ACTION_IDS[0],
        SwitcherAction::Minimize => SWITCHER_ACTION_IDS[1],
        SwitcherAction::Close => SWITCHER_ACTION_IDS[2],
        SwitcherAction::Fullscreen => SWITCHER_ACTION_IDS[3],
        SwitcherAction::MinimizeToTray => SWITCHER_ACTION_IDS[4],
    }
}

/// Applies one switcher action to one window, dry-run aware.
///
/// Every Win32 call goes through [`crate::win32`]'s gated helpers
/// (`skip_if_dry_run` + `applied()`); on Windows-only builds outside
/// dry-run the real call runs. Fullscreen moves carry the visible
/// target so lab assertions can check the expected rect.
pub fn apply_switcher_action(
    action: SwitcherAction,
    window: &DesktopWindow,
    context: &SwitcherContext,
    monitor: Option<crate::types::MonitorWorkArea>,
) -> Result<crate::types::ApplyOutcome, WmError> {
    if window.hwnd == 0 {
        return Err(WmError::InvalidHwnd);
    }
    match action {
        SwitcherAction::Focus => {
            if context.is_minimized {
                win32::restore_window_gated(window.hwnd)?;
            }
            win32::set_foreground_gated(window.hwnd)
        }
        SwitcherAction::Minimize => {
            win32::show_window_gated(window.hwnd, crate::types::SW_MINIMIZE, "SW_MINIMIZE")
        }
        SwitcherAction::MinimizeToTray => {
            win32::show_window_gated(window.hwnd, crate::types::SW_HIDE, "SW_HIDE")
        }
        SwitcherAction::Close => win32::close_window_gated(window.hwnd),
        SwitcherAction::Fullscreen => {
            let monitor = monitor.ok_or(WmError::NoMonitor)?;
            let target = planner::fullscreen_rect(&monitor);
            if context.is_maximized {
                win32::restore_window_gated(window.hwnd)?;
            }
            let placement = compensate(target, win32::frame_inset_for(window.hwnd));
            win32::move_window_gated(window.hwnd, placement)
                .map(|outcome| outcome.with_target(target))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(hwnd: isize, title: &str, app: &str) -> DesktopWindow {
        DesktopWindow::fixture(hwnd, title, app, WindowRect::new(0, 0, 800, 600))
    }

    #[test]
    fn filter_keeps_only_real_windows() {
        let mut hidden = window(2, "Hidden", "App");
        hidden.visible = false;
        let mut cloaked = window(3, "Cloaked", "App");
        cloaked.cloaked = true;
        let mut tool = window(4, "Tool", "App");
        tool.is_toolwindow = true;
        let mut owned = window(5, "Owned", "App");
        owned.has_owner = true;
        let windows = vec![
            window(1, "Real", "App"),
            hidden,
            cloaked,
            tool,
            owned,
            window(6, "Also Real", "App"),
        ];
        let filtered = filter_real_windows(&windows);
        let titles: Vec<_> = filtered.iter().map(|w| w.title.clone()).collect();
        assert_eq!(titles, vec!["Real", "Also Real"]);
    }

    #[test]
    fn mru_puts_recent_windows_first_and_ranks_them() {
        let windows = vec![
            window(1, "One", "App"),
            window(2, "Two", "App"),
            window(3, "Three", "App"),
        ];
        let ordered = mru_order(&windows, &[3, 1]);
        let titles: Vec<_> = ordered.iter().map(|w| w.title.clone()).collect();
        assert_eq!(titles, vec!["Three", "One", "Two"]);
        let ranks: Vec<_> = ordered.iter().map(|w| w.mru_rank).collect();
        assert_eq!(ranks, vec![0, 1, 2]);
    }

    #[test]
    fn empty_query_returns_mru_order_without_scoring() {
        let windows = vec![window(1, "One", "App"), window(2, "Two", "App")];
        let ordered = mru_order(&windows, &[2, 1]);
        let results = search_windows("", &ordered);
        let titles: Vec<_> = results.iter().map(|r| r.window.title.clone()).collect();
        assert_eq!(titles, vec!["Two", "One"]);
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn fuzzy_search_matches_title_and_app() {
        let mut windows = vec![
            window(1, "main.rs - zug-app", "Visual Studio Code"),
            window(2, "hdr-ui - Google Search", "Arc"),
            window(3, "notes.md", "Notepad++"),
        ];
        for (index, window) in windows.iter_mut().enumerate() {
            window.mru_rank = index;
        }
        let results = search_windows("vscode", &windows);
        assert_eq!(results[0].window.app, "Visual Studio Code");
        let results = search_windows("notes", &windows);
        assert_eq!(results[0].window.title, "notes.md");
        let results = search_windows("zzzzz", &windows);
        assert!(results.is_empty(), "no candidates rank");
    }

    #[test]
    fn action_ids_are_stable_and_complete() {
        assert_eq!(SWITCHER_ACTION_IDS.len(), 5);
        assert_eq!(action_id(SwitcherAction::Focus), "switch-focus");
        assert_eq!(
            action_id(SwitcherAction::MinimizeToTray),
            "switch-minimize-to-tray"
        );
    }

    #[test]
    fn switcher_actions_are_dry_run_gated_and_logged() {
        let _guard = crate::env_lock();
        let prior = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();
        let window = window(0x1001_A001, "hdr-ui - Google Search", "Arc");
        let context = SwitcherContext::from_window(&window);
        let monitor = crate::win32::fixture_monitors()[0];
        // Focus a visible window: SetForegroundWindow only.
        assert!(
            apply_switcher_action(SwitcherAction::Focus, &window, &context, Some(monitor))
                .unwrap()
                .dry_run
        );
        // Focus a minimized window restores first.
        let mut minimized = window.clone();
        minimized.is_minimized = true;
        let minimized_ctx = SwitcherContext::from_window(&minimized);
        apply_switcher_action(
            SwitcherAction::Focus,
            &minimized,
            &minimized_ctx,
            Some(monitor),
        )
        .unwrap();
        // Minimize, minimize-to-tray and close each log exactly one call.
        apply_switcher_action(SwitcherAction::Minimize, &window, &context, Some(monitor)).unwrap();
        apply_switcher_action(
            SwitcherAction::MinimizeToTray,
            &window,
            &context,
            Some(monitor),
        )
        .unwrap();
        apply_switcher_action(SwitcherAction::Close, &window, &context, Some(monitor)).unwrap();
        // Fullscreen without a monitor refuses honestly.
        assert_eq!(
            apply_switcher_action(SwitcherAction::Fullscreen, &window, &context, None),
            Err(crate::errors::WmError::NoMonitor)
        );
        // Invalid hwnd refuses before any call.
        let mut gone = window.clone();
        gone.hwnd = 0;
        assert_eq!(
            apply_switcher_action(SwitcherAction::Minimize, &gone, &context, Some(monitor)),
            Err(crate::errors::WmError::InvalidHwnd)
        );
        // Fullscreen moves to the full-monitor rect with a target.
        let full =
            apply_switcher_action(SwitcherAction::Fullscreen, &window, &context, Some(monitor))
                .unwrap();
        assert_eq!(full.target, Some(crate::planner::fullscreen_rect(&monitor)));
        let entries = zug_platform::log().entries();
        let apis: Vec<_> = entries.iter().map(|entry| entry.api.clone()).collect();
        assert_eq!(
            apis,
            vec![
                "SetForegroundWindow",
                "ShowWindow",
                "SetForegroundWindow",
                "ShowWindow",
                "ShowWindow",
                "PostMessageW",
                "SetWindowPos",
            ]
        );
        let show_details: Vec<_> = entries
            .iter()
            .filter(|entry| entry.api == "ShowWindow")
            .map(|entry| entry.detail.clone())
            .collect();
        assert!(show_details[0].contains("SW_RESTORE"), "{show_details:?}");
        assert!(show_details[1].contains("SW_MINIMIZE"), "{show_details:?}");
        assert!(show_details[2].contains("SW_HIDE"), "{show_details:?}");
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior);
    }
}
