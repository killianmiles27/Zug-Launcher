//! CORE-13 — system tray icon + menu controller.
//!
//! The platform half ([`zug_platform::tray`]) owns the Win32 icon
//! (`Shell_NotifyIconW` behind dry-run). This module owns the menu
//! model and the decision each click becomes:
//!
//! * **Menu** — [`MENU_ACTIONS`]: Open, AI Chat, Notes, Settings,
//!   Pause hotkeys, Quit (in that order, labels verbatim).
//!   [`menu_items`] renders them; only `Pause hotkeys` carries a
//!   checkmark, and only when [`TrayController::is_paused`].
//! * **Dispatch** — [`TrayController::on_action`] maps each item to a
//!   [`TrayOutcome`]. `Pause hotkeys` toggles the paused flag and
//!   reports the new value (the coordinator un/registers the hotkey);
//!   every other item leaves the flag alone.
//! * **Icon wiring** — [`show_tray_icon`]/[`hide_tray_icon`] delegate
//!   to the platform wrapper with the launcher's `hwnd` and the Zug
//!   peak glyph handle. Lab/dry-run records the intent and never
//!   creates a real icon.
//!
//! Nothing here installs a hook or takes focus; the tray is a quiet
//! always-on surface next to the hotkey, not a second launcher.

use zug_platform::tray as platform_tray;

// ── Menu model ──

/// One tray menu item, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayAction {
    /// Open the launcher window.
    Open,
    /// Open Quick AI chat.
    AiChat,
    /// Open Notes.
    Notes,
    /// Open Settings.
    Settings,
    /// Pause/resume the global hotkey (checkmark item).
    PauseHotkeys,
    /// Quit Zug.
    Quit,
}

impl TrayAction {
    /// Every menu item, in order.
    pub const ALL: [Self; 6] = [
        Self::Open,
        Self::AiChat,
        Self::Notes,
        Self::Settings,
        Self::PauseHotkeys,
        Self::Quit,
    ];

    /// Menu label, verbatim.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::AiChat => "AI Chat",
            Self::Notes => "Notes",
            Self::Settings => "Settings",
            Self::PauseHotkeys => "Pause hotkeys",
            Self::Quit => "Quit",
        }
    }

    /// Stable id (`open`, `ai-chat`, …).
    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::AiChat => "ai-chat",
            Self::Notes => "notes",
            Self::Settings => "settings",
            Self::PauseHotkeys => "pause-hotkeys",
            Self::Quit => "quit",
        }
    }

    /// Id → action. `None` for unknown ids.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|action| action.id() == id)
    }

    /// `true` only for the pause toggle.
    pub fn is_pause(self) -> bool {
        self == Self::PauseHotkeys
    }

    /// `true` only for Quit.
    pub fn is_quit(self) -> bool {
        self == Self::Quit
    }
}

/// The tray menu, in order. Same as [`TrayAction::ALL`]; kept as a named
/// constant so settings wiring can iterate the menu without importing
/// the enum's associated constant.
pub const MENU_ACTIONS: [TrayAction; 6] = TrayAction::ALL;

/// One rendered menu row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    /// Which action this row dispatches.
    pub action: TrayAction,
    /// Menu label.
    pub label: &'static str,
    /// Whether the row shows a checkmark (only `Pause hotkeys` when paused).
    pub checked: bool,
    /// Whether the row can be clicked (always `true` today).
    pub enabled: bool,
}

/// The menu for a paused state: six rows in order, checkmark only on
/// `Pause hotkeys` when `paused`.
pub fn menu_items(paused: bool) -> Vec<MenuItem> {
    MENU_ACTIONS
        .iter()
        .map(|action| MenuItem {
            action: *action,
            label: action.label(),
            checked: action.is_pause() && paused,
            enabled: true,
        })
        .collect()
}

/// What a tray click means for the coordinator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayOutcome {
    /// Show the launcher window.
    OpenLauncher,
    /// Open AI Chat.
    OpenAiChat,
    /// Open Notes.
    OpenNotes,
    /// Open Settings.
    OpenSettings,
    /// Hotkeys are now paused (`true`) or resumed (`false`).
    HotkeysPaused(bool),
    /// Quit Zug (the coordinator closes the window and removes the icon).
    Quit,
}

/// Tray tooltip (hover copy, from the platform layer).
pub fn tray_tooltip() -> &'static str {
    platform_tray::TRAY_TOOLTIP
}

/// Default `uID` for the launcher icon.
pub const TRAY_UID: u32 = platform_tray::DEFAULT_TRAY_UID;

// ── Controller ──

/// Menu + paused state. No timers, no hooks: the coordinator feeds
/// clicks and owns the hotkey registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayController {
    paused: bool,
    visible: bool,
    last_action: Option<TrayAction>,
    handled: u64,
}

impl TrayController {
    /// A hidden, un-paused controller (tray off by default until
    /// `show_tray_icon` succeeds).
    pub fn new() -> Self {
        Self {
            paused: false,
            visible: false,
            last_action: None,
            handled: 0,
        }
    }

    /// `true` while hotkeys are paused.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// `true` while the tray icon is shown.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// The most recent action handled, if any.
    pub fn last_action(&self) -> Option<TrayAction> {
        self.last_action
    }

    /// How many actions have been handled.
    pub fn handled(&self) -> u64 {
        self.handled
    }

    /// Shows/hides the icon state (the Win32 add/remove itself is
    /// [`show_tray_icon`]/[`hide_tray_icon`]).
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Sets the paused flag. Returns the new value.
    pub fn set_paused(&mut self, paused: bool) -> bool {
        self.paused = paused;
        paused
    }

    /// Flips the paused flag and returns the new value.
    pub fn toggle_pause(&mut self) -> bool {
        self.paused = !self.paused;
        self.paused
    }

    /// Whether the hotkey should be registered: `false` while paused.
    pub fn hotkeys_enabled(&self) -> bool {
        !self.paused
    }

    /// The current menu (checkmark reflects the paused flag).
    pub fn menu_items(&self) -> Vec<MenuItem> {
        menu_items(self.paused)
    }

    /// Dispatches one menu click.
    ///
    /// `Pause hotkeys` toggles and reports `HotkeysPaused(new_value)`;
    /// every other item maps to its outcome without touching the flag.
    pub fn on_action(&mut self, action: TrayAction) -> TrayOutcome {
        self.last_action = Some(action);
        self.handled = self.handled.saturating_add(1);
        match action {
            TrayAction::Open => TrayOutcome::OpenLauncher,
            TrayAction::AiChat => TrayOutcome::OpenAiChat,
            TrayAction::Notes => TrayOutcome::OpenNotes,
            TrayAction::Settings => TrayOutcome::OpenSettings,
            TrayAction::PauseHotkeys => TrayOutcome::HotkeysPaused(self.toggle_pause()),
            TrayAction::Quit => TrayOutcome::Quit,
        }
    }
}

impl Default for TrayController {
    fn default() -> Self {
        Self::new()
    }
}

// ── Platform wiring ──

/// Tray icon config for the launcher window (`TRAY_TOOLTIP` + glyph).
pub fn tray_config(hwnd: isize, hicon: isize) -> platform_tray::TrayIconConfig {
    platform_tray::TrayIconConfig::launcher(hwnd, hicon)
}

/// Adds the tray icon (`NIM_ADD` + `NIM_SETVERSION`). Dry-run records
/// the intent; a real run calls `Shell_NotifyIconW`.
pub fn show_tray_icon(hwnd: isize, hicon: isize) -> platform_tray::TrayCall {
    platform_tray::add_tray_icon(&tray_config(hwnd, hicon))
}

/// Removes the tray icon for `uid` (`NIM_DELETE`).
pub fn hide_tray_icon(hwnd: isize, uid: u32) -> platform_tray::TrayCall {
    platform_tray::remove_tray_icon(hwnd, uid)
}

/// Updates the tray tooltip (`NIM_MODIFY | NIF_TIP`).
pub fn set_tray_tooltip(hwnd: isize, uid: u32, tooltip: &str) -> platform_tray::TrayCall {
    platform_tray::set_tray_tooltip(hwnd, uid, tooltip)
}

/// Whether the tray should be shown at all (`Show in System Tray`).
pub fn should_show_tray(show_in_tray: bool) -> bool {
    show_in_tray
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_is_the_spec_six_in_order() {
        assert_eq!(MENU_ACTIONS.len(), 6);
        assert_eq!(MENU_ACTIONS, TrayAction::ALL);
        let labels: Vec<&str> = MENU_ACTIONS.iter().map(|action| action.label()).collect();
        assert_eq!(
            labels,
            vec![
                "Open",
                "AI Chat",
                "Notes",
                "Settings",
                "Pause hotkeys",
                "Quit"
            ]
        );
        let ids: Vec<&str> = MENU_ACTIONS.iter().map(|action| action.id()).collect();
        assert_eq!(
            ids,
            vec![
                "open",
                "ai-chat",
                "notes",
                "settings",
                "pause-hotkeys",
                "quit"
            ]
        );
        for action in TrayAction::ALL {
            assert_eq!(TrayAction::from_id(action.id()), Some(action));
        }
        assert_eq!(TrayAction::from_id("nope"), None);
        assert!(TrayAction::PauseHotkeys.is_pause());
        assert!(!TrayAction::Open.is_pause());
        assert!(TrayAction::Quit.is_quit());
        assert_eq!(tray_tooltip(), "Zug Launcher");
        assert_eq!(TRAY_UID, platform_tray::DEFAULT_TRAY_UID);
    }

    #[test]
    fn menu_items_checkmark_follows_the_pause_flag() {
        let unpaused = menu_items(false);
        assert_eq!(unpaused.len(), 6);
        assert!(
            unpaused.iter().all(|item| !item.checked),
            "unpaused: no checkmarks"
        );
        assert!(unpaused.iter().all(|item| item.enabled));

        let paused = menu_items(true);
        assert_eq!(paused.len(), 6);
        for item in &paused {
            if item.action.is_pause() {
                assert!(item.checked, "paused: Pause hotkeys is checked");
            } else {
                assert!(!item.checked, "paused: only Pause is checked");
            }
            assert!(item.enabled);
        }
        // Order matches MENU_ACTIONS in both states.
        for (expected, item) in MENU_ACTIONS.iter().zip(paused.iter()) {
            assert_eq!(item.action, *expected);
            assert_eq!(item.label, expected.label());
        }
    }

    #[test]
    fn controller_dispatches_every_action() {
        let mut ctrl = TrayController::new();
        assert!(!ctrl.is_paused());
        assert!(!ctrl.is_visible());
        assert_eq!(ctrl.last_action(), None);
        assert_eq!(ctrl.handled(), 0);
        assert!(ctrl.hotkeys_enabled());

        assert_eq!(ctrl.on_action(TrayAction::Open), TrayOutcome::OpenLauncher);
        assert_eq!(ctrl.on_action(TrayAction::AiChat), TrayOutcome::OpenAiChat);
        assert_eq!(ctrl.on_action(TrayAction::Notes), TrayOutcome::OpenNotes);
        assert_eq!(
            ctrl.on_action(TrayAction::Settings),
            TrayOutcome::OpenSettings
        );
        assert_eq!(ctrl.on_action(TrayAction::Quit), TrayOutcome::Quit);
        assert_eq!(ctrl.handled(), 5);
        assert_eq!(ctrl.last_action(), Some(TrayAction::Quit));
        assert!(!ctrl.is_paused(), "non-pause actions never pause");
        assert!(ctrl.hotkeys_enabled());

        // Pause toggles and reports the new value.
        assert_eq!(
            ctrl.on_action(TrayAction::PauseHotkeys),
            TrayOutcome::HotkeysPaused(true)
        );
        assert!(ctrl.is_paused());
        assert!(!ctrl.hotkeys_enabled());
        assert_eq!(
            ctrl.on_action(TrayAction::PauseHotkeys),
            TrayOutcome::HotkeysPaused(false)
        );
        assert!(!ctrl.is_paused());
        assert_eq!(ctrl.handled(), 7);
        // Menu checkmark agrees after a toggle.
        assert!(ctrl.menu_items().iter().all(|item| !item.checked));
        ctrl.set_paused(true);
        assert!(ctrl.menu_items().iter().any(|item| item.checked));
    }

    #[test]
    fn visibility_and_set_paused_are_idempotent() {
        let mut ctrl = TrayController::default();
        assert_eq!(ctrl, TrayController::new());
        ctrl.set_visible(true);
        assert!(ctrl.is_visible());
        ctrl.set_visible(true);
        assert!(ctrl.is_visible());
        ctrl.set_visible(false);
        assert!(!ctrl.is_visible());

        assert!(ctrl.set_paused(true));
        assert!(ctrl.is_paused());
        assert!(!ctrl.set_paused(false));
        assert!(!ctrl.is_paused());
        assert!(ctrl.toggle_pause());
        assert!(!ctrl.toggle_pause());

        assert!(should_show_tray(true));
        assert!(!should_show_tray(false));
    }

    #[test]
    fn icon_wiring_uses_the_platform_intents() {
        // Pure plan equality: the app never invents a second Win32 shape.
        let config = tray_config(0x1234, 0x5678);
        assert_eq!(config.hwnd, 0x1234);
        assert_eq!(config.uid, platform_tray::DEFAULT_TRAY_UID);
        assert_eq!(config.tooltip, "Zug Launcher");
        assert_eq!(
            platform_tray::tray_add_effect(&config),
            platform_tray::tray_add_effect(&platform_tray::TrayIconConfig::launcher(
                0x1234, 0x5678
            ))
        );
        let tooltip_only = platform_tray::TrayIconConfig::tooltip_only(0x1234, 2, "Zug Launcher");
        assert_eq!(tooltip_only.hicon, 0);
        // Dry-run evidence lives in the platform tests; here we only
        // assert the app delegates to the same call shapes (add/remove/
        // modify) so a drift in either layer breaks this test.
        let remove = platform_tray::tray_remove_effect(0x1234, 1);
        let modify = platform_tray::tray_modify_effect(0x1234, 1, "Zug Launcher");
        assert_eq!(remove.api, "Shell_NotifyIconW");
        assert!(remove.detail.contains("NIM_DELETE"));
        assert!(modify.detail.contains("NIM_MODIFY"));
        assert_ne!(remove, modify);
    }
}
