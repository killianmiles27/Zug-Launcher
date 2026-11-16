//! Command catalog for SYS-01..28.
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

/// One built-in Windows system command (SYS-01..28).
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
    /// SYS-09: `IAudioEndpointVolume` master volume +10 % (render).
    VolumeUp,
    /// SYS-09: `IAudioEndpointVolume` master volume -10 % (render).
    VolumeDown,
    /// SYS-09: `IAudioEndpointVolume::SetMasterVolumeLevelScalar` to 0 %.
    SetVolume0,
    /// SYS-09: set master volume to 25 %.
    SetVolume25,
    /// SYS-09: set master volume to 50 %.
    SetVolume50,
    /// SYS-09: set master volume to 75 %.
    SetVolume75,
    /// SYS-09: set master volume to 100 %.
    SetVolume100,
    /// SYS-09: `IAudioEndpointVolume::SetMute(true)` on render.
    MuteVolume,
    /// SYS-09: `IAudioEndpointVolume::SetMute(false)` on render.
    UnmuteVolume,
    /// SYS-10: `ShellExecuteW(sndvol.exe)` — opens the Volume Mixer UI.
    OpenVolumeMixer,
    /// SYS-11: `IPolicyConfig::SetDefaultEndpoint` for render output.
    SwitchAudioOutput,
    /// SYS-11: `IPolicyConfig::SetDefaultEndpoint` for capture input.
    SwitchAudioInput,
    /// SYS-12: `IAudioEndpointVolume::SetMute(toggled)` on capture.
    ToggleMicrophoneMute,
    /// SYS-13: HKCU camera consent-store toggle (`Allow`/`Deny`).
    ToggleCameraMute,
    /// SYS-14: `IShellDispatch4::ToggleDesktop` via `Shell.Application`.
    ShowDesktop,
    /// SYS-15: flips `AppsUseLightTheme` / `SystemUsesLightTheme`.
    ToggleSystemAppearance,
    /// SYS-15: forces dark (`AppsUseLightTheme = 0`).
    SetDarkMode,
    /// SYS-15: forces light (`AppsUseLightTheme = 1`).
    SetLightMode,
    /// SYS-15: dark when the local solar calc says night.
    EnableAutoDarkMode,
    /// SYS-16: `DisplayConfigSetDeviceInfo` with
    /// `DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE` toggled
    /// per display target.
    ToggleHdr,
    /// SYS-16: Auto HDR for games (24H2 `SET_HDR_STATE` packet;
    /// native reports unsupported on bindings without it).
    ToggleAutoHdr,
    /// SYS-17: CloudStore `BlueLightReductionState` blob toggle
    /// (field 0 present = on) + `RegSetValueExW`.
    ToggleNightLight,
    /// SYS-18: `SetVCPFeature(0x10)` / WMI brightness +10 %.
    BrightnessUp,
    /// SYS-18: `SetVCPFeature(0x10)` / WMI brightness -10 %.
    BrightnessDown,
    /// SYS-18: `SetVCPFeature(0x10)` to 0 %.
    SetBrightness0,
    /// SYS-18: `SetVCPFeature(0x10)` to 25 %.
    SetBrightness25,
    /// SYS-18: `SetVCPFeature(0x10)` to 50 %.
    SetBrightness50,
    /// SYS-18: `SetVCPFeature(0x10)` to 75 %.
    SetBrightness75,
    /// SYS-18: `SetVCPFeature(0x10)` to 100 %.
    SetBrightness100,
    /// SYS-19: `ShellExecuteW(shell:RecycleBinFolder)` — opens the bin.
    OpenRecycleBin,
    /// SYS-19: `SHEmptyRecycleBinW` (all drives). Destructive
    /// (Enter-to-confirm).
    EmptyRecycleBin,
    /// SYS-20: `CM_Request_Device_EjectW` on removable volumes.
    EjectAllDisks,
    /// SYS-21: `Explorer\Advanced Hidden` toggle + `SHChangeNotify`.
    ToggleHiddenFiles,
    /// SYS-21: `Explorer\Advanced HideFileExt` toggle + `SHChangeNotify`.
    ToggleFileExtensions,
    /// SYS-22: `EnumWindows` + `ShowWindow(SW_MINIMIZE)` except the
    /// frontmost window.
    HideAllApps,
    /// SYS-22: `EnumWindows` + `PostMessageW(WM_CLOSE)` except the
    /// frontmost window. Destructive (Enter-to-confirm).
    QuitAllApps,
    /// SYS-23: Wi-Fi radio toggle via `Radio::SetStateAsync` (WiFi).
    ToggleWifi,
    /// SYS-23: enumerate available networks via `WlanGetAvailableNetworkList`
    /// after `WlanScan` on the first interface.
    ListWifiNetworks,
    /// SYS-23: `WlanConnect` to the strongest profileable network.
    ConnectWifiNetwork,
    /// SYS-23: `WlanDisconnect` on the first interface.
    DisconnectWifi,
    /// SYS-24: Bluetooth radio toggle via `Radio::SetStateAsync`.
    ToggleBluetooth,
    /// SYS-24: open Bluetooth settings to connect a paired device
    /// (enumeration pairing not enabled; see the SYS-24 notes).
    ConnectBluetoothDevice,
    /// SYS-24: open Bluetooth settings to pair a new device.
    PairBluetoothDevice,
    /// SYS-25: airplane mode via `Radio::SetStateAsync` on all radios.
    ToggleAirplaneMode,
    /// SYS-26: dismiss notifications via the Notification Center
    /// settings surface (no public clear API; see the SYS-26 notes).
    DismissNotifications,
    /// SYS-26: toggle Do Not Disturb via the notifications settings
    /// surface (no public DND setter; see the SYS-26 notes).
    ToggleDoNotDisturb,
    /// SYS-27: `EmptyClipboard`. Destructive (Enter-to-confirm).
    EmptyClipboard,
    /// SYS-27: delete `%TEMP%` entries safely. Destructive
    /// (Enter-to-confirm).
    ClearTempFiles,
    /// SYS-28: `ShellExecuteW(taskmgr.exe)`.
    OpenTaskManager,
    /// SYS-28: kill `explorer.exe` and relaunch it via `ShellExecuteW`.
    /// Destructive (Enter-to-confirm).
    RestartExplorer,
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
            Self::VolumeUp => "volume-up",
            Self::VolumeDown => "volume-down",
            Self::SetVolume0 => "set-volume-0",
            Self::SetVolume25 => "set-volume-25",
            Self::SetVolume50 => "set-volume-50",
            Self::SetVolume75 => "set-volume-75",
            Self::SetVolume100 => "set-volume-100",
            Self::MuteVolume => "mute-volume",
            Self::UnmuteVolume => "unmute-volume",
            Self::OpenVolumeMixer => "open-volume-mixer",
            Self::SwitchAudioOutput => "switch-audio-output",
            Self::SwitchAudioInput => "switch-audio-input",
            Self::ToggleMicrophoneMute => "toggle-microphone-mute",
            Self::ToggleCameraMute => "toggle-camera-mute",
            Self::ShowDesktop => "show-desktop",
            Self::ToggleSystemAppearance => "toggle-system-appearance",
            Self::SetDarkMode => "set-dark-mode",
            Self::SetLightMode => "set-light-mode",
            Self::EnableAutoDarkMode => "enable-auto-dark-mode",
            Self::ToggleHdr => "toggle-hdr",
            Self::ToggleAutoHdr => "toggle-auto-hdr",
            Self::ToggleNightLight => "toggle-night-light",
            Self::BrightnessUp => "raise-brightness",
            Self::BrightnessDown => "lower-brightness",
            Self::SetBrightness0 => "set-brightness-0",
            Self::SetBrightness25 => "set-brightness-25",
            Self::SetBrightness50 => "set-brightness-50",
            Self::SetBrightness75 => "set-brightness-75",
            Self::SetBrightness100 => "set-brightness-100",
            Self::OpenRecycleBin => "open-recycle-bin",
            Self::EmptyRecycleBin => "empty-recycle-bin",
            Self::EjectAllDisks => "eject-all-disks",
            Self::ToggleHiddenFiles => "toggle-hidden-files",
            Self::ToggleFileExtensions => "toggle-file-extensions",
            Self::HideAllApps => "hide-all-apps",
            Self::QuitAllApps => "quit-all-apps",
            Self::ToggleWifi => "toggle-wifi",
            Self::ListWifiNetworks => "list-wi-fi-networks",
            Self::ConnectWifiNetwork => "connect-wi-fi-network",
            Self::DisconnectWifi => "disconnect-wi-fi",
            Self::ToggleBluetooth => "toggle-bluetooth",
            Self::ConnectBluetoothDevice => "connect-bluetooth-device",
            Self::PairBluetoothDevice => "pair-bluetooth-device",
            Self::ToggleAirplaneMode => "toggle-airplane-mode",
            Self::DismissNotifications => "dismiss-notifications",
            Self::ToggleDoNotDisturb => "toggle-do-not-disturb",
            Self::EmptyClipboard => "empty-clipboard",
            Self::ClearTempFiles => "clear-temp-files",
            Self::OpenTaskManager => "open-task-manager",
            Self::RestartExplorer => "restart-explorer",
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
            Self::VolumeUp => "Raise Volume",
            Self::VolumeDown => "Lower Volume",
            Self::SetVolume0 => "Set Volume 0%",
            Self::SetVolume25 => "Set Volume 25%",
            Self::SetVolume50 => "Set Volume 50%",
            Self::SetVolume75 => "Set Volume 75%",
            Self::SetVolume100 => "Set Volume 100%",
            Self::MuteVolume => "Mute Volume",
            Self::UnmuteVolume => "Unmute Volume",
            Self::OpenVolumeMixer => "Open Volume Mixer",
            Self::SwitchAudioOutput => "Switch Audio Output",
            Self::SwitchAudioInput => "Switch Audio Input",
            Self::ToggleMicrophoneMute => "Toggle Microphone Mute",
            Self::ToggleCameraMute => "Toggle Camera Mute",
            Self::ShowDesktop => "Show Desktop",
            Self::ToggleSystemAppearance => "Toggle System Appearance",
            Self::SetDarkMode => "Set Dark Mode",
            Self::SetLightMode => "Set Light Mode",
            Self::EnableAutoDarkMode => "Enable Auto Dark Mode",
            Self::ToggleHdr => "Toggle HDR",
            Self::ToggleAutoHdr => "Toggle Auto HDR",
            Self::ToggleNightLight => "Toggle Night Light",
            Self::BrightnessUp => "Raise Brightness",
            Self::BrightnessDown => "Lower Brightness",
            Self::SetBrightness0 => "Set Brightness 0%",
            Self::SetBrightness25 => "Set Brightness 25%",
            Self::SetBrightness50 => "Set Brightness 50%",
            Self::SetBrightness75 => "Set Brightness 75%",
            Self::SetBrightness100 => "Set Brightness 100%",
            Self::OpenRecycleBin => "Open Recycle Bin",
            Self::EmptyRecycleBin => "Empty Recycle Bin",
            Self::EjectAllDisks => "Eject All Disks",
            Self::ToggleHiddenFiles => "Toggle Hidden Files",
            Self::ToggleFileExtensions => "Toggle File Extensions",
            Self::HideAllApps => "Hide All Apps",
            Self::QuitAllApps => "Quit All Apps",
            Self::ToggleWifi => "Toggle Wi-Fi",
            Self::ListWifiNetworks => "List Wi-Fi Networks",
            Self::ConnectWifiNetwork => "Connect to Wi-Fi Network",
            Self::DisconnectWifi => "Disconnect from Wi-Fi",
            Self::ToggleBluetooth => "Toggle Bluetooth",
            Self::ConnectBluetoothDevice => "Connect Bluetooth Device",
            Self::PairBluetoothDevice => "Pair Bluetooth Device",
            Self::ToggleAirplaneMode => "Toggle Airplane Mode",
            Self::DismissNotifications => "Dismiss Notifications",
            Self::ToggleDoNotDisturb => "Toggle Do Not Disturb",
            Self::EmptyClipboard => "Empty Clipboard",
            Self::ClearTempFiles => "Clear Temp Files",
            Self::OpenTaskManager => "Open Task Manager",
            Self::RestartExplorer => "Restart Explorer",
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
            Self::VolumeUp
            | Self::VolumeDown
            | Self::SetVolume0
            | Self::SetVolume25
            | Self::SetVolume50
            | Self::SetVolume75
            | Self::SetVolume100
            | Self::MuteVolume
            | Self::UnmuteVolume
            | Self::OpenVolumeMixer
            | Self::SwitchAudioOutput
            | Self::SwitchAudioInput
            | Self::ToggleMicrophoneMute => "Audio",
            Self::ToggleCameraMute => "Capture",
            Self::ShowDesktop => "Windows",
            Self::ToggleSystemAppearance
            | Self::SetDarkMode
            | Self::SetLightMode
            | Self::EnableAutoDarkMode => "Personalization",
            Self::ToggleHdr | Self::ToggleAutoHdr => "Display",
            Self::ToggleNightLight => "Display",
            Self::BrightnessUp
            | Self::BrightnessDown
            | Self::SetBrightness0
            | Self::SetBrightness25
            | Self::SetBrightness50
            | Self::SetBrightness75
            | Self::SetBrightness100 => "Display",
            Self::OpenRecycleBin | Self::EmptyRecycleBin => "Files",
            Self::EjectAllDisks => "Storage",
            Self::ToggleHiddenFiles | Self::ToggleFileExtensions => "Files",
            Self::HideAllApps | Self::QuitAllApps => "Windows",
            Self::ToggleWifi
            | Self::ListWifiNetworks
            | Self::ConnectWifiNetwork
            | Self::DisconnectWifi => "Network",
            Self::ToggleBluetooth | Self::ConnectBluetoothDevice | Self::PairBluetoothDevice => {
                "Devices"
            }
            Self::ToggleAirplaneMode => "Network",
            Self::DismissNotifications | Self::ToggleDoNotDisturb => "Notifications",
            Self::EmptyClipboard => "Clipboard",
            Self::ClearTempFiles => "Storage",
            Self::OpenTaskManager => "Performance",
            Self::RestartExplorer => "System",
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
            Self::VolumeUp
            | Self::VolumeDown
            | Self::SetVolume0
            | Self::SetVolume25
            | Self::SetVolume50
            | Self::SetVolume75
            | Self::SetVolume100
            | Self::MuteVolume
            | Self::UnmuteVolume => "SYS-09",
            Self::OpenVolumeMixer => "SYS-10",
            Self::SwitchAudioOutput | Self::SwitchAudioInput => "SYS-11",
            Self::ToggleMicrophoneMute => "SYS-12",
            Self::ToggleCameraMute => "SYS-13",
            Self::ShowDesktop => "SYS-14",
            Self::ToggleSystemAppearance
            | Self::SetDarkMode
            | Self::SetLightMode
            | Self::EnableAutoDarkMode => "SYS-15",
            Self::ToggleHdr | Self::ToggleAutoHdr => "SYS-16",
            Self::ToggleNightLight => "SYS-17",
            Self::BrightnessUp
            | Self::BrightnessDown
            | Self::SetBrightness0
            | Self::SetBrightness25
            | Self::SetBrightness50
            | Self::SetBrightness75
            | Self::SetBrightness100 => "SYS-18",
            Self::OpenRecycleBin | Self::EmptyRecycleBin => "SYS-19",
            Self::EjectAllDisks => "SYS-20",
            Self::ToggleHiddenFiles | Self::ToggleFileExtensions => "SYS-21",
            Self::HideAllApps | Self::QuitAllApps => "SYS-22",
            Self::ToggleWifi
            | Self::ListWifiNetworks
            | Self::ConnectWifiNetwork
            | Self::DisconnectWifi => "SYS-23",
            Self::ToggleBluetooth | Self::ConnectBluetoothDevice | Self::PairBluetoothDevice => {
                "SYS-24"
            }
            Self::ToggleAirplaneMode => "SYS-25",
            Self::DismissNotifications | Self::ToggleDoNotDisturb => "SYS-26",
            Self::EmptyClipboard | Self::ClearTempFiles => "SYS-27",
            Self::OpenTaskManager | Self::RestartExplorer => "SYS-28",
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
            Self::VolumeUp => &[
                "raise volume",
                "volume up",
                "louder",
                "volume",
                "sound",
                "audio",
                "increase volume",
            ],
            Self::VolumeDown => &[
                "lower volume",
                "volume down",
                "quieter",
                "volume",
                "sound",
                "audio",
                "decrease volume",
            ],
            Self::SetVolume0 => &["set volume", "volume 0", "0%", "volume", "sound", "audio"],
            Self::SetVolume25 => &["set volume", "volume 25", "25%", "volume", "sound", "audio"],
            Self::SetVolume50 => &["set volume", "volume 50", "50%", "volume", "sound", "audio"],
            Self::SetVolume75 => &["set volume", "volume 75", "75%", "volume", "sound", "audio"],
            Self::SetVolume100 => &[
                "set volume",
                "volume 100",
                "100%",
                "max volume",
                "volume",
                "sound",
                "audio",
            ],
            Self::MuteVolume => &[
                "mute volume",
                "mute",
                "silence",
                "volume",
                "sound",
                "audio",
                "mute sound",
            ],
            Self::UnmuteVolume => &[
                "unmute volume",
                "unmute",
                "volume",
                "sound",
                "audio",
                "restore sound",
            ],
            Self::OpenVolumeMixer => &[
                "open volume mixer",
                "volume mixer",
                "mixer",
                "app volume",
                "per-app volume",
                "sound",
                "audio",
            ],
            Self::SwitchAudioOutput => &[
                "switch audio output",
                "switch audio",
                "switch output",
                "speakers",
                "headphones",
                "sound output",
                "audio device",
            ],
            Self::SwitchAudioInput => &[
                "switch audio input",
                "switch audio",
                "switch input",
                "microphone",
                "sound input",
                "audio device",
            ],
            Self::ToggleMicrophoneMute => &[
                "toggle microphone mute",
                "mic mute",
                "mute microphone",
                "mute mic",
                "microphone mute",
                "mic",
            ],
            Self::ToggleCameraMute => &[
                "toggle camera mute",
                "camera mute",
                "mute camera",
                "webcam",
                "camera",
                "webcam mute",
            ],
            Self::ShowDesktop => &[
                "show desktop",
                "minimize all",
                "desktop",
                "show desktop windows",
                "hide windows",
            ],
            Self::ToggleSystemAppearance => &[
                "toggle system appearance",
                "dark mode",
                "light mode",
                "theme",
                "appearance",
                "toggle theme",
            ],
            Self::SetDarkMode => &[
                "set dark mode",
                "dark",
                "dark mode",
                "theme",
                "enable dark mode",
            ],
            Self::SetLightMode => &[
                "set light mode",
                "light",
                "light mode",
                "theme",
                "enable light mode",
            ],
            Self::EnableAutoDarkMode => &[
                "enable auto dark mode",
                "auto dark mode",
                "sunrise",
                "sunset",
                "dark mode",
                "theme",
            ],
            Self::ToggleHdr => &[
                "toggle hdr",
                "hdr",
                "high dynamic range",
                "hdr on",
                "hdr off",
                "display",
                "monitor",
            ],
            Self::ToggleAutoHdr => &[
                "toggle auto hdr",
                "auto hdr",
                "hdr games",
                "hdr",
                "auto hdr games",
            ],
            Self::ToggleNightLight => &[
                "toggle night light",
                "night light",
                "blue light",
                "nightlight",
                "warm screen",
                "eye strain",
            ],
            Self::BrightnessUp => &[
                "raise brightness",
                "brightness up",
                "brighter",
                "brightness",
                "brighter screen",
                "display brightness",
            ],
            Self::BrightnessDown => &[
                "lower brightness",
                "brightness down",
                "dimmer",
                "brightness",
                "dim screen",
                "display brightness",
            ],
            Self::SetBrightness0 => &[
                "set brightness",
                "brightness 0",
                "0%",
                "brightness",
                "display",
            ],
            Self::SetBrightness25 => &[
                "set brightness",
                "brightness 25",
                "25%",
                "brightness",
                "display",
            ],
            Self::SetBrightness50 => &[
                "set brightness",
                "brightness 50",
                "50%",
                "brightness",
                "display",
            ],
            Self::SetBrightness75 => &[
                "set brightness",
                "brightness 75",
                "75%",
                "brightness",
                "display",
            ],
            Self::SetBrightness100 => &[
                "set brightness",
                "brightness 100",
                "100%",
                "max brightness",
                "brightness",
                "display",
            ],
            Self::OpenRecycleBin => &[
                "open recycle bin",
                "recycle bin",
                "trash",
                "bin",
                "open trash",
                "deleted files",
            ],
            Self::EmptyRecycleBin => &[
                "empty recycle bin",
                "recycle bin",
                "trash",
                "bin",
                "empty trash",
                "clear bin",
                "delete bin",
            ],
            Self::EjectAllDisks => &[
                "eject all disks",
                "eject",
                "usb",
                "remove disk",
                "safely remove",
                "eject usb",
            ],
            Self::ToggleHiddenFiles => &[
                "toggle hidden files",
                "hidden files",
                "hidden",
                "show hidden",
                "hide hidden",
                "dotfiles",
            ],
            Self::ToggleFileExtensions => &[
                "toggle file extensions",
                "file extensions",
                "extensions",
                "show extensions",
                "hide extensions",
                "extension",
            ],
            Self::HideAllApps => &[
                "hide all apps",
                "hide all windows",
                "minimize all",
                "hide windows",
                "minimize all apps",
            ],
            Self::QuitAllApps => &[
                "quit all apps",
                "close all apps",
                "quit all windows",
                "close all windows",
                "kill all apps",
            ],
            Self::ToggleWifi => &[
                "toggle wifi",
                "toggle wi-fi",
                "wifi",
                "wi-fi",
                "wireless",
                "network",
                "internet",
                "wifi radio",
            ],
            Self::ListWifiNetworks => &[
                "list wifi networks",
                "list wi-fi networks",
                "show wifi networks",
                "wifi networks",
                "available networks",
                "scan wifi",
                "wifi list",
                "network",
                "wifi",
            ],
            Self::ConnectWifiNetwork => &[
                "connect wifi",
                "connect to wifi",
                "connect wi-fi",
                "connect to wi-fi network",
                "wifi connect",
                "join wifi",
                "wifi network",
                "network",
                "wifi",
            ],
            Self::DisconnectWifi => &[
                "disconnect wifi",
                "disconnect wi-fi",
                "disconnect from wifi",
                "disconnect from wi-fi",
                "wifi disconnect",
                "wifi off",
                "network",
                "wifi",
            ],
            Self::ToggleBluetooth => &[
                "toggle bluetooth",
                "bluetooth",
                "bluetooth radio",
                "bluetooth toggle",
                "wireless bluetooth",
            ],
            Self::ConnectBluetoothDevice => &[
                "connect bluetooth",
                "connect bluetooth device",
                "bluetooth connect",
                "bluetooth device",
                "headphones",
                "bluetooth",
            ],
            Self::PairBluetoothDevice => &[
                "pair bluetooth",
                "pair bluetooth device",
                "bluetooth pair",
                "add bluetooth device",
                "bluetooth device",
                "headphones",
                "bluetooth",
                "pair",
            ],
            Self::ToggleAirplaneMode => &[
                "toggle airplane mode",
                "airplane mode",
                "flight mode",
                "airplane",
                "flight",
                "offline",
                "toggle flight mode",
            ],
            Self::DismissNotifications => &[
                "dismiss notifications",
                "clear notifications",
                "dismiss alerts",
                "clear alerts",
                "notifications",
                "alerts",
                "notification center",
            ],
            Self::ToggleDoNotDisturb => &[
                "toggle do not disturb",
                "do not disturb",
                "dnd",
                "focus assist",
                "focus",
                "notifications",
                "do not disturb mode",
            ],
            Self::EmptyClipboard => &[
                "empty clipboard",
                "clear clipboard",
                "clipboard",
                "clear clipboard history",
                "empty clipboard history",
                "clean clipboard",
            ],
            Self::ClearTempFiles => &[
                "clear temp files",
                "empty temp files",
                "temp files",
                "clean temp",
                "clean temp files",
                "temporary files",
                "clean",
                "temp",
            ],
            Self::OpenTaskManager => &[
                "open task manager",
                "task manager",
                "taskmgr",
                "performance",
                "processes",
            ],
            Self::RestartExplorer => &[
                "restart explorer",
                "restart windows explorer",
                "explorer restart",
                "restart taskbar",
                "explorer",
                "taskbar",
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
            Self::VolumeUp => &["louder", "volume up"],
            Self::VolumeDown => &["quieter", "volume down"],
            Self::SetVolume0 => &["volume 0"],
            Self::SetVolume25 => &["volume 25"],
            Self::SetVolume50 => &["volume 50"],
            Self::SetVolume75 => &["volume 75"],
            Self::SetVolume100 => &["max volume"],
            Self::MuteVolume => &["mute", "silence"],
            Self::UnmuteVolume => &["unmute"],
            Self::OpenVolumeMixer => &["mixer"],
            Self::SwitchAudioOutput => &["speakers", "headphones"],
            Self::SwitchAudioInput => &["microphone"],
            Self::ToggleMicrophoneMute => &["mic mute"],
            Self::ToggleCameraMute => &["webcam"],
            Self::ShowDesktop => &["desktop"],
            Self::ToggleSystemAppearance => &["theme"],
            Self::SetDarkMode => &["dark"],
            Self::SetLightMode => &["light"],
            Self::EnableAutoDarkMode => &["auto dark"],
            Self::ToggleHdr => &["hdr"],
            Self::ToggleAutoHdr => &["auto hdr"],
            Self::ToggleNightLight => &["blue light"],
            Self::BrightnessUp => &["brighter", "brightness up"],
            Self::BrightnessDown => &["dimmer", "brightness down"],
            Self::SetBrightness0 => &["brightness 0"],
            Self::SetBrightness25 => &["brightness 25"],
            Self::SetBrightness50 => &["brightness 50"],
            Self::SetBrightness75 => &["brightness 75"],
            Self::SetBrightness100 => &["max brightness"],
            Self::OpenRecycleBin => &["trash"],
            Self::EmptyRecycleBin => &["empty trash"],
            Self::EjectAllDisks => &["usb", "safely remove"],
            Self::ToggleHiddenFiles => &["hidden files"],
            Self::ToggleFileExtensions => &["extensions"],
            Self::HideAllApps => &["minimize all"],
            Self::QuitAllApps => &["close all"],
            Self::ToggleWifi => &["wifi", "wireless"],
            Self::ListWifiNetworks => &["wifi networks", "available networks"],
            Self::ConnectWifiNetwork => &["connect wifi"],
            Self::DisconnectWifi => &["disconnect wifi"],
            Self::ToggleBluetooth => &["bluetooth"],
            Self::ConnectBluetoothDevice => &["bluetooth device", "headphones"],
            Self::PairBluetoothDevice => &["pair bluetooth", "add bluetooth device"],
            Self::ToggleAirplaneMode => &["airplane mode", "flight mode"],
            Self::DismissNotifications => &["clear notifications", "notifications"],
            Self::ToggleDoNotDisturb => &["do not disturb", "dnd", "focus assist"],
            Self::EmptyClipboard => &["empty clipboard", "clear clipboard"],
            Self::ClearTempFiles => &["temp files", "clean temp"],
            Self::OpenTaskManager => &["task manager"],
            Self::RestartExplorer => &["explorer restart", "restart explorer"],
        };
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    /// Whether the command needs Enter-to-confirm (SYS-04 trio,
    /// SYS-19 Empty Recycle Bin, SYS-22 Quit All Apps, SYS-27
    /// Empty Clipboard + Clear Temp Files, SYS-28 Restart Explorer).
    pub fn is_destructive(self) -> bool {
        matches!(
            self,
            Self::Restart
                | Self::ShutDown
                | Self::LogOut
                | Self::EmptyRecycleBin
                | Self::QuitAllApps
                | Self::EmptyClipboard
                | Self::ClearTempFiles
                | Self::RestartExplorer
        )
    }

    /// Lowercase comparison tokens for [`matches_query`].
    pub fn match_terms(self) -> Vec<String> {
        let mut terms = vec![self.title().to_ascii_lowercase()];
        terms.extend(self.keywords());
        terms.extend(self.aliases());
        terms
    }

    /// Maps a preset percent to its catalog command.
    pub fn set_volume_for(percent: u8) -> Option<SystemCommand> {
        match percent {
            0 => Some(Self::SetVolume0),
            25 => Some(Self::SetVolume25),
            50 => Some(Self::SetVolume50),
            75 => Some(Self::SetVolume75),
            100 => Some(Self::SetVolume100),
            _ => None,
        }
    }

    /// Maps a brightness preset percent to its catalog command.
    pub fn set_brightness_for(percent: u8) -> Option<SystemCommand> {
        match percent {
            0 => Some(Self::SetBrightness0),
            25 => Some(Self::SetBrightness25),
            50 => Some(Self::SetBrightness50),
            75 => Some(Self::SetBrightness75),
            100 => Some(Self::SetBrightness100),
            _ => None,
        }
    }

    /// `SYS-18` preset level (`Some(0 | 25 | 50 | 75 | 100)`), else `None`.
    pub fn brightness_percent(self) -> Option<u8> {
        match self {
            Self::SetBrightness0 => Some(0),
            Self::SetBrightness25 => Some(25),
            Self::SetBrightness50 => Some(50),
            Self::SetBrightness75 => Some(75),
            Self::SetBrightness100 => Some(100),
            _ => None,
        }
    }

    /// `SYS-09` preset level (`Some(0 | 25 | 50 | 75 | 100)`), else `None`.
    pub fn volume_percent(self) -> Option<u8> {
        match self {
            Self::SetVolume0 => Some(0),
            Self::SetVolume25 => Some(25),
            Self::SetVolume50 => Some(50),
            Self::SetVolume75 => Some(75),
            Self::SetVolume100 => Some(100),
            _ => None,
        }
    }

    /// Layer target for mixer routing (`SYS-10`).
    pub fn is_audio_system(self) -> bool {
        matches!(
            self,
            Self::VolumeUp
                | Self::VolumeDown
                | Self::SetVolume0
                | Self::SetVolume25
                | Self::SetVolume50
                | Self::SetVolume75
                | Self::SetVolume100
                | Self::MuteVolume
                | Self::UnmuteVolume
                | Self::OpenVolumeMixer
                | Self::SwitchAudioOutput
                | Self::SwitchAudioInput
                | Self::ToggleMicrophoneMute
        )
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
        SystemCommand::VolumeUp,
        SystemCommand::VolumeDown,
        SystemCommand::SetVolume0,
        SystemCommand::SetVolume25,
        SystemCommand::SetVolume50,
        SystemCommand::SetVolume75,
        SystemCommand::SetVolume100,
        SystemCommand::MuteVolume,
        SystemCommand::UnmuteVolume,
        SystemCommand::OpenVolumeMixer,
        SystemCommand::SwitchAudioOutput,
        SystemCommand::SwitchAudioInput,
        SystemCommand::ToggleMicrophoneMute,
        SystemCommand::ToggleCameraMute,
        SystemCommand::ShowDesktop,
        SystemCommand::ToggleSystemAppearance,
        SystemCommand::SetDarkMode,
        SystemCommand::SetLightMode,
        SystemCommand::EnableAutoDarkMode,
        SystemCommand::ToggleHdr,
        SystemCommand::ToggleAutoHdr,
        SystemCommand::ToggleNightLight,
        SystemCommand::BrightnessUp,
        SystemCommand::BrightnessDown,
        SystemCommand::SetBrightness0,
        SystemCommand::SetBrightness25,
        SystemCommand::SetBrightness50,
        SystemCommand::SetBrightness75,
        SystemCommand::SetBrightness100,
        SystemCommand::OpenRecycleBin,
        SystemCommand::EmptyRecycleBin,
        SystemCommand::EjectAllDisks,
        SystemCommand::ToggleHiddenFiles,
        SystemCommand::ToggleFileExtensions,
        SystemCommand::HideAllApps,
        SystemCommand::QuitAllApps,
        SystemCommand::ToggleWifi,
        SystemCommand::ListWifiNetworks,
        SystemCommand::ConnectWifiNetwork,
        SystemCommand::DisconnectWifi,
        SystemCommand::ToggleBluetooth,
        SystemCommand::ConnectBluetoothDevice,
        SystemCommand::PairBluetoothDevice,
        SystemCommand::ToggleAirplaneMode,
        SystemCommand::DismissNotifications,
        SystemCommand::ToggleDoNotDisturb,
        SystemCommand::EmptyClipboard,
        SystemCommand::ClearTempFiles,
        SystemCommand::OpenTaskManager,
        SystemCommand::RestartExplorer,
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
        SystemCommand::VolumeUp => (0.70, 0.05),
        SystemCommand::VolumeDown => (0.70, 0.05),
        SystemCommand::SetVolume0 => (0.10, 0.01),
        SystemCommand::SetVolume25 => (0.10, 0.01),
        SystemCommand::SetVolume50 => (0.10, 0.01),
        SystemCommand::SetVolume75 => (0.10, 0.01),
        SystemCommand::SetVolume100 => (0.10, 0.01),
        SystemCommand::MuteVolume => (0.50, 0.04),
        SystemCommand::UnmuteVolume => (0.20, 0.02),
        SystemCommand::OpenVolumeMixer => (0.25, 0.03),
        SystemCommand::SwitchAudioOutput => (0.15, 0.02),
        SystemCommand::SwitchAudioInput => (0.15, 0.02),
        SystemCommand::ToggleMicrophoneMute => (0.25, 0.03),
        SystemCommand::ToggleCameraMute => (0.20, 0.03),
        SystemCommand::ShowDesktop => (0.30, 0.04),
        SystemCommand::ToggleSystemAppearance => (0.25, 0.03),
        SystemCommand::SetDarkMode => (0.15, 0.02),
        SystemCommand::SetLightMode => (0.15, 0.02),
        SystemCommand::EnableAutoDarkMode => (0.08, 0.01),
        SystemCommand::ToggleHdr => (0.35, 0.04),
        SystemCommand::ToggleAutoHdr => (0.08, 0.01),
        SystemCommand::ToggleNightLight => (0.30, 0.04),
        SystemCommand::BrightnessUp => (0.35, 0.04),
        SystemCommand::BrightnessDown => (0.35, 0.04),
        SystemCommand::SetBrightness0 => (0.10, 0.01),
        SystemCommand::SetBrightness25 => (0.10, 0.01),
        SystemCommand::SetBrightness50 => (0.10, 0.01),
        SystemCommand::SetBrightness75 => (0.10, 0.01),
        SystemCommand::SetBrightness100 => (0.10, 0.01),
        SystemCommand::OpenRecycleBin => (0.30, 0.04),
        SystemCommand::EmptyRecycleBin => (0.20, 0.02),
        SystemCommand::EjectAllDisks => (0.15, 0.02),
        SystemCommand::ToggleHiddenFiles => (0.20, 0.03),
        SystemCommand::ToggleFileExtensions => (0.20, 0.03),
        SystemCommand::HideAllApps => (0.20, 0.03),
        SystemCommand::QuitAllApps => (0.15, 0.02),
        SystemCommand::ToggleWifi => (0.50, 0.05),
        SystemCommand::ListWifiNetworks => (0.20, 0.02),
        SystemCommand::ConnectWifiNetwork => (0.25, 0.03),
        SystemCommand::DisconnectWifi => (0.15, 0.02),
        SystemCommand::ToggleBluetooth => (0.45, 0.05),
        SystemCommand::ConnectBluetoothDevice => (0.20, 0.02),
        SystemCommand::PairBluetoothDevice => (0.20, 0.02),
        SystemCommand::ToggleAirplaneMode => (0.30, 0.03),
        SystemCommand::DismissNotifications => (0.30, 0.03),
        SystemCommand::ToggleDoNotDisturb => (0.35, 0.04),
        SystemCommand::EmptyClipboard => (0.20, 0.03),
        SystemCommand::ClearTempFiles => (0.20, 0.03),
        SystemCommand::OpenTaskManager => (0.40, 0.04),
        SystemCommand::RestartExplorer => (0.20, 0.02),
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
        SystemCommand::VolumeUp => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMasterVolumeLevelScalar",
            "endpoint=eRender role=eConsole level_scalar=step(current,+10%)",
        )],
        SystemCommand::VolumeDown => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMasterVolumeLevelScalar",
            "endpoint=eRender role=eConsole level_scalar=step(current,-10%)",
        )],
        SystemCommand::SetVolume0 => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMasterVolumeLevelScalar",
            "endpoint=eRender role=eConsole level_percent=0",
        )],
        SystemCommand::SetVolume25 => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMasterVolumeLevelScalar",
            "endpoint=eRender role=eConsole level_percent=25",
        )],
        SystemCommand::SetVolume50 => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMasterVolumeLevelScalar",
            "endpoint=eRender role=eConsole level_percent=50",
        )],
        SystemCommand::SetVolume75 => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMasterVolumeLevelScalar",
            "endpoint=eRender role=eConsole level_percent=75",
        )],
        SystemCommand::SetVolume100 => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMasterVolumeLevelScalar",
            "endpoint=eRender role=eConsole level_percent=100",
        )],
        SystemCommand::MuteVolume => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMute",
            "endpoint=eRender role=eConsole muted=true",
        )],
        SystemCommand::UnmuteVolume => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMute",
            "endpoint=eRender role=eConsole muted=false",
        )],
        SystemCommand::OpenVolumeMixer => vec![SideEffect::new(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=\"sndvol.exe\" parameters=\"\" directory=NULL show=SW_SHOWNORMAL",
        )],
        SystemCommand::SwitchAudioOutput => vec![SideEffect::new(
            "IPolicyConfig::SetDefaultEndpoint",
            "flow=eRender role=eConsole device_id=enumerate(IMMDeviceEnumerator::EnumAudioEndpoints)",
        )],
        SystemCommand::SwitchAudioInput => vec![SideEffect::new(
            "IPolicyConfig::SetDefaultEndpoint",
            "flow=eCapture role=eConsole device_id=enumerate(IMMDeviceEnumerator::EnumAudioEndpoints)",
        )],
        SystemCommand::ToggleMicrophoneMute => vec![SideEffect::new(
            "IAudioEndpointVolume::SetMute",
            "endpoint=eCapture role=eConsole muted=toggle(GetMute)",
        )],
        SystemCommand::ToggleCameraMute => vec![SideEffect::new(
            "RegSetValueExW",
            r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam valueName=Value type=REG_SZ data=toggle(Allow|Deny)",
        )],
        SystemCommand::ShowDesktop => vec![SideEffect::new(
            "IShellDispatch4::ToggleDesktop",
            "progId=Shell.Application",
        )],
        SystemCommand::ToggleSystemAppearance => vec![
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=AppsUseLightTheme type=REG_DWORD data=toggle",
            ),
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=SystemUsesLightTheme type=REG_DWORD data=toggle",
            ),
            SideEffect::new(
                "SendMessageTimeoutW",
                "hwnd=HWND_BROADCAST msg=WM_SETTINGCHANGE wparam=0 lparam=\"ImmersiveColorSet\" flags=SMTO_ABORTIFHUNG",
            ),
        ],
        SystemCommand::SetDarkMode => vec![
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=AppsUseLightTheme type=REG_DWORD data=0",
            ),
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=SystemUsesLightTheme type=REG_DWORD data=0",
            ),
            SideEffect::new(
                "SendMessageTimeoutW",
                "hwnd=HWND_BROADCAST msg=WM_SETTINGCHANGE wparam=0 lparam=\"ImmersiveColorSet\" flags=SMTO_ABORTIFHUNG",
            ),
        ],
        SystemCommand::SetLightMode => vec![
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=AppsUseLightTheme type=REG_DWORD data=1",
            ),
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=SystemUsesLightTheme type=REG_DWORD data=1",
            ),
            SideEffect::new(
                "SendMessageTimeoutW",
                "hwnd=HWND_BROADCAST msg=WM_SETTINGCHANGE wparam=0 lparam=\"ImmersiveColorSet\" flags=SMTO_ABORTIFHUNG",
            ),
        ],
        SystemCommand::EnableAutoDarkMode => vec![
            SideEffect::new(
                "SunCalendar::desired_dark",
                "source=NOAA solar sunrise/sunset utc_offset_minutes=local lat_lon=ZUG_LAT/ZUG_LON",
            ),
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=AppsUseLightTheme type=REG_DWORD data=auto(solar)",
            ),
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Themes\Personalize valueName=SystemUsesLightTheme type=REG_DWORD data=auto(solar)",
            ),
            SideEffect::new(
                "SendMessageTimeoutW",
                "hwnd=HWND_BROADCAST msg=WM_SETTINGCHANGE wparam=0 lparam=\"ImmersiveColorSet\" flags=SMTO_ABORTIFHUNG",
            ),
        ],
        SystemCommand::ToggleHdr => vec![SideEffect::new(
            "DisplayConfigSetDeviceInfo",
            "type=DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE operation=toggle state=enableAdvancedColor 24H2-type=DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE",
        )],
        SystemCommand::ToggleAutoHdr => vec![SideEffect::new(
            "DisplayConfigSetDeviceInfo",
            "type=DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE operation=toggle autoHdr=toggle(0|1)",
        )],
        SystemCommand::ToggleNightLight => vec![SideEffect::new(
            "RegSetValueExW",
            r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate valueName=Data type=REG_BINARY data=BlueLightReductionState blob toggle(field0 int32 0 present=on, cause manual, filetime=now, envelope timestamp advanced)",
        )],
        SystemCommand::BrightnessUp => vec![SideEffect::new(
            "SetVCPFeature",
            "vcpCode=0x10 monitor=physical step(current,+10%) fallback=WmiMonitorBrightnessMethods",
        )],
        SystemCommand::BrightnessDown => vec![SideEffect::new(
            "SetVCPFeature",
            "vcpCode=0x10 monitor=physical step(current,-10%) fallback=WmiMonitorBrightnessMethods",
        )],
        SystemCommand::SetBrightness0 => vec![SideEffect::new(
            "SetVCPFeature",
            "vcpCode=0x10 monitor=physical level_percent=0 fallback=WmiMonitorBrightnessMethods",
        )],
        SystemCommand::SetBrightness25 => vec![SideEffect::new(
            "SetVCPFeature",
            "vcpCode=0x10 monitor=physical level_percent=25 fallback=WmiMonitorBrightnessMethods",
        )],
        SystemCommand::SetBrightness50 => vec![SideEffect::new(
            "SetVCPFeature",
            "vcpCode=0x10 monitor=physical level_percent=50 fallback=WmiMonitorBrightnessMethods",
        )],
        SystemCommand::SetBrightness75 => vec![SideEffect::new(
            "SetVCPFeature",
            "vcpCode=0x10 monitor=physical level_percent=75 fallback=WmiMonitorBrightnessMethods",
        )],
        SystemCommand::SetBrightness100 => vec![SideEffect::new(
            "SetVCPFeature",
            "vcpCode=0x10 monitor=physical level_percent=100 fallback=WmiMonitorBrightnessMethods",
        )],
        SystemCommand::OpenRecycleBin => vec![SideEffect::new(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=shell:RecycleBinFolder parameters empty directory=NULL show=SW_SHOWNORMAL",
        )],
        SystemCommand::EmptyRecycleBin => vec![SideEffect::new(
            "SHEmptyRecycleBinW",
            "hwnd=NULL lpRootPath=NULL(all drives) flags=0(no SHERB_NOCONFIRMATION)",
        )],
        SystemCommand::EjectAllDisks => vec![SideEffect::new(
            "CM_Request_Device_EjectW",
            "volumes=enumerate(GetLogicalDrives, GetDriveTypeW=DRIVE_REMOVABLE) devnode=CM_Locate_DevNode(USBSTOR)",
        )],
        SystemCommand::ToggleHiddenFiles => vec![
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced valueName=Hidden type=REG_DWORD data=toggle(1|2)",
            ),
            SideEffect::new(
                "SHChangeNotify",
                "event=SHCNE_ASSOCCHANGED flags=SHCNF_IDLIST pidl=NULL psz=NULL",
            ),
        ],
        SystemCommand::ToggleFileExtensions => vec![
            SideEffect::new(
                "RegSetValueExW",
                r"hKey=HKEY_CURRENT_USER subKey=Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced valueName=HideFileExt type=REG_DWORD data=toggle(0|1)",
            ),
            SideEffect::new(
                "SHChangeNotify",
                "event=SHCNE_ASSOCCHANGED flags=SHCNF_IDLIST pidl=NULL psz=NULL",
            ),
        ],
        SystemCommand::HideAllApps => vec![SideEffect::new(
            "ShowWindow",
            "windows=EnumWindows visible-except-frontmost-not-self-not-shell cmd=SW_MINIMIZE",
        )],
        SystemCommand::QuitAllApps => vec![SideEffect::new(
            "PostMessageW",
            "msg=WM_CLOSE windows=EnumWindows visible-except-frontmost-not-self-not-shell",
        )],
        SystemCommand::ToggleWifi => vec![SideEffect::new(
            "Radio::SetStateAsync",
            "kind=WiFi action=toggle state=toggle(GetState)",
        )],
        SystemCommand::ListWifiNetworks => vec![
            SideEffect::new(
                "WlanOpenHandle",
                "clientVersion=2 desiredAccess=WLAN_ENUMERATE|WLAN_EXECUTE|WLAN_UPDATE_DATA_SCAN",
            ),
            SideEffect::new(
                "WlanScan",
                "interface=enumerate(WlanEnumInterfaces) ssid=NULL bssid=NULL",
            ),
            SideEffect::new(
                "WlanGetAvailableNetworkList",
                "interface=enumerate(WlanEnumInterfaces) flags=0 profile=enumerate(available)",
            ),
        ],
        SystemCommand::ConnectWifiNetwork => vec![
            SideEffect::new(
                "WlanOpenHandle",
                "clientVersion=2 desiredAccess=WLAN_ENUMERATE|WLAN_EXECUTE|WLAN_UPDATE_DATA_SCAN",
            ),
            SideEffect::new(
                "WlanConnect",
                "interface=enumerate(WlanEnumInterfaces) profile=strongest(WlanGetAvailableNetworkList) mode=profile dot11BssType=infrastructure",
            ),
        ],
        SystemCommand::DisconnectWifi => vec![
            SideEffect::new(
                "WlanOpenHandle",
                "clientVersion=2 desiredAccess=WLAN_ENUMERATE|WLAN_EXECUTE|WLAN_UPDATE_DATA_SCAN",
            ),
            SideEffect::new(
                "WlanDisconnect",
                "interface=enumerate(WlanEnumInterfaces)",
            ),
        ],
        SystemCommand::ToggleBluetooth => vec![SideEffect::new(
            "Radio::SetStateAsync",
            "kind=Bluetooth action=toggle state=toggle(GetState)",
        )],
        SystemCommand::ConnectBluetoothDevice => vec![SideEffect::new(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=ms-settings:bluetooth parameters empty directory=NULL show=SW_SHOWNORMAL action=connect",
        )],
        SystemCommand::PairBluetoothDevice => vec![SideEffect::new(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=ms-settings:bluetooth parameters empty directory=NULL show=SW_SHOWNORMAL action=pair",
        )],
        SystemCommand::ToggleAirplaneMode => vec![SideEffect::new(
            "Radio::SetStateAsync",
            "kind=allRadios action=toggle_airplane airplaneMode=toggle(all radios Off/On)",
        )],
        SystemCommand::DismissNotifications => vec![SideEffect::new(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=ms-settings:notifications parameters empty directory=NULL show=SW_SHOWNORMAL action=dismiss",
        )],
        SystemCommand::ToggleDoNotDisturb => vec![SideEffect::new(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=ms-settings:notifications parameters empty directory=NULL show=SW_SHOWNORMAL action=toggle_dnd",
        )],
        SystemCommand::EmptyClipboard => vec![SideEffect::new(
            "EmptyClipboard",
            "owner=current process(GetCurrentProcess) source=system clipboard",
        )],
        SystemCommand::ClearTempFiles => vec![SideEffect::new(
            "DeleteFileW/RemoveDirectoryW",
            "directory=GetTempPathW(%TEMP%) canonicalize=GetFullPathNameW validate=abs+non-root+non-system+non-profile scope=entries-only recursive=false skip-reparse=true skip-on-error=true",
        )],
        SystemCommand::OpenTaskManager => vec![SideEffect::new(
            "ShellExecuteW",
            "hwnd=NULL operation=open file=taskmgr.exe parameters empty directory=NULL show=SW_SHOWNORMAL",
        )],
        SystemCommand::RestartExplorer => vec![
            SideEffect::new(
                "TerminateProcess",
                "process=explorer.exe signal=TerminateProcess pid=enumerate(CreateToolhelp32Snapshot, Process32First/Next) validate=image(%SystemRoot%\\explorer.exe)+session wait=WaitForSingleObject",
            ),
            SideEffect::new(
                "ShellExecuteW",
                "hwnd=NULL operation=open file=%SystemRoot%\\explorer.exe parameters empty directory=NULL show=SW_SHOWNORMAL",
            ),
        ],
    }
    // Placeholder anchor replaced below
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_is_complete_and_unique() {
        let all = catalog();
        assert_eq!(all.len(), 64);
        assert_eq!(catalog_len(), 64);
        let ids: HashSet<&str> = all.iter().map(|c| c.id()).collect();
        assert_eq!(ids.len(), 64, "ids must be unique");
        let titles: HashSet<&str> = all.iter().map(|c| c.title()).collect();
        assert_eq!(titles.len(), 64, "titles must be unique");
        // Every SYS id is covered.
        let sys: HashSet<&str> = all.iter().map(|c| c.sys_id()).collect();
        for id in [
            "SYS-01", "SYS-02", "SYS-03", "SYS-04", "SYS-05", "SYS-06", "SYS-07", "SYS-08",
            "SYS-09", "SYS-10", "SYS-11", "SYS-12", "SYS-13", "SYS-14", "SYS-15", "SYS-16",
            "SYS-17", "SYS-18", "SYS-19", "SYS-20", "SYS-21", "SYS-22", "SYS-23", "SYS-24",
            "SYS-25", "SYS-26", "SYS-27", "SYS-28",
        ] {
            assert!(sys.contains(id), "missing {id}");
        }
        // SYS-04 carries three commands, SYS-08 carries five, SYS-09
        // carries nine (raise/lower, 5 presets, mute, unmute), SYS-18
        // carries seven (raise/lower + 5 presets), SYS-15 carries four.
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-04").count(), 3);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-08").count(), 5);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-09").count(), 9);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-15").count(), 4);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-16").count(), 2);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-18").count(), 7);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-19").count(), 2);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-21").count(), 2);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-22").count(), 2);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-23").count(), 4);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-24").count(), 3);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-25").count(), 1);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-26").count(), 2);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-27").count(), 2);
        assert_eq!(all.iter().filter(|c| c.sys_id() == "SYS-28").count(), 2);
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
    fn destructive_set_is_the_sys04_trio_plus_empty_and_quit() {
        let destructive: Vec<SystemCommand> = catalog()
            .into_iter()
            .filter(|c| c.is_destructive())
            .collect();
        assert_eq!(
            destructive,
            vec![
                SystemCommand::Restart,
                SystemCommand::ShutDown,
                SystemCommand::LogOut,
                SystemCommand::EmptyRecycleBin,
                SystemCommand::QuitAllApps,
                SystemCommand::EmptyClipboard,
                SystemCommand::ClearTempFiles,
                SystemCommand::RestartExplorer,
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
            ("sound", SystemCommand::VolumeUp),
            ("audio", SystemCommand::VolumeDown),
            ("louder", SystemCommand::VolumeUp),
            ("quieter", SystemCommand::VolumeDown),
            ("mixer", SystemCommand::OpenVolumeMixer),
            ("app volume", SystemCommand::OpenVolumeMixer),
            ("speakers", SystemCommand::SwitchAudioOutput),
            ("headphones", SystemCommand::SwitchAudioOutput),
            ("mic mute", SystemCommand::ToggleMicrophoneMute),
            ("microphone", SystemCommand::SwitchAudioInput),
            ("webcam", SystemCommand::ToggleCameraMute),
            ("desktop", SystemCommand::ShowDesktop),
            ("dark mode", SystemCommand::SetDarkMode),
            ("light mode", SystemCommand::SetLightMode),
            ("theme", SystemCommand::ToggleSystemAppearance),
            ("hdr", SystemCommand::ToggleHdr),
            ("auto hdr", SystemCommand::ToggleAutoHdr),
            ("blue light", SystemCommand::ToggleNightLight),
            ("brighter", SystemCommand::BrightnessUp),
            ("dimmer", SystemCommand::BrightnessDown),
            ("brightness 50", SystemCommand::SetBrightness50),
            ("trash", SystemCommand::OpenRecycleBin),
            ("empty trash", SystemCommand::EmptyRecycleBin),
            ("usb", SystemCommand::EjectAllDisks),
            ("safely remove", SystemCommand::EjectAllDisks),
            ("hidden files", SystemCommand::ToggleHiddenFiles),
            ("extensions", SystemCommand::ToggleFileExtensions),
            ("minimize all", SystemCommand::HideAllApps),
            ("close all", SystemCommand::QuitAllApps),
            ("wifi", SystemCommand::ToggleWifi),
            ("wi-fi", SystemCommand::ToggleWifi),
            ("wireless", SystemCommand::ToggleWifi),
            ("bluetooth", SystemCommand::ToggleBluetooth),
            ("headphones", SystemCommand::ConnectBluetoothDevice),
            ("pair bluetooth", SystemCommand::PairBluetoothDevice),
            ("flight mode", SystemCommand::ToggleAirplaneMode),
            ("airplane", SystemCommand::ToggleAirplaneMode),
            ("focus assist", SystemCommand::ToggleDoNotDisturb),
            ("dnd", SystemCommand::ToggleDoNotDisturb),
            ("clipboard", SystemCommand::EmptyClipboard),
            ("empty clipboard", SystemCommand::EmptyClipboard),
            ("clean", SystemCommand::ClearTempFiles),
            ("temp files", SystemCommand::ClearTempFiles),
            ("task manager", SystemCommand::OpenTaskManager),
            ("explorer restart", SystemCommand::RestartExplorer),
            ("restart explorer", SystemCommand::RestartExplorer),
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
        assert_eq!(items.len(), 64);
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
            ("louder", "volume-up"),
            ("quieter", "volume-down"),
            ("mixer", "open-volume-mixer"),
            ("speakers", "switch-audio-output"),
            ("mic mute", "toggle-microphone-mute"),
            ("webcam", "toggle-camera-mute"),
            ("show desktop", "show-desktop"),
            ("toggle system appearance", "toggle-system-appearance"),
            ("toggle hdr", "toggle-hdr"),
            ("toggle auto hdr", "toggle-auto-hdr"),
            ("blue light", "toggle-night-light"),
            ("brighter", "raise-brightness"),
            ("dimmer", "lower-brightness"),
            ("brightness 50", "set-brightness-50"),
            ("open recycle bin", "open-recycle-bin"),
            ("empty trash", "empty-recycle-bin"),
            ("safely remove", "eject-all-disks"),
            ("hidden files", "toggle-hidden-files"),
            ("extensions", "toggle-file-extensions"),
            ("hide all apps", "hide-all-apps"),
            ("quit all apps", "quit-all-apps"),
            ("toggle wifi", "toggle-wifi"),
            ("wifi", "toggle-wifi"),
            ("wi-fi", "toggle-wifi"),
            ("toggle bluetooth", "toggle-bluetooth"),
            ("bluetooth", "toggle-bluetooth"),
            ("pair bluetooth", "pair-bluetooth-device"),
            ("flight mode", "toggle-airplane-mode"),
            ("airplane mode", "toggle-airplane-mode"),
            ("do not disturb", "toggle-do-not-disturb"),
            ("focus assist", "toggle-do-not-disturb"),
            ("empty clipboard", "empty-clipboard"),
            ("clear clipboard", "empty-clipboard"),
            ("temp files", "clear-temp-files"),
            ("clean temp files", "clear-temp-files"),
            ("task manager", "open-task-manager"),
            ("restart explorer", "restart-explorer"),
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
        // SYS-09..15 plans name the exact Win32 seam.
        assert!(plan_effects(SystemCommand::VolumeUp)[0]
            .detail
            .contains("eRender"));
        assert!(plan_effects(SystemCommand::VolumeDown)[0]
            .detail
            .contains("step(current,-10%)"));
        for preset in [0u8, 25, 50, 75, 100] {
            let command = SystemCommand::set_volume_for(preset).expect("preset");
            assert_eq!(command.volume_percent(), Some(preset));
            assert!(plan_effects(command)[0]
                .detail
                .contains(&format!("level_percent={preset}")));
        }
        assert!(plan_effects(SystemCommand::MuteVolume)[0]
            .detail
            .contains("muted=true"));
        assert!(plan_effects(SystemCommand::UnmuteVolume)[0]
            .detail
            .contains("muted=false"));
        assert_eq!(
            plan_effects(SystemCommand::OpenVolumeMixer)[0].api,
            "ShellExecuteW"
        );
        assert!(plan_effects(SystemCommand::OpenVolumeMixer)[0]
            .detail
            .contains("sndvol.exe"));
        assert_eq!(
            plan_effects(SystemCommand::SwitchAudioOutput)[0].api,
            "IPolicyConfig::SetDefaultEndpoint"
        );
        assert!(plan_effects(SystemCommand::SwitchAudioInput)[0]
            .detail
            .contains("eCapture"));
        assert!(plan_effects(SystemCommand::ToggleMicrophoneMute)[0]
            .detail
            .contains("eCapture"));
        assert!(plan_effects(SystemCommand::ToggleCameraMute)[0]
            .detail
            .contains("ConsentStore"));
        assert!(plan_effects(SystemCommand::ToggleCameraMute)[0]
            .detail
            .contains("webcam"));
        assert_eq!(
            plan_effects(SystemCommand::ShowDesktop)[0].api,
            "IShellDispatch4::ToggleDesktop"
        );
        // Appearance family: two registry writes + broadcast each.
        assert_eq!(plan_effects(SystemCommand::ToggleSystemAppearance).len(), 3);
        assert!(plan_effects(SystemCommand::ToggleSystemAppearance)[2]
            .detail
            .contains("ImmersiveColorSet"));
        assert!(plan_effects(SystemCommand::SetDarkMode)[0]
            .detail
            .contains("data=0"));
        assert!(plan_effects(SystemCommand::SetLightMode)[0]
            .detail
            .contains("data=1"));
        assert_eq!(plan_effects(SystemCommand::EnableAutoDarkMode).len(), 4);
        // Non-presets and non-volume commands map to nothing.
        assert_eq!(SystemCommand::set_volume_for(30), None);
        assert_eq!(SystemCommand::set_brightness_for(30), None);
        assert_eq!(SystemCommand::VolumeUp.volume_percent(), None);
        assert_eq!(SystemCommand::ToggleCameraMute.volume_percent(), None);
        // SYS-16..22 plans name the exact Win32 seam.
        assert_eq!(
            plan_effects(SystemCommand::ToggleHdr)[0].api,
            "DisplayConfigSetDeviceInfo"
        );
        assert!(plan_effects(SystemCommand::ToggleHdr)[0]
            .detail
            .contains("SET_ADVANCED_COLOR_STATE"));
        assert!(plan_effects(SystemCommand::ToggleAutoHdr)[0]
            .detail
            .contains("SET_HDR_STATE"));
        assert!(plan_effects(SystemCommand::ToggleNightLight)[0]
            .detail
            .contains("BlueLightReductionState"));
        assert!(plan_effects(SystemCommand::BrightnessUp)[0]
            .detail
            .contains("0x10"));
        assert!(plan_effects(SystemCommand::BrightnessUp)[0]
            .detail
            .contains("step(current,+10%)"));
        for preset in [0u8, 25, 50, 75, 100] {
            let command = SystemCommand::set_brightness_for(preset).expect("preset");
            assert_eq!(command.brightness_percent(), Some(preset));
            assert!(plan_effects(command)[0]
                .detail
                .contains(&format!("level_percent={preset}")));
        }
        assert_eq!(
            plan_effects(SystemCommand::OpenRecycleBin)[0].api,
            "ShellExecuteW"
        );
        assert!(plan_effects(SystemCommand::OpenRecycleBin)[0]
            .detail
            .contains("shell:RecycleBinFolder"));
        assert_eq!(
            plan_effects(SystemCommand::EmptyRecycleBin)[0].api,
            "SHEmptyRecycleBinW"
        );
        assert_eq!(
            plan_effects(SystemCommand::EjectAllDisks)[0].api,
            "CM_Request_Device_EjectW"
        );
        assert_eq!(plan_effects(SystemCommand::ToggleHiddenFiles).len(), 2);
        assert!(plan_effects(SystemCommand::ToggleHiddenFiles)[0]
            .detail
            .contains("valueName=Hidden"));
        assert!(plan_effects(SystemCommand::ToggleHiddenFiles)[1]
            .detail
            .contains("SHCNE_ASSOCCHANGED"));
        assert!(plan_effects(SystemCommand::ToggleFileExtensions)[0]
            .detail
            .contains("valueName=HideFileExt"));
        assert_eq!(
            plan_effects(SystemCommand::HideAllApps)[0].api,
            "ShowWindow"
        );
        assert!(plan_effects(SystemCommand::HideAllApps)[0]
            .detail
            .contains("SW_MINIMIZE"));
        assert_eq!(
            plan_effects(SystemCommand::QuitAllApps)[0].api,
            "PostMessageW"
        );
        assert!(plan_effects(SystemCommand::QuitAllApps)[0]
            .detail
            .contains("WM_CLOSE"));
        // SYS-23..28 plans name the exact Win32 seam.
        assert_eq!(
            plan_effects(SystemCommand::ToggleWifi)[0].api,
            "Radio::SetStateAsync"
        );
        assert!(plan_effects(SystemCommand::ToggleWifi)[0]
            .detail
            .contains("kind=WiFi"));
        assert_eq!(plan_effects(SystemCommand::ListWifiNetworks).len(), 3);
        assert_eq!(
            plan_effects(SystemCommand::ListWifiNetworks)[0].api,
            "WlanOpenHandle"
        );
        assert!(plan_effects(SystemCommand::ListWifiNetworks)
            .iter()
            .any(|e| e.api == "WlanGetAvailableNetworkList"));
        assert_eq!(plan_effects(SystemCommand::ConnectWifiNetwork).len(), 2);
        assert!(plan_effects(SystemCommand::ConnectWifiNetwork)
            .iter()
            .any(|e| e.api == "WlanConnect"));
        assert!(plan_effects(SystemCommand::DisconnectWifi)
            .iter()
            .any(|e| e.api == "WlanDisconnect"));
        assert!(plan_effects(SystemCommand::ToggleBluetooth)[0]
            .detail
            .contains("kind=Bluetooth"));
        assert_eq!(
            plan_effects(SystemCommand::ConnectBluetoothDevice)[0].api,
            "ShellExecuteW"
        );
        assert!(plan_effects(SystemCommand::ConnectBluetoothDevice)[0]
            .detail
            .contains("ms-settings:bluetooth"));
        assert!(plan_effects(SystemCommand::PairBluetoothDevice)[0]
            .detail
            .contains("action=pair"));
        assert_eq!(
            plan_effects(SystemCommand::ToggleAirplaneMode)[0].api,
            "Radio::SetStateAsync"
        );
        assert!(plan_effects(SystemCommand::ToggleAirplaneMode)[0]
            .detail
            .contains("toggle_airplane"));
        assert_eq!(
            plan_effects(SystemCommand::DismissNotifications)[0].api,
            "ShellExecuteW"
        );
        assert!(plan_effects(SystemCommand::DismissNotifications)[0]
            .detail
            .contains("ms-settings:notifications"));
        assert!(plan_effects(SystemCommand::ToggleDoNotDisturb)[0]
            .detail
            .contains("action=toggle_dnd"));
        assert_eq!(
            plan_effects(SystemCommand::EmptyClipboard)[0].api,
            "EmptyClipboard"
        );
        assert!(plan_effects(SystemCommand::ClearTempFiles)[0]
            .detail
            .contains("GetTempPathW"));
        assert_eq!(
            plan_effects(SystemCommand::OpenTaskManager)[0].api,
            "ShellExecuteW"
        );
        assert!(plan_effects(SystemCommand::OpenTaskManager)[0]
            .detail
            .contains("taskmgr.exe"));
        assert_eq!(plan_effects(SystemCommand::RestartExplorer).len(), 2);
        assert_eq!(
            plan_effects(SystemCommand::RestartExplorer)[0].api,
            "TerminateProcess"
        );
        assert!(plan_effects(SystemCommand::RestartExplorer)[1]
            .detail
            .contains("explorer.exe"));
    }

    #[test]
    fn sys09_preset_commands_cover_every_pinned_level() {
        // SetVolume0/25/50/75/100 must exist exactly once each.
        let presets: Vec<SystemCommand> = catalog()
            .into_iter()
            .filter_map(|c| c.volume_percent().map(|p| (c, p)))
            .map(|(c, _)| c)
            .collect();
        assert_eq!(
            presets,
            vec![
                SystemCommand::SetVolume0,
                SystemCommand::SetVolume25,
                SystemCommand::SetVolume50,
                SystemCommand::SetVolume75,
                SystemCommand::SetVolume100,
            ]
        );
        for preset in [0u8, 25, 50, 75, 100] {
            assert!(SystemCommand::set_volume_for(preset).is_some());
        }
    }
}
