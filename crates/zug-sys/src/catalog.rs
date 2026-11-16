//! Command catalog for SYS-01..08.
//!
//! [`SystemCommand`] is the Verb + Object catalogue Zug's root shell
//! offers. [`catalog`] returns every command in stable display order;
//! [`SystemCommand::search_item`] converts one entry to a
//! [`zug_search::SearchItem`] so the coordinator can merge the slice into
//! the unified root catalog (`zug-app::search::search_catalog`) the way the
//! fixture catalog already carries `Lock`, `Sleep`, `Hibernate`,
//! `Restart`, `Shut Down`, `Log Out`, `Sleep Displays`, `Next Track`,
//! `Previous Track` and `Play or Pause Media`. Entries the fixture
//! catalog lacks (`Lock Screen` as a Command, `Show Screen Saver`,
//! `Toggle Energy Saver`, seek rows) are still listed here with the richer
//! SYS keywords (`suspend`, `reboot`, `power off`, `sign out`,
//! `monitor off`, `screensaver`, `battery saver`, `power mode`, `music`,
//! `media`, `play`, `pause`, `next`, `previous`, `seek`) — the unit tests
//! below prove ranking over this catalogue, so the coordinator wiring is a
//! pure merge (deduplicate by [`SystemCommand::id`]).
//!
//! [`plan_effects`] is the pure Win32/WinRT plan for one command. It is the
//! assertion surface for unit tests and for `zugctl log --since` in lab:
//! the dry-run log records exactly these [`SideEffect`]s and never performs
//! them (see [`crate::exec`]).

use zug_platform::SideEffect;
use zug_search::{ItemKind, SearchItem};

/// One built-in Windows system command (SYS-01..08).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemCommand {
    /// SYS-01: `LockWorkStation`.
    LockScreen,
    /// SYS-02: `SetSuspendState(false, false, false)`.
    Sleep,
    /// SYS-03: `SetSuspendState(true, false, false)`.
    Hibernate,
    /// SYS-04: `ExitWindowsEx(EWX_REBOOT)` after enabling
    /// `SE_SHUTDOWN_NAME`. Destructive (Enter-to-confirm).
    Restart,
    /// SYS-04: `ExitWindowsEx(EWX_SHUTDOWN)` after enabling
    /// `SE_SHUTDOWN_NAME`. Destructive (Enter-to-confirm).
    ShutDown,
    /// SYS-04: `ExitWindowsEx(EWX_LOGOFF)` after enabling
    /// `SE_SHUTDOWN_NAME`. Destructive (Enter-to-confirm).
    LogOut,
    /// SYS-05: `SendMessageW(HWND_BROADCAST, WM_SYSCOMMAND,
    /// SC_MONITORPOWER, 2)`.
    SleepDisplays,
    /// SYS-06: `SendMessageW(GetDesktopWindow(), WM_SYSCOMMAND,
    /// SC_SCREENSAVE, 0)`.
    ShowScreenSaver,
    /// SYS-07: Energy Saver toggle via the per-user registry value +
    /// `PBT_POWERSETTINGCHANGE` notification (no public setter API;
    /// see [`plan_effects`] and the SYS-07 notes).
    ToggleEnergySaver,
    /// SYS-08: SMTC `TryPlayAsync` / `TryPauseAsync` with `SendInput`
    /// `VK_MEDIA_PLAY_PAUSE` fallback.
    PlayOrPauseMedia,
    /// SYS-08: SMTC `TrySkipNextAsync` with `VK_MEDIA_NEXT_TRACK`
    /// fallback.
    NextTrack,
    /// SYS-08: SMTC `TrySkipPreviousAsync` with `VK_MEDIA_PREV_TRACK`
    /// fallback.
    PreviousTrack,
    /// SYS-08: SMTC `TryChangePlaybackPositionAsync(+10 s)`.
    SeekForward,
    /// SYS-08: SMTC `TryChangePlaybackPositionAsync(-10 s)`.
    SeekBackward,
}

impl SystemCommand {
    /// Stable catalog id (also the merged root-shell row id).
    pub fn id(self) -> &'static str {
        match self {
            Self::LockScreen => "lock-screen",
            Self::Sleep => "sleep",
            Self::Hibernate => "hibernate",
            Self::Restart => "restart",
            Self::ShutDown => "shut-down",
            Self::LogOut => "log-out",
            Self::SleepDisplays => "sleep-displays",
            Self::ShowScreenSaver => "show-screen-saver",
            Self::ToggleEnergySaver => "toggle-energy-saver",
            Self::PlayOrPauseMedia => "play-or-pause-media",
            Self::NextTrack => "next-track",
            Self::PreviousTrack => "previous-track",
            Self::SeekForward => "seek-forward-10s",
            Self::SeekBackward => "seek-backward-10s",
        }
    }

    /// Verb + Object display title (spec parity with Raycast).
    pub fn title(self) -> &'static str {
        match self {
            Self::LockScreen => "Lock Screen",
            Self::Sleep => "Sleep",
            Self::Hibernate => "Hibernate",
            Self::Restart => "Restart",
            Self::ShutDown => "Shut Down",
            Self::LogOut => "Log Out",
            Self::SleepDisplays => "Sleep Displays",
            Self::ShowScreenSaver => "Show Screen Saver",
            Self::ToggleEnergySaver => "Toggle Energy Saver",
            Self::PlayOrPauseMedia => "Play or Pause Media",
            Self::NextTrack => "Next Track",
            Self::PreviousTrack => "Previous Track",
            Self::SeekForward => "Seek Forward 10 Seconds",
            Self::SeekBackward => "Seek Backward 10 Seconds",
        }
    }

    /// Short subtitle shown under the title (Raycast-style category).
    pub fn subtitle(self) -> &'static str {
        match self {
            Self::LockScreen => "System",
            Self::Sleep | Self::Hibernate | Self::Restart | Self::ShutDown => "Power",
            Self::LogOut => "Accounts",
            Self::SleepDisplays => "Power",
            Self::ShowScreenSaver => "System",
            Self::ToggleEnergySaver => "Power",
            Self::PlayOrPauseMedia
            | Self::NextTrack
            | Self::PreviousTrack
            | Self::SeekForward
            | Self::SeekBackward => "Media",
        }
    }

    /// Which SYS feature owns the command.
    pub fn sys_id(self) -> &'static str {
        match self {
            Self::LockScreen => "SYS-01",
            Self::Sleep => "SYS-02",
            Self::Hibernate => "SYS-03",
            Self::Restart | Self::ShutDown | Self::LogOut => "SYS-04",
            Self::SleepDisplays => "SYS-05",
            Self::ShowScreenSaver => "SYS-06",
            Self::ToggleEnergySaver => "SYS-07",
            Self::PlayOrPauseMedia
            | Self::NextTrack
            | Self::PreviousTrack
            | Self::SeekForward
            | Self::SeekBackward => "SYS-08",
        }
    }

    /// Rich lowercase keywords/synonyms so the row answers to Raycast
    /// vocabulary (`lock`, `suspend`, `reboot`, `power off`, `sign out`,
    /// `monitor off`, `screensaver`, `battery saver`, `power mode`,
    /// `music`, `media`, `play`, `pause`, `next`, `previous`, `seek`).
    pub fn keywords(self) -> Vec<String> {
        let words: &[&str] = match self {
            Self::LockScreen => &[
                "lock",
                "lock screen",
                "secure",
                "lock workstation",
                "lock computer",
            ],
            Self::Sleep => &[
                "sleep",
                "suspend",
                "standby",
                "nap",
                "put computer to sleep",
                "sleep pc",
            ],
            Self::Hibernate => &[
                "hibernate",
                "hibernation",
                "suspend",
                "power",
                "sleep",
                "hibernate pc",
            ],
            Self::Restart => &[
                "restart",
                "reboot",
                "restart computer",
                "reboot computer",
                "power",
            ],
            Self::ShutDown => &[
                "shut down",
                "shutdown",
                "power off",
                "turn off",
                "power down",
                "turn off computer",
                "off",
            ],
            Self::LogOut => &[
                "log out", "sign out", "logout", "signout", "log off", "sign off",
            ],
            Self::SleepDisplays => &[
                "sleep displays",
                "sleep display",
                "monitor off",
                "turn off monitor",
                "screen off",
                "display off",
                "turn off display",
            ],
            Self::ShowScreenSaver => &[
                "screensaver",
                "screen saver",
                "show screen saver",
                "start screensaver",
                "start screen saver",
            ],
            Self::ToggleEnergySaver => &[
                "energy saver",
                "battery saver",
                "power mode",
                "power saver",
                "save battery",
                "saver",
                "eco mode",
                "toggle energy saver",
            ],
            Self::PlayOrPauseMedia => &[
                "play",
                "pause",
                "play pause",
                "play or pause",
                "music",
                "media",
            ],
            Self::NextTrack => &[
                "next",
                "next track",
                "skip next",
                "music",
                "media",
                "next song",
            ],
            Self::PreviousTrack => &[
                "previous",
                "previous track",
                "skip previous",
                "back",
                "music",
                "media",
                "prev track",
            ],
            Self::SeekForward => &[
                "seek",
                "seek forward",
                "forward",
                "skip forward",
                "10 seconds forward",
                "music",
                "media",
            ],
            Self::SeekBackward => &[
                "seek",
                "seek back",
                "seek backward",
                "back",
                "rewind",
                "10 seconds back",
                "music",
                "media",
            ],
        };
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    /// Short aliases carried into [`SearchItem::aliases`].
    pub fn aliases(self) -> Vec<String> {
        let words: &[&str] = match self {
            Self::LockScreen => &["lock", "win+l"],
            Self::Sleep => &["sleep", "suspend"],
            Self::Hibernate => &["hibernate"],
            Self::Restart => &["reboot"],
            Self::ShutDown => &["power off", "shutdown"],
            Self::LogOut => &["sign out"],
            Self::SleepDisplays => &["monitor off"],
            Self::ShowScreenSaver => &["screensaver"],
            Self::ToggleEnergySaver => &["battery saver", "power mode"],
            Self::PlayOrPauseMedia => &["play pause", "music"],
            Self::NextTrack => &["next"],
            Self::PreviousTrack => &["previous"],
            Self::SeekForward => &["seek"],
            Self::SeekBackward => &["seek"],
        };
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    /// Whether the command needs Enter-to-confirm (SYS-04 trio).
    pub fn is_destructive(self) -> bool {
        matches!(self, Self::Restart | Self::ShutDown | Self::LogOut)
    }

    /// Lowercase comparison tokens for [`matches_query`].
    pub fn match_terms(self) -> Vec<String> {
        let mut terms = vec![self.title().to_ascii_lowercase()];
        terms.extend(self.keywords());
        terms.extend(self.aliases());
        terms
    }

    /// `true` when `query` finds this command (case-insensitive keyword or
    /// title match over [`SystemCommand::match_terms`]). Empty queries
    /// never match (recents are handled by the shell, not the catalog).
    pub fn matches_query(self, query: &str) -> bool {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return false;
        }
        self.match_terms()
            .iter()
            .any(|term| term == &needle || term.contains(&needle) || needle.contains(term.as_str()))
    }
}

/// Every SYS command in stable display order (powers, displays, media).
pub fn catalog() -> Vec<SystemCommand> {
    vec![
        SystemCommand::LockScreen,
        SystemCommand::Sleep,
        SystemCommand::Hibernate,
        SystemCommand::Restart,
        SystemCommand::ShutDown,
        SystemCommand::LogOut,
        SystemCommand::SleepDisplays,
        SystemCommand::ShowScreenSaver,
        SystemCommand::ToggleEnergySaver,
        SystemCommand::PlayOrPauseMedia,
        SystemCommand::NextTrack,
        SystemCommand::PreviousTrack,
        SystemCommand::SeekForward,
        SystemCommand::SeekBackward,
    ]
}

/// Number of catalog entries (kept for completeness tests).
pub fn catalog_len() -> usize {
    catalog().len()
}

/// One command as a rankable root-shell row.
pub fn search_item(command: SystemCommand) -> SearchItem {
    let (frecency, popularity_prior): (f32, f32) = match command {
        SystemCommand::LockScreen => (0.30, 0.03),
        SystemCommand::Sleep => (0.60, 0.05),
        SystemCommand::Hibernate => (0.10, 0.02),
        SystemCommand::Restart => (0.30, 0.04),
        SystemCommand::ShutDown => (0.30, 0.04),
        SystemCommand::LogOut => (0.10, 0.02),
        SystemCommand::SleepDisplays => (0.20, 0.03),
        SystemCommand::ShowScreenSaver => (0.08, 0.01),
        SystemCommand::ToggleEnergySaver => (0.12, 0.02),
        SystemCommand::PlayOrPauseMedia => (0.15, 0.03),
        SystemCommand::NextTrack => (0.40, 0.04),
        SystemCommand::PreviousTrack => (0.20, 0.03),
        SystemCommand::SeekForward => (0.08, 0.01),
        SystemCommand::SeekBackward => (0.08, 0.01),
    };
    SearchItem::new(command.id(), command.title(), ItemKind::Command)
        .subtitle(command.subtitle())
        .keywords(command.keywords())
        .aliases(command.aliases())
        .frecency(frecency)
        .popularity_prior(popularity_prior)
}

/// The whole catalogue as rankable rows (merge target for `zug-app`).
pub fn search_items() -> Vec<SearchItem> {
    catalog().into_iter().map(search_item).collect()
}

/// The exact side effects the native path performs for `command`.
///
/// Every dry-run log entry produced by [`crate::exec::execute`] equals one
/// of these [`SideEffect`]s (order preserved), so unit tests can assert the
/// Win32 call without touching the OS. Details deliberately mirror the
/// real Win32 argument shape (`hwnd=… msg=…`,
/// `Hibernate=true …`, `flags=EWX_*`) so `zugctl log --since` reads as
/// the real dispatch.
pub fn plan_effects(command: SystemCommand) -> Vec<SideEffect> {
    let privilege = SideEffect::new(
        "AdjustTokenPrivileges",
        "privileges=SE_SHUTDOWN_NAME enabled=true",
    );
    match command {
        SystemCommand::LockScreen => vec![SideEffect::new("LockWorkStation", "lock workstation")],
        SystemCommand::Sleep => vec![SideEffect::new(
            "SetSuspendState",
            "Hibernate=false ForceCritical=false DisableWakeEvents=false",
        )],
        SystemCommand::Hibernate => vec![SideEffect::new(
            "SetSuspendState",
            "Hibernate=true ForceCritical=false DisableWakeEvents=false",
        )],
        SystemCommand::Restart => vec![
            privilege,
            SideEffect::new(
                "ExitWindowsEx",
                "flags=EWX_REBOOT reason=SHTDN_REASON_MAJOR_OTHER|SHTDN_REASON_FLAG_PLANNED",
            ),
        ],
        SystemCommand::ShutDown => vec![
            privilege,
            SideEffect::new(
                "ExitWindowsEx",
                "flags=EWX_SHUTDOWN reason=SHTDN_REASON_MAJOR_OTHER|SHTDN_REASON_FLAG_PLANNED",
            ),
        ],
        SystemCommand::LogOut => vec![
            privilege,
            SideEffect::new(
                "ExitWindowsEx",
                "flags=EWX_LOGOFF reason=SHTDN_REASON_MAJOR_OTHER|SHTDN_REASON_FLAG_PLANNED",
            ),
        ],
        SystemCommand::SleepDisplays => vec![SideEffect::new(
            "SendMessageW",
            "hwnd=HWND_BROADCAST msg=WM_SYSCOMMAND wparam=SC_MONITORPOWER lparam=2",
        )],
        SystemCommand::ShowScreenSaver => vec![SideEffect::new(
            "SendMessageW",
            "hwnd=GetDesktopWindow() msg=WM_SYSCOMMAND wparam=SC_SCREENSAVE lparam=0",
        )],
        SystemCommand::ToggleEnergySaver => vec![SideEffect::new(
            "RegSetValueExW",
            r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\EnergySaver valueName=EnergySaverEnabled type=REG_DWORD data=toggle",
        )],
        SystemCommand::PlayOrPauseMedia => vec![
            SideEffect::new(
                "GlobalSystemMediaTransportControlsSessionManager::RequestAsync",
                "action=TogglePlayPause",
            ),
            SideEffect::new("SendInput", "VK_MEDIA_PLAY_PAUSE"),
        ],
        SystemCommand::NextTrack => vec![
            SideEffect::new(
                "GlobalSystemMediaTransportControlsSessionManager::RequestAsync",
                "action=SkipNext",
            ),
            SideEffect::new("SendInput", "VK_MEDIA_NEXT_TRACK"),
        ],
        SystemCommand::PreviousTrack => vec![
            SideEffect::new(
                "GlobalSystemMediaTransportControlsSessionManager::RequestAsync",
                "action=SkipPrevious",
            ),
            SideEffect::new("SendInput", "VK_MEDIA_PREV_TRACK"),
        ],
        SystemCommand::SeekForward => vec![SideEffect::new(
            "GlobalSystemMediaTransportControlsSessionManager::RequestAsync",
            "action=ChangePlaybackPosition delta_ms=10000",
        )],
        SystemCommand::SeekBackward => vec![SideEffect::new(
            "GlobalSystemMediaTransportControlsSessionManager::RequestAsync",
            "action=ChangePlaybackPosition delta_ms=-10000",
        )],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_is_complete_and_unique() {
        let all = catalog();
        assert_eq!(all.len(), 14);
        assert_eq!(catalog_len(), 14);
        let ids: HashSet<&str> = all.iter().map(|c| c.id()).collect();
        assert_eq!(ids.len(), 14, "ids must be unique");
        let titles: HashSet<&str> = all.iter().map(|c| c.title()).collect();
        assert_eq!(titles.len(), 14, "titles must be unique");
        // Every SYS id is covered.
        let sys: HashSet<&str> = all.iter().map(|c| c.sys_id()).collect();
        for id in [
            "SYS-01", "SYS-02", "SYS-03", "SYS-04", "SYS-05", "SYS-06", "SYS-07", "SYS-08",
        ] {
            assert!(sys.contains(id), "missing {id}");
        }
        // SYS-04 carries three commands, SYS-08 carries five.
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-04").count(), 3);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-08").count(), 5);
        for command in all {
            assert!(!command.title().is_empty(), "{command:?}");
            assert!(!command.id().is_empty(), "{command:?}");
            assert!(!command.keywords().is_empty(), "{command:?}");
            assert!(
                command.keywords().iter().all(|k| !k.is_empty()),
                "{command:?}"
            );
        }
    }

    #[test]
    fn destructive_set_is_the_sys04_trio() {
        let destructive: Vec<SystemCommand> = catalog()
            .into_iter()
            .filter(|c| c.is_destructive())
            .collect();
        assert_eq!(
            destructive,
            vec![
                SystemCommand::Restart,
                SystemCommand::ShutDown,
                SystemCommand::LogOut
            ]
        );
        for command in catalog().into_iter().filter(|c| !c.is_destructive()) {
            assert!(!command.is_destructive(), "{command:?} must be immediate");
        }
    }

    #[test]
    fn every_required_keyword_finds_its_command() {
        // (query, command that must match)
        let cases: &[(&str, SystemCommand)] = &[
            ("lock", SystemCommand::LockScreen),
            ("suspend", SystemCommand::Sleep),
            ("suspend", SystemCommand::Hibernate),
            ("hibernate", SystemCommand::Hibernate),
            ("reboot", SystemCommand::Restart),
            ("power off", SystemCommand::ShutDown),
            ("sign out", SystemCommand::LogOut),
            ("monitor off", SystemCommand::SleepDisplays),
            ("screensaver", SystemCommand::ShowScreenSaver),
            ("screen saver", SystemCommand::ShowScreenSaver),
            ("battery saver", SystemCommand::ToggleEnergySaver),
            ("power mode", SystemCommand::ToggleEnergySaver),
            ("music", SystemCommand::PlayOrPauseMedia),
            ("media", SystemCommand::NextTrack),
            ("play", SystemCommand::PlayOrPauseMedia),
            ("pause", SystemCommand::PlayOrPauseMedia),
            ("next", SystemCommand::NextTrack),
            ("previous", SystemCommand::PreviousTrack),
            ("seek", SystemCommand::SeekForward),
        ];
        for (query, want) in cases {
            assert!(
                want.matches_query(query),
                "{query:?} should find {want:?} (terms {:?})",
                want.match_terms()
            );
        }
        // Name matching: exact titles find their own command.
        for command in catalog() {
            assert!(
                command.matches_query(command.title()),
                "{} should match its title {:?}",
                command.title(),
                command.id()
            );
        }
        // Empty queries never match.
        for command in catalog() {
            assert!(
                !command.matches_query(""),
                "{command:?} must not match empty"
            );
            assert!(
                !command.matches_query("   "),
                "{command:?} must not match blank"
            );
        }
    }

    #[test]
    fn search_items_rank_by_keyword_with_zug_search() {
        let items = search_items();
        assert_eq!(items.len(), 14);
        // Rank each SYS keyword over the merged catalogue: the owning
        // command must be in the ranked set (fuzzy tier-2 gate admits it).
        let cases: &[(&str, &str)] = &[
            ("lock", "lock-screen"),
            ("suspend", "sleep"),
            ("hibernate", "hibernate"),
            ("reboot", "restart"),
            ("power off", "shut-down"),
            ("sign out", "log-out"),
            ("monitor off", "sleep-displays"),
            ("screensaver", "show-screen-saver"),
            ("battery saver", "toggle-energy-saver"),
            ("power mode", "toggle-energy-saver"),
            ("pause", "play-or-pause-media"),
            ("next track", "next-track"),
            ("previous track", "previous-track"),
            ("seek forward", "seek-forward-10s"),
        ];
        for (query, want_id) in cases {
            let ranked = zug_search::rank(query, &items);
            assert!(
                ranked.iter().any(|scored| scored.item.id == *want_id),
                "query {query:?} should rank {want_id} (got {:?})",
                ranked
                    .iter()
                    .map(|scored| &scored.item.id)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn plan_effects_are_stable_and_nonempty() {
        for command in catalog() {
            let effects = plan_effects(command);
            assert!(!effects.is_empty(), "{command:?} must plan effects");
            for effect in &effects {
                assert!(!effect.api.is_empty(), "{command:?}");
                assert!(!effect.detail.is_empty(), "{command:?}");
            }
        }
        let lock = plan_effects(SystemCommand::LockScreen);
        assert_eq!(
            lock,
            vec![SideEffect::new("LockWorkStation", "lock workstation")]
        );
        assert!(plan_effects(SystemCommand::Sleep)[0]
            .detail
            .contains("Hibernate=false"));
        assert!(plan_effects(SystemCommand::Hibernate)[0]
            .detail
            .contains("Hibernate=true"));
        for command in [
            SystemCommand::Restart,
            SystemCommand::ShutDown,
            SystemCommand::LogOut,
        ] {
            let effects = plan_effects(command);
            assert_eq!(effects.len(), 2, "{command:?}");
            assert_eq!(effects[0].api, "AdjustTokenPrivileges");
            assert_eq!(effects[1].api, "ExitWindowsEx");
            assert!(effects[0].detail.contains("SE_SHUTDOWN_NAME"));
        }
        assert!(plan_effects(SystemCommand::Restart)[1]
            .detail
            .contains("EWX_REBOOT"));
        assert!(plan_effects(SystemCommand::ShutDown)[1]
            .detail
            .contains("EWX_SHUTDOWN"));
        assert!(plan_effects(SystemCommand::LogOut)[1]
            .detail
            .contains("EWX_LOGOFF"));
        assert!(plan_effects(SystemCommand::SleepDisplays)[0]
            .detail
            .contains("SC_MONITORPOWER"));
        assert!(plan_effects(SystemCommand::ShowScreenSaver)[0]
            .detail
            .contains("SC_SCREENSAVE"));
        assert!(plan_effects(SystemCommand::ToggleEnergySaver)[0]
            .detail
            .contains("EnergySaverEnabled"));
        assert!(plan_effects(SystemCommand::PlayOrPauseMedia)
            .iter()
            .any(|e| e.api == "GlobalSystemMediaTransportControlsSessionManager::RequestAsync"));
        assert!(plan_effects(SystemCommand::SeekForward)[0]
            .detail
            .contains("delta_ms=10000"));
        assert!(plan_effects(SystemCommand::SeekBackward)[0]
            .detail
            .contains("delta_ms=-10000"));
    }
}
