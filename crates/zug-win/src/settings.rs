//! WINT-01 — Windows Settings search (every setting + Control Panel).
//!
//! A curated, platform-independent catalog of [`SettingEntry`] records:
//! `ms-settings:` URIs, Control Panel canonical names (`control /name
//! Microsoft.*`) and `shell:::`/`shell:` folders. Each entry converts to
//! a searchable [`SearchItem`] ([`ItemKind::Setting`], which the search
//! layer tags `Windows Settings`) grouped by [`SettingCategory`].
//!
//! Opening an entry is a shell execution and is therefore gated behind
//! [`zug_platform::skip_if_dry_run`]: in lab / dry-run it records a
//! `ShellExecuteExW file="<target>"` line and never launches anything.

use zug_search::{ItemKind, SearchItem};

/// How a settings entry is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// A `ms-settings:` URI (modern Settings app).
    MsSettings,
    /// A Control Panel canonical name (`control /name Microsoft.*`).
    ControlPanel,
    /// An Explorer `shell:::{CLSID}` / `shell:<name>` folder.
    ShellFolder,
}

impl SettingKind {
    /// Stable string form used in tests and diagnostics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MsSettings => "ms-settings",
            Self::ControlPanel => "control-panel",
            Self::ShellFolder => "shell-folder",
        }
    }

    /// The `ShellExecuteExW` `file` that opens this entry.
    pub fn file_for(target: &str) -> String {
        let scheme = target
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if scheme == "ms-settings" || scheme == "shell" {
            return target.to_owned();
        }
        // Classic console tools (`taskmgr.exe`, `diskmgmt.msc`, …) launch
        // directly through the shell search path; everything else is a
        // Control Panel canonical name.
        if target.to_ascii_lowercase().ends_with(".exe")
            || target.to_ascii_lowercase().ends_with(".msc")
        {
            return target.to_owned();
        }
        format!("control /name {target}")
    }
}

/// One curated settings entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingEntry {
    /// Stable slug (`display`, `wifi`, `control-panel-devices-printers`).
    pub id: &'static str,
    /// Display title (`Display Settings`).
    pub title: &'static str,
    /// Windows Settings category (`System`, `Devices`, …).
    pub category: &'static str,
    /// Opening mechanism.
    pub kind: SettingKind,
    /// `ms-settings:...` URI, Control Panel canonical name, or `shell:` URI.
    pub target: &'static str,
    /// Lowercase match keywords.
    pub keywords: &'static [&'static str],
    /// Extra names the row also answers to.
    pub aliases: &'static [&'static str],
}

impl SettingEntry {
    const fn new(
        id: &'static str,
        title: &'static str,
        category: &'static str,
        kind: SettingKind,
        target: &'static str,
        keywords: &'static [&'static str],
        aliases: &'static [&'static str],
    ) -> Self {
        Self {
            id,
            title,
            category,
            kind,
            target,
            keywords,
            aliases,
        }
    }

    /// The `ShellExecuteExW` `file` for this entry.
    pub fn open_file(&self) -> String {
        SettingKind::file_for(self.target)
    }

    /// This entry as a searchable row. The subtitle is the category, so
    /// section grouping by category falls out of the normal `zug-search`
    /// `group_into_sections` pipeline.
    pub fn search_item(&self) -> SearchItem {
        SearchItem::new(
            format!("win-setting:{}", self.id),
            self.title,
            ItemKind::Setting,
        )
        .subtitle(self.category)
        .keywords(self.keywords.iter().map(|k| (*k).to_owned()))
        .aliases(self.aliases.iter().map(|a| (*a).to_owned()))
        .popularity_prior(0.02)
    }
}

/// Every Windows Settings category that owns at least one entry, in the
/// order Windows shows them.
pub const SETTING_CATEGORIES: &[&str] = &[
    "System",
    "Devices",
    "Network & internet",
    "Personalization",
    "Apps",
    "Accounts",
    "Time & language",
    "Gaming",
    "Accessibility",
    "Privacy & security",
    "Windows Update",
    "Control Panel",
    "Folders & tools",
];

use SettingKind::{ControlPanel, MsSettings, ShellFolder};

/// The full curated catalog ([`catalog_len`] entries).
pub const CATALOG: &[SettingEntry] = &[
    // ---- System ----
    SettingEntry::new(
        "display",
        "Display Settings",
        "System",
        MsSettings,
        "ms-settings:display",
        &["display", "resolution", "monitor", "screen", "brightness"],
        &["display settings", "monitor", "screen"],
    ),
    SettingEntry::new(
        "sound",
        "Sound Settings",
        "System",
        MsSettings,
        "ms-settings:sound",
        &["sound", "audio", "volume", "speakers", "microphone"],
        &["sound settings", "audio", "volume"],
    ),
    SettingEntry::new(
        "notifications",
        "Notifications Settings",
        "System",
        MsSettings,
        "ms-settings:notifications",
        &["notifications", "alerts", "focus assist"],
        &["notifications", "alerts"],
    ),
    SettingEntry::new(
        "power",
        "Power & Sleep",
        "System",
        MsSettings,
        "ms-settings:powersleep",
        &["power", "sleep", "battery", "hibernate", "suspend"],
        &["power and sleep", "sleep", "power"],
    ),
    SettingEntry::new(
        "battery",
        "Battery Saver",
        "System",
        MsSettings,
        "ms-settings:batterysaver",
        &["battery", "saver", "power saving"],
        &["battery saver", "battery"],
    ),
    SettingEntry::new(
        "storage",
        "Storage Settings",
        "System",
        MsSettings,
        "ms-settings:storagesense",
        &["storage", "disk", "space", "sense"],
        &["storage", "disk space"],
    ),
    SettingEntry::new(
        "multitasking",
        "Multitasking Settings",
        "System",
        MsSettings,
        "ms-settings:multitasking",
        &["multitasking", "snap", "virtual desktops", "alt tab"],
        &["multitasking", "snap"],
    ),
    SettingEntry::new(
        "projecting",
        "Projecting Settings",
        "System",
        MsSettings,
        "ms-settings:project",
        &["project", "projecting", "second display", "cast"],
        &["projecting", "project"],
    ),
    SettingEntry::new(
        "clipboard-settings",
        "Clipboard Settings",
        "System",
        MsSettings,
        "ms-settings:clipboard",
        &["clipboard", "copy", "paste", "history"],
        &["clipboard", "copy paste"],
    ),
    SettingEntry::new(
        "about",
        "About Windows",
        "System",
        MsSettings,
        "ms-settings:about",
        &["about", "device", "specs", "version", "edition"],
        &["about", "device info"],
    ),
    SettingEntry::new(
        "optional-features",
        "Optional Features",
        "System",
        MsSettings,
        "ms-settings:optionalfeatures",
        &["optional", "features", "windows features"],
        &["optional features", "components"],
    ),
    SettingEntry::new(
        "activation",
        "Activation",
        "System",
        MsSettings,
        "ms-settings:activation",
        &["activation", "license", "product key"],
        &["activation", "license"],
    ),
    SettingEntry::new(
        "troubleshoot",
        "Troubleshoot",
        "System",
        MsSettings,
        "ms-settings:troubleshoot",
        &["troubleshoot", "fix", "repair", "diagnose"],
        &["troubleshoot", "fix problems"],
    ),
    SettingEntry::new(
        "recovery",
        "Recovery Settings",
        "System",
        MsSettings,
        "ms-settings:recovery",
        &["recovery", "restore", "reset", "backup"],
        &["recovery", "reset this pc"],
    ),
    SettingEntry::new(
        "android",
        "Windows subsystem for Android Settings",
        "System",
        MsSettings,
        "ms-settings:android",
        &["android", "wsa", "phone"],
        &["android"],
    ),
    SettingEntry::new(
        "windows-hello-face",
        "Windows Hello Face Setup",
        "System",
        MsSettings,
        "ms-settings:signinoptions-windowshello",
        &["hello", "face", "fingerprint", "iris"],
        &["windows hello face"],
    ),
    SettingEntry::new(
        "advanced-display",
        "Advanced Display Settings",
        "System",
        MsSettings,
        "ms-settings:display-advanced",
        &["advanced", "display", "refresh rate", "adapter"],
        &["advanced display", "refresh rate"],
    ),
    SettingEntry::new(
        "graphics",
        "Graphics Settings",
        "System",
        MsSettings,
        "ms-settings:display-advancedgraphics",
        &["graphics", "gpu", "refresh rate", "acceleration"],
        &["graphics", "gpu"],
    ),
    SettingEntry::new(
        "clipboard-history-toggle",
        "Clipboard History Settings",
        "System",
        MsSettings,
        "ms-settings:clipboard-history",
        &["clipboard", "history", "win v"],
        &["clipboard history"],
    ),
    SettingEntry::new(
        "experiences",
        "Experiences Settings",
        "System",
        ControlPanel,
        "Microsoft.Display",
        &["experiences", "display", "windowing"],
        &["experiences"],
    ),
    // ---- Devices ----
    SettingEntry::new(
        "bluetooth",
        "Bluetooth Settings",
        "Devices",
        MsSettings,
        "ms-settings:bluetooth",
        &["bluetooth", "pair", "devices", "wireless"],
        &["bluetooth settings", "bluetooth"],
    ),
    SettingEntry::new(
        "printers",
        "Printers & Scanners",
        "Devices",
        MsSettings,
        "ms-settings:printers",
        &["printer", "scanner", "print", "scan"],
        &["printers and scanners", "printers"],
    ),
    SettingEntry::new(
        "mouse",
        "Mouse Settings",
        "Devices",
        MsSettings,
        "ms-settings:mouse",
        &["mouse", "pointer", "wheel", "cursor"],
        &["mouse settings", "mouse"],
    ),
    SettingEntry::new(
        "keyboard",
        "Keyboard Settings",
        "Devices",
        MsSettings,
        "ms-settings:keyboard",
        &["keyboard", "keys", "repeat", "filter keys"],
        &["keyboard settings", "keyboard"],
    ),
    SettingEntry::new(
        "touchpad",
        "Touchpad Settings",
        "Devices",
        MsSettings,
        "ms-settings:devices-touchpad",
        &["touchpad", "gestures", "swipe"],
        &["touchpad"],
    ),
    SettingEntry::new(
        "pen",
        "Pen & Windows Ink",
        "Devices",
        MsSettings,
        "ms-settings:pen",
        &["pen", "ink", "stylus", "draw"],
        &["pen and windows ink", "pen"],
    ),
    SettingEntry::new(
        "autoplay",
        "AutoPlay Settings",
        "Devices",
        MsSettings,
        "ms-settings:autoplay",
        &["autoplay", "usb", "dvd", "autorun"],
        &["autoplay"],
    ),
    SettingEntry::new(
        "headphones",
        "Headphones Settings",
        "Devices",
        MsSettings,
        "ms-settings:bluetooth-audio",
        &["headphones", "audio", "sound"],
        &["headphones"],
    ),
    SettingEntry::new(
        "camera",
        "Camera Settings",
        "Devices",
        MsSettings,
        "ms-settings:camera",
        &["camera", "webcam", "video"],
        &["camera"],
    ),
    SettingEntry::new(
        "smart-cards",
        "Smart Cards",
        "Devices",
        ControlPanel,
        "Microsoft.AuthorizationManager",
        &["smart", "cards", "card"],
        &["smart cards"],
    ),
    SettingEntry::new(
        "controllers",
        "Game Controllers",
        "Devices",
        ControlPanel,
        "Microsoft.GameControllers",
        &["controller", "gamepad", "joystick"],
        &["game controllers", "gamepad"],
    ),
    SettingEntry::new(
        "phone-link",
        "Phone Link Settings",
        "Devices",
        MsSettings,
        "ms-settings:mobile-devices",
        &["phone", "link", "mobile", "android", "iphone"],
        &["phone link", "your phone"],
    ),
    SettingEntry::new(
        "fingerprint",
        "Fingerprint Setup",
        "Devices",
        MsSettings,
        "ms-settings:signinoptions-fingerprint",
        &["fingerprint", "touch", "hello"],
        &["fingerprint"],
    ),
    SettingEntry::new(
        "discovery",
        "Bluetooth Discovery",
        "Devices",
        MsSettings,
        "ms-settings:devices-discovery",
        &["discovery", "bluetooth", "find"],
        &["discovery"],
    ),
    SettingEntry::new(
        "audio-devices",
        "Audio Devices",
        "Devices",
        ControlPanel,
        "Microsoft.Sound",
        &["audio", "sound", "playback", "recording"],
        &["audio devices", "sound"],
    ),
    SettingEntry::new(
        "devices-printers-cp",
        "Devices and Printers",
        "Devices",
        ControlPanel,
        "Microsoft.DevicesAndPrinters",
        &["devices", "printers", "peripherals"],
        &["devices and printers", "printers"],
    ),
    SettingEntry::new(
        "default-sound-device",
        "Default Sound Device",
        "Devices",
        ControlPanel,
        "Microsoft.DefaultPrograms",
        &["default", "sound", "audio", "programs"],
        &["default sound device"],
    ),
    SettingEntry::new(
        "scanners",
        "Scanners and Cameras",
        "Devices",
        ControlPanel,
        "Microsoft.ScannersAndCameras",
        &["scanners", "cameras", "still image"],
        &["scanners and cameras"],
    ),
    SettingEntry::new(
        "remoteapp",
        "RemoteApp Connections",
        "Devices",
        ControlPanel,
        "Microsoft.RemoteApp",
        &["remoteapp", "remote", "desktop", "published"],
        &["remoteapp"],
    ),
    SettingEntry::new(
        "infrared",
        "Infrared",
        "Devices",
        ControlPanel,
        "Microsoft.InfraredOptions",
        &["infrared", "beam"],
        &["infrared"],
    ),
    // ---- Network & internet ----
    SettingEntry::new(
        "wifi",
        "Wi-Fi Settings",
        "Network & internet",
        MsSettings,
        "ms-settings:network-wifi",
        &["wi-fi", "wifi", "wireless", "internet"],
        &["wi-fi settings", "wifi", "wireless"],
    ),
    SettingEntry::new(
        "ethernet",
        "Ethernet Settings",
        "Network & internet",
        MsSettings,
        "ms-settings:network-ethernet",
        &["ethernet", "wired", "network"],
        &["ethernet"],
    ),
    SettingEntry::new(
        "vpn",
        "VPN Settings",
        "Network & internet",
        MsSettings,
        "ms-settings:network-vpn",
        &["vpn", "tunnel", "privacy"],
        &["vpn"],
    ),
    SettingEntry::new(
        "airplane",
        "Airplane Mode",
        "Network & internet",
        MsSettings,
        "ms-settings:network-airplanemode",
        &["airplane", "flight", "offline"],
        &["airplane mode"],
    ),
    SettingEntry::new(
        "mobile-hotspot",
        "Mobile Hotspot",
        "Network & internet",
        MsSettings,
        "ms-settings:network-mobilehotspot",
        &["hotspot", "tethering", "share"],
        &["mobile hotspot"],
    ),
    SettingEntry::new(
        "data-usage",
        "Data Usage",
        "Network & internet",
        MsSettings,
        "ms-settings:datausage",
        &["data", "usage", "bandwidth", "metered"],
        &["data usage"],
    ),
    SettingEntry::new(
        "proxy",
        "Proxy Settings",
        "Network & internet",
        MsSettings,
        "ms-settings:network-proxy",
        &["proxy", "connection", "lan"],
        &["proxy"],
    ),
    SettingEntry::new(
        "network-status",
        "Network Status",
        "Network & internet",
        MsSettings,
        "ms-settings:network",
        &["network", "internet", "connection"],
        &["network status", "network"],
    ),
    SettingEntry::new(
        "dns",
        "DNS Server Settings",
        "Network & internet",
        MsSettings,
        "ms-settings:network-dns",
        &["dns", "server", "resolution"],
        &["dns"],
    ),
    SettingEntry::new(
        "network-shares",
        "Network Shares",
        "Network & internet",
        MsSettings,
        "ms-settings:network-sharing",
        &["share", "sharing", "network", "folder"],
        &["network shares"],
    ),
    SettingEntry::new(
        "firewall",
        "Windows Defender Firewall",
        "Network & internet",
        ControlPanel,
        "Microsoft.WindowsFirewall",
        &["firewall", "defender", "security", "packet"],
        &["windows defender firewall", "firewall"],
    ),
    SettingEntry::new(
        "internet-options",
        "Internet Options",
        "Network & internet",
        ControlPanel,
        "Microsoft.InternetOptions",
        &["internet", "options", "browser", "ie"],
        &["internet options"],
    ),
    SettingEntry::new(
        "work-network",
        "Work or School Network",
        "Network & internet",
        MsSettings,
        "ms-settings:network-workplace",
        &["work", "school", "mdm", "vpn"],
        &["work network"],
    ),
    SettingEntry::new(
        "tethering",
        "Wi-Fi Tethering",
        "Network & internet",
        MsSettings,
        "ms-settings:network-tethering",
        &["tethering", "hotspot", "wifi"],
        &["tethering"],
    ),
    SettingEntry::new(
        "network-discovery",
        "Network Discovery",
        "Network & internet",
        ControlPanel,
        "Microsoft.NetworkAndSharingCenter",
        &["network", "discovery", "sharing", "center"],
        &["network and sharing center"],
    ),
    // ---- Personalization ----
    SettingEntry::new(
        "colors",
        "Colors (Dark Mode)",
        "Personalization",
        MsSettings,
        "ms-settings:colors",
        &["colors", "dark mode", "theme", "appearance"],
        &["colors dark mode", "dark theme"],
    ),
    SettingEntry::new(
        "background",
        "Background Settings",
        "Personalization",
        MsSettings,
        "ms-settings:personalization-background",
        &["background", "wallpaper", "picture"],
        &["background", "wallpaper"],
    ),
    SettingEntry::new(
        "lock-screen",
        "Lock Screen",
        "Personalization",
        MsSettings,
        "ms-settings:lockscreen",
        &["lock", "screen", "wallpaper"],
        &["lock screen"],
    ),
    SettingEntry::new(
        "themes",
        "Themes Settings",
        "Personalization",
        MsSettings,
        "ms-settings:themes",
        &["themes", "appearance", "style"],
        &["themes"],
    ),
    SettingEntry::new(
        "start",
        "Start Settings",
        "Personalization",
        MsSettings,
        "ms-settings:personalization-start",
        &["start", "menu", "pinned"],
        &["start"],
    ),
    SettingEntry::new(
        "taskbar",
        "Taskbar Settings",
        "Personalization",
        MsSettings,
        "ms-settings:taskbar",
        &["taskbar", "icons", "search", "widgets"],
        &["taskbar"],
    ),
    SettingEntry::new(
        "fonts",
        "Fonts Settings",
        "Personalization",
        MsSettings,
        "ms-settings:fonts",
        &["fonts", "typeface", "text"],
        &["fonts"],
    ),
    SettingEntry::new(
        "dynamics",
        "Dynamic Lock",
        "Personalization",
        MsSettings,
        "ms-settings:dynamiclock",
        &["dynamic", "lock", "phone", "proximity"],
        &["dynamic lock"],
    ),
    SettingEntry::new(
        "personalization",
        "Personalization Home",
        "Personalization",
        MsSettings,
        "ms-settings:personalization",
        &["personalization", "theme", "background"],
        &["personalization"],
    ),
    SettingEntry::new(
        "ease-access",
        "Ease of Access Color",
        "Personalization",
        MsSettings,
        "ms-settings:accessibility-highcontrast",
        &["contrast", "color", "filters"],
        &["high contrast"],
    ),
    SettingEntry::new(
        "accent",
        "Accent Color",
        "Personalization",
        ControlPanel,
        "Microsoft.Personalization",
        &["accent", "color", "theme"],
        &["accent color", "personalization"],
    ),
    SettingEntry::new(
        "screen-saver",
        "Screen Saver Settings",
        "Personalization",
        ControlPanel,
        "Microsoft.ScreenSaver",
        &["screen", "saver", "lock"],
        &["screen saver"],
    ),
    // ---- Apps ----
    SettingEntry::new(
        "installed-apps",
        "Installed Apps",
        "Apps",
        MsSettings,
        "ms-settings:appsfeatures",
        &["apps", "installed", "uninstall", "programs"],
        &["installed apps", "apps list"],
    ),
    SettingEntry::new(
        "default-apps",
        "Default Apps",
        "Apps",
        MsSettings,
        "ms-settings:defaultapps",
        &["default", "apps", "browser", "handler"],
        &["default apps"],
    ),
    SettingEntry::new(
        "offline-maps",
        "Offline Maps",
        "Apps",
        MsSettings,
        "ms-settings:maps",
        &["maps", "offline", "navigation"],
        &["offline maps"],
    ),
    SettingEntry::new(
        "video-playback",
        "Video Playback",
        "Apps",
        MsSettings,
        "ms-settings:videoplayback",
        &["video", "playback", "hdr", "streaming"],
        &["video playback"],
    ),
    SettingEntry::new(
        "startup-apps",
        "Startup Apps",
        "Apps",
        MsSettings,
        "ms-settings:startupapps",
        &["startup", "boot", "launch", "autorun"],
        &["startup apps"],
    ),
    SettingEntry::new(
        "apps-advanced",
        "Advanced Apps Settings",
        "Apps",
        MsSettings,
        "ms-settings:appsfeatures-advanced",
        &["advanced", "apps", "permissions"],
        &["advanced apps"],
    ),
    SettingEntry::new(
        "app-capabilities",
        "App Capabilities",
        "Apps",
        MsSettings,
        "ms-settings:privacy-appcapabilities",
        &["capabilities", "permissions", "apps"],
        &["app capabilities"],
    ),
    SettingEntry::new(
        "programs",
        "Programs and Features",
        "Apps",
        ControlPanel,
        "Microsoft.ProgramsAndFeatures",
        &["programs", "features", "uninstall"],
        &["programs and features", "uninstall a program"],
    ),
    SettingEntry::new(
        "default-programs",
        "Default Programs",
        "Apps",
        ControlPanel,
        "Microsoft.DefaultPrograms",
        &["default", "programs", "associations"],
        &["default programs"],
    ),
    SettingEntry::new(
        "file-associations",
        "File Type Associations",
        "Apps",
        ControlPanel,
        "Microsoft.DefaultPrograms",
        &["file", "associations", "open with"],
        &["file associations"],
    ),
    // ---- Accounts ----
    SettingEntry::new(
        "your-info",
        "Your Info",
        "Accounts",
        MsSettings,
        "ms-settings:yourinfo",
        &["profile", "info", "account", "picture"],
        &["your info", "profile"],
    ),
    SettingEntry::new(
        "email-accounts",
        "Email & Accounts",
        "Accounts",
        MsSettings,
        "ms-settings:emailandaccounts",
        &["email", "accounts", "microsoft account"],
        &["email and accounts"],
    ),
    SettingEntry::new(
        "signin-options",
        "Sign-in Options",
        "Accounts",
        MsSettings,
        "ms-settings:signin-options",
        &["sign-in", "password", "pin", "hello"],
        &["sign-in options", "password"],
    ),
    SettingEntry::new(
        "sync-settings",
        "Sync Your Settings",
        "Accounts",
        MsSettings,
        "ms-settings:sync",
        &["sync", "settings", "cloud", "onedrive"],
        &["sync your settings", "sync"],
    ),
    SettingEntry::new(
        "work-access",
        "Work Access",
        "Accounts",
        MsSettings,
        "ms-settings:workplace",
        &["work", "school", "enroll", "mdm"],
        &["work access", "add work account"],
    ),
    SettingEntry::new(
        "family-users",
        "Family & Other Users",
        "Accounts",
        MsSettings,
        "ms-settings:otherusers",
        &["family", "users", "other", "guest"],
        &["family and other users"],
    ),
    SettingEntry::new(
        "credentials",
        "Credential Manager",
        "Accounts",
        ControlPanel,
        "Microsoft.CredentialManager",
        &["credential", "passwords", "vault", "certificates"],
        &["credential manager"],
    ),
    SettingEntry::new(
        "user-accounts",
        "User Accounts",
        "Accounts",
        ControlPanel,
        "Microsoft.UserAccounts",
        &["users", "accounts", "control"],
        &["user accounts"],
    ),
    SettingEntry::new(
        "account-pictures",
        "Account Pictures",
        "Accounts",
        MsSettings,
        "ms-settings:yourinfo-picture",
        &["picture", "avatar", "profile"],
        &["account pictures"],
    ),
    // ---- Time & language ----
    SettingEntry::new(
        "datetime",
        "Date & Time",
        "Time & language",
        MsSettings,
        "ms-settings:datetime",
        &["date", "time", "clock", "zone"],
        &["date and time", "time zone"],
    ),
    SettingEntry::new(
        "region",
        "Region & Language",
        "Time & language",
        MsSettings,
        "ms-settings:regionlanguage",
        &["region", "language", "locale", "format"],
        &["region and language", "language"],
    ),
    SettingEntry::new(
        "speech",
        "Speech Settings",
        "Time & language",
        MsSettings,
        "ms-settings:speech",
        &["speech", "voice", "recognition"],
        &["speech"],
    ),
    SettingEntry::new(
        "typing",
        "Typing Settings",
        "Time & language",
        MsSettings,
        "ms-settings:typing",
        &["typing", "autocomplete", "touch keyboard"],
        &["typing"],
    ),
    SettingEntry::new(
        "region-cp",
        "Region (Control Panel)",
        "Time & language",
        ControlPanel,
        "Microsoft.RegionAndLanguage",
        &["region", "language", "formats"],
        &["region"],
    ),
    SettingEntry::new(
        "date-time-cp",
        "Date and Time (Control Panel)",
        "Time & language",
        ControlPanel,
        "Microsoft.DateAndTime",
        &["date", "time", "calendar"],
        &["date and time"],
    ),
    SettingEntry::new(
        "touch-keyboard",
        "Touch Keyboard",
        "Time & language",
        MsSettings,
        "ms-settings:touchkeyboard",
        &["touch", "keyboard", "onscreen"],
        &["touch keyboard"],
    ),
    SettingEntry::new(
        "text-prediction",
        "Text Prediction",
        "Time & language",
        MsSettings,
        "ms-settings:privacy-speech",
        &["prediction", "suggestions", "typing"],
        &["text prediction"],
    ),
    // ---- Gaming ----
    SettingEntry::new(
        "game-bar",
        "Game Bar",
        "Gaming",
        MsSettings,
        "ms-settings:gaming-gamebar",
        &["game", "bar", "record", "capture"],
        &["game bar"],
    ),
    SettingEntry::new(
        "game-mode",
        "Game Mode",
        "Gaming",
        MsSettings,
        "ms-settings:gaming-gamemode",
        &["game", "mode", "performance", "fps"],
        &["game mode"],
    ),
    SettingEntry::new(
        "xbox-game-bar",
        "Xbox Game Bar Settings",
        "Gaming",
        MsSettings,
        "ms-settings:gaming-xboxgamebar",
        &["xbox", "game", "bar", "overlay"],
        &["xbox game bar"],
    ),
    SettingEntry::new(
        "game-capture",
        "Game Capture",
        "Gaming",
        MsSettings,
        "ms-settings:gaming-gamecapture",
        &["capture", "record", "video"],
        &["game capture"],
    ),
    SettingEntry::new(
        "gaming-hdr",
        "Gaming HDR",
        "Gaming",
        MsSettings,
        "ms-settings:gaming-hdr",
        &["hdr", "gaming", "display"],
        &["gaming hdr"],
    ),
    SettingEntry::new(
        "auto-hdr",
        "Auto HDR",
        "Gaming",
        MsSettings,
        "ms-settings:gaming-autohdr",
        &["hdr", "auto", "gaming"],
        &["auto hdr"],
    ),
    SettingEntry::new(
        "gamebar-shortcuts",
        "Game Mode Overlay",
        "Gaming",
        MsSettings,
        "ms-settings:gaming-gamebar-overlays",
        &["overlay", "bar", "shortcuts"],
        &["game mode overlay"],
    ),
    // ---- Accessibility ----
    SettingEntry::new(
        "magnifier",
        "Magnifier",
        "Accessibility",
        MsSettings,
        "ms-settings:magnifier",
        &["magnifier", "zoom", "lens"],
        &["magnifier"],
    ),
    SettingEntry::new(
        "narrator",
        "Narrator",
        "Accessibility",
        MsSettings,
        "ms-settings:narrator",
        &["narrator", "screen reader", "speech"],
        &["narrator"],
    ),
    SettingEntry::new(
        "closed-captions",
        "Closed Captions",
        "Accessibility",
        MsSettings,
        "ms-settings:closedcaptions",
        &["captions", "subtitles", "text"],
        &["closed captions"],
    ),
    SettingEntry::new(
        "color-filters",
        "Color Filters",
        "Accessibility",
        MsSettings,
        "ms-settings:colorfilters",
        &["color", "filters", "daltonism"],
        &["color filters"],
    ),
    SettingEntry::new(
        "eyetracking",
        "Eye Control",
        "Accessibility",
        MsSettings,
        "ms-settings:eyetracking",
        &["eye", "control", "tracking", "gaze"],
        &["eye control"],
    ),
    SettingEntry::new(
        "accessibility-mouse",
        "Mouse Pointer Accessibility",
        "Accessibility",
        MsSettings,
        "ms-settings:accessibility-mouse",
        &["mouse", "pointer", "cursor", "size"],
        &["mouse pointer"],
    ),
    SettingEntry::new(
        "accessibility-keyboard",
        "Keyboard Accessibility",
        "Accessibility",
        MsSettings,
        "ms-settings:accessibility-keyboard",
        &["keyboard", "sticky", "filter", "keys"],
        &["keyboard accessibility"],
    ),
    SettingEntry::new(
        "hearing",
        "Hearing Settings",
        "Accessibility",
        MsSettings,
        "ms-settings:hearing",
        &["hearing", "audio", "mono", "balance"],
        &["hearing"],
    ),
    SettingEntry::new(
        "visual-aids",
        "Visual Aids",
        "Accessibility",
        ControlPanel,
        "Microsoft.EaseOfAccessCenter",
        &["visual", "contrast", "access"],
        &["ease of access", "visual aids"],
    ),
    SettingEntry::new(
        "speech-access",
        "Speech Access",
        "Accessibility",
        MsSettings,
        "ms-settings:accessibility-speech",
        &["speech", "access", "dictation"],
        &["speech access"],
    ),
    // ---- Privacy & security ----
    SettingEntry::new(
        "privacy",
        "Privacy Home",
        "Privacy & security",
        MsSettings,
        "ms-settings:privacy",
        &["privacy", "security", "permissions"],
        &["privacy"],
    ),
    SettingEntry::new(
        "windows-security",
        "Windows Security",
        "Privacy & security",
        MsSettings,
        "ms-settings:windowsdefender",
        &["security", "defender", "antivirus", "firewall"],
        &["windows security", "defender"],
    ),
    SettingEntry::new(
        "location",
        "Location",
        "Privacy & security",
        MsSettings,
        "ms-settings:privacy-location",
        &["location", "gps", "position"],
        &["location"],
    ),
    SettingEntry::new(
        "camera-privacy",
        "Camera Privacy",
        "Privacy & security",
        MsSettings,
        "ms-settings:privacy-webcam",
        &["camera", "webcam", "privacy"],
        &["camera privacy"],
    ),
    SettingEntry::new(
        "microphone-privacy",
        "Microphone Privacy",
        "Privacy & security",
        MsSettings,
        "ms-settings:privacy-microphone",
        &["microphone", "mic", "privacy"],
        &["microphone privacy"],
    ),
    SettingEntry::new(
        "diagnostics",
        "Diagnostic Data",
        "Privacy & security",
        MsSettings,
        "ms-settings:privacy-diagnostics",
        &["diagnostics", "telemetry", "data"],
        &["diagnostic data"],
    ),
    SettingEntry::new(
        "windows-ink-privacy",
        "Inking Privacy",
        "Privacy & security",
        MsSettings,
        "ms-settings:privacy-inking",
        &["ink", "privacy", "writing"],
        &["inking privacy"],
    ),
    SettingEntry::new(
        "feedback",
        "Feedback & Diagnostics",
        "Privacy & security",
        MsSettings,
        "ms-settings:windowsupdate-options",
        &["feedback", "diagnostics", "suggestions"],
        &["feedback"],
    ),
    SettingEntry::new(
        "bitlocker",
        "BitLocker Drive Encryption",
        "Privacy & security",
        ControlPanel,
        "Microsoft.BitLockerWizard",
        &["bitlocker", "encryption", "drive", "security"],
        &["bitlocker", "drive encryption"],
    ),
    SettingEntry::new(
        "device-encryption",
        "Device Encryption",
        "Privacy & security",
        MsSettings,
        "ms-settings:device-encryption",
        &["encryption", "bitlocker", "drive"],
        &["device encryption"],
    ),
    SettingEntry::new(
        "windows-update-opt",
        "Windows Update Options",
        "Privacy & security",
        MsSettings,
        "ms-settings:windowsupdate",
        &["update", "windows", "patch"],
        &["windows update"],
    ),
    SettingEntry::new(
        "find-my-device",
        "Find My Device",
        "Privacy & security",
        MsSettings,
        "ms-settings:findmydevice",
        &["find", "device", "locate", "gps"],
        &["find my device"],
    ),
    SettingEntry::new(
        "app-permissions",
        "App Permissions",
        "Privacy & security",
        MsSettings,
        "ms-settings:privacy-apps",
        &["permissions", "apps", "access"],
        &["app permissions"],
    ),
    // ---- Windows Update ----
    SettingEntry::new(
        "windows-update",
        "Windows Update",
        "Windows Update",
        MsSettings,
        "ms-settings:windowsupdate",
        &["update", "windows", "patch", "upgrade"],
        &["windows update"],
    ),
    SettingEntry::new(
        "update-history",
        "Update History",
        "Windows Update",
        MsSettings,
        "ms-settings:windowsupdate-history",
        &["history", "update", "installed"],
        &["update history"],
    ),
    SettingEntry::new(
        "delivery-opt",
        "Delivery Optimization",
        "Windows Update",
        MsSettings,
        "ms-settings:delivery-optimization",
        &["delivery", "optimization", "update sharing"],
        &["delivery optimization"],
    ),
    SettingEntry::new(
        "windows-insider",
        "Windows Insider Program",
        "Windows Update",
        MsSettings,
        "ms-settings:windowsinsider",
        &["insider", "preview", "beta", "build"],
        &["windows insider", "insider program"],
    ),
    SettingEntry::new(
        "update-pause",
        "Pause Updates",
        "Windows Update",
        MsSettings,
        "ms-settings:windowsupdate-options",
        &["pause", "updates", "defer"],
        &["pause updates"],
    ),
    SettingEntry::new(
        "update-schedule",
        "Update Schedule",
        "Windows Update",
        MsSettings,
        "ms-settings:windowsupdate-activehour",
        &["schedule", "active", "hours", "restart"],
        &["update schedule", "active hours"],
    ),
    // ---- Control Panel ----
    SettingEntry::new(
        "control-home",
        "Control Panel Home",
        "Control Panel",
        ShellFolder,
        "shell:ControlPanelFolder",
        &["control", "panel", "settings", "classic"],
        &["control panel"],
    ),
    SettingEntry::new(
        "system-cp",
        "System (Control Panel)",
        "Control Panel",
        ControlPanel,
        "Microsoft.System",
        &["system", "properties", "computer", "ram"],
        &["system"],
    ),
    SettingEntry::new(
        "power-options",
        "Power Options",
        "Control Panel",
        ControlPanel,
        "Microsoft.PowerOptions",
        &["power", "options", "plans", "sleep"],
        &["power options"],
    ),
    SettingEntry::new(
        "security-maintenance",
        "Security and Maintenance",
        "Control Panel",
        ControlPanel,
        "Microsoft.SecurityAndMaintenance",
        &["security", "maintenance", "defender"],
        &["security and maintenance"],
    ),
    SettingEntry::new(
        "backup-restore",
        "Backup and Restore",
        "Control Panel",
        ControlPanel,
        "Microsoft.BackupAndRestoreCenter",
        &["backup", "restore", "files", "history"],
        &["backup and restore"],
    ),
    SettingEntry::new(
        "file-history",
        "File History",
        "Control Panel",
        ControlPanel,
        "Microsoft.FileHistory",
        &["file", "history", "backup", "versions"],
        &["file history"],
    ),
    SettingEntry::new(
        "action-center",
        "Action Center",
        "Control Panel",
        ControlPanel,
        "Microsoft.ActionCenter",
        &["action", "center", "notifications", "security"],
        &["action center"],
    ),
    SettingEntry::new(
        "troubleshooting-cp",
        "Troubleshooting",
        "Control Panel",
        ControlPanel,
        "Microsoft.Troubleshooting",
        &["troubleshoot", "fix", "repair"],
        &["troubleshooting"],
    ),
    SettingEntry::new(
        "recovery-cp",
        "Recovery (Control Panel)",
        "Control Panel",
        ControlPanel,
        "Microsoft.Recovery",
        &["recovery", "restore", "reset"],
        &["recovery"],
    ),
    SettingEntry::new(
        "uninstall",
        "Uninstall a Program",
        "Control Panel",
        ControlPanel,
        "Microsoft.ProgramsAndFeatures",
        &["uninstall", "programs", "remove"],
        &["uninstall a program"],
    ),
    SettingEntry::new(
        "wizard",
        "Get Help with File Explorer",
        "Control Panel",
        ControlPanel,
        "Microsoft.GetHelp",
        &["help", "explorer", "support"],
        &["help"],
    ),
    SettingEntry::new(
        "color-mgmt",
        "Color Management",
        "Control Panel",
        ControlPanel,
        "Microsoft.ColorManagement",
        &["color", "profiles", "icc"],
        &["color management"],
    ),
    SettingEntry::new(
        "font-viewer",
        "Font Viewer",
        "Control Panel",
        ControlPanel,
        "Microsoft.FontView",
        &["font", "viewer", "typeface"],
        &["font viewer"],
    ),
    SettingEntry::new(
        "phone-modem",
        "Phone and Modem",
        "Control Panel",
        ControlPanel,
        "Microsoft.PhoneAndModem",
        &["phone", "modem", "dial-up"],
        &["phone and modem"],
    ),
    SettingEntry::new(
        "system-protection",
        "System Protection",
        "Control Panel",
        ControlPanel,
        "Microsoft.SystemProtection",
        &["restore", "protection", "points", "shadow"],
        &["system protection", "restore points"],
    ),
    SettingEntry::new(
        "firewall-cp",
        "Windows Firewall (Control Panel)",
        "Control Panel",
        ControlPanel,
        "Microsoft.WindowsFirewall",
        &["firewall", "rules", "defender"],
        &["windows firewall"],
    ),
    SettingEntry::new(
        "indexing",
        "Indexing Options",
        "Control Panel",
        ControlPanel,
        "Microsoft.IndexingOptions",
        &["indexing", "search", "files"],
        &["indexing options"],
    ),
    SettingEntry::new(
        "autoplay-cp",
        "AutoPlay (Control Panel)",
        "Control Panel",
        ControlPanel,
        "Microsoft.AutoPlay",
        &["autoplay", "media", "usb"],
        &["autoplay"],
    ),
    SettingEntry::new(
        "bitlocker-cp",
        "BitLocker Control Panel",
        "Control Panel",
        ControlPanel,
        "Microsoft.BitLockerWizard",
        &["bitlocker", "encryption"],
        &["bitlocker wizard"],
    ),
    SettingEntry::new(
        "sync-center",
        "Sync Center",
        "Control Panel",
        ControlPanel,
        "Microsoft.SyncCenter",
        &["sync", "offline", "files"],
        &["sync center"],
    ),
    SettingEntry::new(
        "work-folders",
        "Work Folders",
        "Control Panel",
        ControlPanel,
        "Microsoft.WorkFolders",
        &["work", "folders", "sync"],
        &["work folders"],
    ),
    SettingEntry::new(
        "windows-to-go",
        "Windows To Go",
        "Control Panel",
        ControlPanel,
        "Microsoft.WindowsToGo",
        &["windows", "to", "go", "usb"],
        &["windows to go"],
    ),
    SettingEntry::new(
        "pen-touch",
        "Pen and Touch",
        "Control Panel",
        ControlPanel,
        "Microsoft.PenAndTouch",
        &["pen", "touch", "digitizer"],
        &["pen and touch"],
    ),
    SettingEntry::new(
        "sound-cp",
        "Sound (Control Panel)",
        "Control Panel",
        ControlPanel,
        "Microsoft.Sound",
        &["sound", "audio", "playback"],
        &["sound"],
    ),
    // ---- Folders & tools ----
    SettingEntry::new(
        "recycle-bin",
        "Recycle Bin",
        "Folders & tools",
        ShellFolder,
        "shell:RecycleBinFolder",
        &["recycle", "bin", "trash", "deleted"],
        &["recycle bin", "trash"],
    ),
    SettingEntry::new(
        "this-pc",
        "This PC",
        "Folders & tools",
        ShellFolder,
        "shell:MyComputerFolder",
        &["this", "pc", "computer", "drives"],
        &["this pc", "computer"],
    ),
    SettingEntry::new(
        "documents",
        "Documents Folder",
        "Folders & tools",
        ShellFolder,
        "shell:MyDocumentsFolder",
        &["documents", "files", "folder"],
        &["documents folder"],
    ),
    SettingEntry::new(
        "downloads",
        "Downloads Folder",
        "Folders & tools",
        ShellFolder,
        "shell:DownloadsFolder",
        &["downloads", "folder", "files"],
        &["downloads folder"],
    ),
    SettingEntry::new(
        "desktop",
        "Desktop Folder",
        "Folders & tools",
        ShellFolder,
        "shell:DesktopFolder",
        &["desktop", "folder", "files"],
        &["desktop folder"],
    ),
    SettingEntry::new(
        "start-menu",
        "Start Menu Folder",
        "Folders & tools",
        ShellFolder,
        "shell:StartMenuFolder",
        &["start", "menu", "programs", "shortcuts"],
        &["start menu"],
    ),
    SettingEntry::new(
        "startup",
        "Startup Folder",
        "Folders & tools",
        ShellFolder,
        "shell:StartupFolder",
        &["startup", "boot", "autorun"],
        &["startup folder"],
    ),
    SettingEntry::new(
        "send-to",
        "Send To Folder",
        "Folders & tools",
        ShellFolder,
        "shell:SendToFolder",
        &["send", "to", "context", "menu"],
        &["send to folder"],
    ),
    SettingEntry::new(
        "recent",
        "Recent Items",
        "Folders & tools",
        ShellFolder,
        "shell:RecentFolder",
        &["recent", "history", "files"],
        &["recent items"],
    ),
    SettingEntry::new(
        "fonts-folder",
        "Fonts Folder",
        "Folders & tools",
        ShellFolder,
        "shell:FontsFolder",
        &["fonts", "folder", "typefaces"],
        &["fonts folder"],
    ),
    SettingEntry::new(
        "printers-folder",
        "Printers Folder",
        "Folders & tools",
        ShellFolder,
        "shell:PrintersFolder",
        &["printers", "folder", "devices"],
        &["printers folder"],
    ),
    SettingEntry::new(
        "network-folder",
        "Network Folder",
        "Folders & tools",
        ShellFolder,
        "shell:NetworkFolder",
        &["network", "folder", "shares"],
        &["network folder"],
    ),
    SettingEntry::new(
        "godmode",
        "GodMode",
        "Folders & tools",
        ShellFolder,
        "shell:::{ED7BA470-8E54-465E-825C-3AF473882376}",
        &["god", "mode", "all", "tasks", "settings"],
        &["godmode", "all tasks"],
    ),
    SettingEntry::new(
        "admin-tools",
        "Administrative Tools",
        "Folders & tools",
        ShellFolder,
        "shell:::{D20EA4B9-3A60-4039-864F-FC3857FD1D5}",
        &["admin", "tools", "management", "utilities"],
        &["administrative tools"],
    ),
    SettingEntry::new(
        "control-panel-clsid",
        "Control Panel (CLSID)",
        "Folders & tools",
        ShellFolder,
        "shell:::{26EE0668-A00A-44D7-9371-B6F4B30BCFDE}",
        &["control", "panel", "classic"],
        &["control panel"],
    ),
    SettingEntry::new(
        "user-profile",
        "User Profile Folder",
        "Folders & tools",
        ShellFolder,
        "shell:UserProfilesFolder",
        &["user", "profile", "home", "folder"],
        &["user profile"],
    ),
    SettingEntry::new(
        "searches",
        "Searches Folder",
        "Folders & tools",
        ShellFolder,
        "shell:SavedSearchesFolder",
        &["searches", "saved", "filters"],
        &["searches"],
    ),
    SettingEntry::new(
        "libraries",
        "Libraries",
        "Folders & tools",
        ShellFolder,
        "shell:LibrariesFolder",
        &["libraries", "documents", "music", "pictures"],
        &["libraries"],
    ),
    SettingEntry::new(
        "videos",
        "Videos Folder",
        "Folders & tools",
        ShellFolder,
        "shell:MyVideoFolder",
        &["videos", "folder", "movies"],
        &["videos folder"],
    ),
    SettingEntry::new(
        "pictures",
        "Pictures Folder",
        "Folders & tools",
        ShellFolder,
        "shell:MyPicturesFolder",
        &["pictures", "folder", "images"],
        &["pictures folder"],
    ),
    SettingEntry::new(
        "music",
        "Music Folder",
        "Folders & tools",
        ShellFolder,
        "shell:MyMusicFolder",
        &["music", "folder", "audio"],
        &["music folder"],
    ),
    SettingEntry::new(
        "game-tasks",
        "Game Tasks",
        "Folders & tools",
        ShellFolder,
        "shell:GameTasksFolder",
        &["game", "tasks", "saved", "games"],
        &["game tasks"],
    ),
    SettingEntry::new(
        "links",
        "Links Folder",
        "Folders & tools",
        ShellFolder,
        "shell:LinksFolder",
        &["links", "favorites", "folder"],
        &["links"],
    ),
    SettingEntry::new(
        "contacts",
        "Contacts Folder",
        "Folders & tools",
        ShellFolder,
        "shell:ContactsFolder",
        &["contacts", "folder", "people"],
        &["contacts folder"],
    ),
    SettingEntry::new(
        "cameras",
        "Camera Roll",
        "Folders & tools",
        ShellFolder,
        "shell:CameraRollFolder",
        &["camera", "roll", "photos"],
        &["camera roll"],
    ),
    SettingEntry::new(
        "saved-games",
        "Saved Games",
        "Folders & tools",
        ShellFolder,
        "shell:SavedGamesFolder",
        &["saved", "games", "progress"],
        &["saved games"],
    ),
    SettingEntry::new(
        "objects",
        "Objects Folder",
        "Folders & tools",
        ShellFolder,
        "shell:ObjectsFolder",
        &["objects", "3d", "folder"],
        &["objects folder"],
    ),
    SettingEntry::new(
        "playlists",
        "Playlists Folder",
        "Folders & tools",
        ShellFolder,
        "shell:MyMusicPlaylistsFolder",
        &["playlists", "music", "folder"],
        &["playlists"],
    ),
    SettingEntry::new(
        "search-history",
        "Search History",
        "Folders & tools",
        ShellFolder,
        "shell:SearchHistoryFolder",
        &["search", "history", "queries"],
        &["search history"],
    ),
    SettingEntry::new(
        "offline-files",
        "Offline Files",
        "Folders & tools",
        ShellFolder,
        "shell:OfflineFilesFolder",
        &["offline", "files", "sync"],
        &["offline files"],
    ),
    SettingEntry::new(
        "original-images",
        "Original Images",
        "Folders & tools",
        ShellFolder,
        "shell:OriginalImagesFolder",
        &["images", "original", "photos"],
        &["original images"],
    ),
    SettingEntry::new(
        "photo-albums",
        "Photo Albums",
        "Folders & tools",
        ShellFolder,
        "shell:PhotoAlbumsFolder",
        &["albums", "photos", "collections"],
        &["photo albums"],
    ),
    SettingEntry::new(
        "recorded-tv",
        "Recorded TV Library",
        "Folders & tools",
        ShellFolder,
        "shell:RecordedTVLibraryFolder",
        &["recorded", "tv", "media", "library"],
        &["recorded tv library"],
    ),
    SettingEntry::new(
        "net-hardware",
        "Network Hardware",
        "Folders & tools",
        ShellFolder,
        "shell:NetworkHardwareFolder",
        &["network", "hardware", "devices"],
        &["network hardware"],
    ),
    SettingEntry::new(
        "side-show",
        "Side Show",
        "Folders & tools",
        ShellFolder,
        "shell:SideShowFolder",
        &["side", "show", "slideshow"],
        &["side show"],
    ),
    SettingEntry::new(
        "tmp",
        "Temporary Folder",
        "Folders & tools",
        ShellFolder,
        "shell:TemporaryFolder",
        &["temp", "temporary", "cache"],
        &["temporary folder"],
    ),
    // ---- Additional settings pages ----
    SettingEntry::new(
        "night-light",
        "Night Light",
        "System",
        MsSettings,
        "ms-settings:nightlight",
        &["night", "light", "blue", "filter", "evening"],
        &["night light"],
    ),
    SettingEntry::new(
        "near-share",
        "Near Share",
        "System",
        MsSettings,
        "ms-settings:nearshare",
        &["near", "share", "nearby", "cross-device"],
        &["near share"],
    ),
    SettingEntry::new(
        "tablet-mode",
        "Tablet Settings",
        "System",
        MsSettings,
        "ms-settings:tabletmode",
        &["tablet", "touch", "mode", "pen"],
        &["tablet mode"],
    ),
    SettingEntry::new(
        "windows-folder",
        "Windows Folder",
        "Folders & tools",
        ShellFolder,
        "shell:MyWindowsFolder",
        &["windows", "folder", "winnt", "system32"],
        &["windows folder"],
    ),
    SettingEntry::new(
        "storage-spaces",
        "Storage Spaces",
        "System",
        ControlPanel,
        "Microsoft.StorageSpaces",
        &["storage", "spaces", "pools", "mirroring"],
        &["storage spaces"],
    ),
    SettingEntry::new(
        "offline-files-cp",
        "Offline Files (Control Panel)",
        "Control Panel",
        ControlPanel,
        "Microsoft.OfflineFiles",
        &["offline", "files", "sync", "csc"],
        &["offline files"],
    ),
    SettingEntry::new(
        "parental-controls",
        "Parental Controls",
        "Accounts",
        ControlPanel,
        "Microsoft.ParentalControls",
        &["parental", "controls", "family", "limits"],
        &["parental controls"],
    ),
    SettingEntry::new(
        "backup-restore7",
        "Backup and Restore (Windows 7)",
        "Control Panel",
        ControlPanel,
        "Microsoft.BackupAndRestore",
        &["backup", "restore", "windows", "7"],
        &["backup and restore windows 7"],
    ),
    SettingEntry::new(
        "speech-recognition",
        "Speech Recognition",
        "Time & language",
        ControlPanel,
        "Microsoft.SpeechRecognition",
        &["speech", "recognition", "dictation", "voice"],
        &["speech recognition"],
    ),
    SettingEntry::new(
        "text-to-speech",
        "Text to Speech",
        "Time & language",
        ControlPanel,
        "Microsoft.TextToSpeech",
        &["text", "speech", "voice", "narrator"],
        &["text to speech"],
    ),
    SettingEntry::new(
        "tablet-pc",
        "Tablet PC Settings",
        "Devices",
        ControlPanel,
        "Microsoft.TabletPC",
        &["tablet", "pc", "touch", "pen"],
        &["tablet pc settings"],
    ),
    // ---- Classic console tools (hosted in the catalog for Run parity) ----
    SettingEntry::new(
        "task-manager",
        "Task Manager",
        "Folders & tools",
        ShellFolder,
        "taskmgr.exe",
        &["task", "manager", "processes", "cpu", "memory"],
        &["task manager"],
    ),
    SettingEntry::new(
        "registry-editor",
        "Registry Editor",
        "Folders & tools",
        ShellFolder,
        "regedit.exe",
        &["registry", "editor", "hkey", "regedit"],
        &["registry editor"],
    ),
    SettingEntry::new(
        "command-prompt",
        "Command Prompt",
        "Folders & tools",
        ShellFolder,
        "cmd.exe",
        &["command", "prompt", "shell", "console", "cmd"],
        &["command prompt"],
    ),
    SettingEntry::new(
        "powershell",
        "Windows PowerShell",
        "Folders & tools",
        ShellFolder,
        "powershell.exe",
        &["powershell", "shell", "script"],
        &["powershell"],
    ),
    SettingEntry::new(
        "disk-management",
        "Disk Management",
        "Folders & tools",
        ShellFolder,
        "diskmgmt.msc",
        &["disk", "management", "partitions", "volumes"],
        &["disk management"],
    ),
    SettingEntry::new(
        "event-viewer",
        "Event Viewer",
        "Folders & tools",
        ShellFolder,
        "eventvwr.msc",
        &["event", "viewer", "logs", "system"],
        &["event viewer"],
    ),
    SettingEntry::new(
        "services",
        "Services",
        "Folders & tools",
        ShellFolder,
        "services.msc",
        &["services", "daemons", "startup", "system"],
        &["services"],
    ),
    SettingEntry::new(
        "computer-management",
        "Computer Management",
        "Folders & tools",
        ShellFolder,
        "compmgmt.msc",
        &["computer", "management", "users", "groups", "disk"],
        &["computer management"],
    ),
    SettingEntry::new(
        "group-policy",
        "Group Policy Editor",
        "Folders & tools",
        ShellFolder,
        "gpedit.msc",
        &["group", "policy", "editor", "gpo"],
        &["group policy editor"],
    ),
    SettingEntry::new(
        "resource-monitor",
        "Resource Monitor",
        "Folders & tools",
        ShellFolder,
        "resmon.exe",
        &["resource", "monitor", "cpu", "memory", "disk"],
        &["resource monitor"],
    ),
    SettingEntry::new(
        "perf-monitor",
        "Performance Monitor",
        "Folders & tools",
        ShellFolder,
        "perfmon.exe",
        &["performance", "monitor", "counters", "cpu"],
        &["performance monitor"],
    ),
];

/// Number of curated entries.
pub fn catalog_len() -> usize {
    CATALOG.len()
}

/// The full catalog (borrowed).
pub fn catalog() -> &'static [SettingEntry] {
    CATALOG
}

/// An entry by stable id.
pub fn entry_by_id(id: &str) -> Option<&'static SettingEntry> {
    CATALOG.iter().find(|e| e.id == id)
}

/// All entries in one category, in catalog order.
pub fn entries_in_category(category: &str) -> Vec<&'static SettingEntry> {
    CATALOG.iter().filter(|e| e.category == category).collect()
}

/// Every category that owns at least one entry.
pub fn categories_present() -> Vec<&'static str> {
    SETTING_CATEGORIES
        .iter()
        .copied()
        .filter(|cat| CATALOG.iter().any(|e| e.category == *cat))
        .collect()
}

/// The executable portion of a Windows command line (quoted exe, or the
/// first token). Kept here so [`open_entry`] and `run` share one rule.
pub fn command_file(command: &str) -> String {
    let trimmed = command.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_owned();
        }
    }
    trimmed
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// Opens `entry` through the shell (`ShellExecuteExW`).
///
/// Dry-run (lab, `ZUG_DRY_RUN=1`): records `ShellExecuteExW` through
/// [`zug_platform::skip_if_dry_run`] and never launches anything. Real
/// runs launch the entry target and record the call in [`applied`].
pub fn open_entry(entry: &SettingEntry) -> std::io::Result<()> {
    let file = entry.open_file();
    if zug_platform::skip_if_dry_run(
        "ShellExecuteExW",
        format!("hwnd=NULL operation=open file={file:?}"),
    ) {
        return Ok(());
    }
    open_with_shell(&file, entry.id)
}

/// Opens `target` (a raw `ms-settings:` / `shell:` / `control` string).
pub fn open_target(target: &str) -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "ShellExecuteExW",
        format!("hwnd=NULL operation=open file={target:?}"),
    ) {
        return Ok(());
    }
    open_with_shell(target, target)
}

/// Real `ShellExecuteExW` launch (non-dry-run only).
fn open_with_shell(file: &str, _detail: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows::{
            core::PCWSTR,
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        };
        let file: Vec<u16> = file.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the string is terminated and stays alive during the call.
        let result = unsafe {
            ShellExecuteW(
                None,
                windows::core::w!("open"),
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (result.0 as isize) <= 32 {
            return Err(std::io::Error::other(format!(
                "ShellExecuteW failed: {}",
                result.0 as isize
            )));
        }
        zug_platform::applied().record("ShellExecuteExW", format!("file={file:?}"));
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Windows only",
        ))
    }
}

/// Every entry as a [`SearchItem`] (the WINT-01 root-search export).
pub fn search_items() -> Vec<SearchItem> {
    CATALOG.iter().map(SettingEntry::search_item).collect()
}

/// Ranks `query` over the settings catalog (best first).
pub fn search(query: &str) -> Vec<zug_search::ScoredItem> {
    let items = search_items();
    zug_search::rank(query, &items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_meets_the_spec_size_and_shape() {
        assert!(
            catalog_len() >= 200,
            "curated catalog must hold ~200-250 entries, got {}",
            catalog_len()
        );
        let mut ids = std::collections::HashSet::new();
        for entry in CATALOG {
            assert!(!entry.id.is_empty() && !entry.title.is_empty(), "{entry:?}");
            assert!(ids.insert(entry.id), "duplicate id: {}", entry.id);
            assert!(
                SETTING_CATEGORIES.contains(&entry.category),
                "unknown category for {}",
                entry.id
            );
            assert!(!entry.target.is_empty(), "empty target for {}", entry.id);
        }
        // Representative coverage across all three mechanisms.
        assert!(CATALOG.iter().any(|e| e.kind == MsSettings));
        assert!(CATALOG.iter().any(|e| e.kind == ControlPanel));
        assert!(CATALOG.iter().any(|e| e.kind == ShellFolder));
    }

    #[test]
    fn canonical_ids_and_categories_exist() {
        for id in [
            "display",
            "wifi",
            "bluetooth",
            "colors",
            "recycle-bin",
            "godmode",
        ] {
            assert!(entry_by_id(id).is_some(), "missing entry {id}");
        }
        for cat in SETTING_CATEGORIES {
            assert!(
                !entries_in_category(cat).is_empty(),
                "category {cat} has no entries"
            );
        }
        assert_eq!(categories_present().len(), SETTING_CATEGORIES.len());
    }

    #[test]
    fn search_items_are_setting_kind_with_windows_settings_tag() {
        let items = search_items();
        assert_eq!(items.len(), catalog_len());
        for item in &items {
            assert_eq!(item.kind, ItemKind::Setting, "{}", item.id);
            assert_eq!(item.kind.type_tag(), "Windows Settings", "{}", item.id);
            assert!(!item.subtitle.is_empty(), "{}", item.id);
        }
    }

    #[test]
    fn fixture_catalog_hdr_settings_query_ranks_hdr_settings() {
        // The lab scenario `wint-01` asserts the live shell ranks this tv top.
        let items: Vec<SearchItem> = zug_lab::fixtures::realistic_pc_apps()
            .iter()
            .map(|item| {
                let kind = match item.kind {
                    zug_lab::fixtures::ItemKind::App => ItemKind::App,
                    zug_lab::fixtures::ItemKind::Command => ItemKind::Command,
                    zug_lab::fixtures::ItemKind::Setting => ItemKind::Setting,
                };
                SearchItem::new(item.id.clone(), item.title.clone(), kind)
                    .subtitle(item.subtitle.clone())
                    .keywords(item.keywords.clone())
                    .aliases(item.aliases.clone())
                    .frecency(item.frecency)
                    .popularity_prior(item.popularity_prior)
            })
            .collect();
        let ranked = zug_search::rank("hdr settings", &items);
        assert!(
            ranked.iter().any(|s| s.item.title == "HDR Settings"),
            "got: {:?}",
            ranked
                .iter()
                .take(5)
                .map(|s| &s.item.title)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn search_finds_display_wifi_and_recycle_bin() {
        let found = search("display");
        assert_eq!(found[0].item.title, "Display Settings");
        let found = search("wifi");
        assert!(found.iter().any(|s| s.item.title == "Wi-Fi Settings"));
        let found = search("recycle bin");
        assert!(found.iter().any(|s| s.item.title == "Recycle Bin"));
        let found = search("bluetooth");
        assert!(found.iter().any(|s| s.item.title == "Bluetooth Settings"));
    }

    #[test]
    fn control_panel_and_shell_targets_have_stable_open_files() {
        let firewall = entry_by_id("firewall").unwrap();
        assert_eq!(
            firewall.open_file(),
            "control /name Microsoft.WindowsFirewall"
        );
        let bin = entry_by_id("recycle-bin").unwrap();
        assert_eq!(bin.open_file(), "shell:RecycleBinFolder");
        let display = entry_by_id("display").unwrap();
        assert_eq!(display.open_file(), "ms-settings:display");
    }

    #[test]
    fn open_entry_records_a_dry_run_shell_execute() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        let entry = entry_by_id("display").unwrap();
        open_entry(entry).expect("dry-run open must succeed");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].api, "ShellExecuteExW");
        assert!(
            entries[0].detail.contains("ms-settings:display"),
            "{:?}",
            entries[0]
        );
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }
}
