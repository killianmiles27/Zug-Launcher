//! Fixture providers for lab mode (LAB-10).
//!
//! Lab instances swap real sources for deterministic fakes ([`FixtureSet`]):
//! a fake app catalog ([`realistic_pc_apps`], `apps:realistic-pc`), a fake
//! file tree ([`realistic_tree_files`], `files:realistic-tree`), fake
//! clipboard history, a fake window list, and a fake AI provider that
//! streams canned markdown. The fake clock ([`FakeClock`]) and the
//! [`zug_platform`] dry-run hook are re-exposed here so scenarios reach every
//! fake through one import.
//!
//! Everything is generated in memory from fixed tables and a fixed seed —
//! no disk, no network, no wall-clock reads — so two runs of the same
//! scenario see identical fixtures (AGENTS.md §4.5). The app catalog covers
//! every title `tests/ranking.toml` requires and carries the `arc-heavy`
//! frecency profile ([`FRECENCY_ARC_HEAVY`]); real-source integration is
//! tested separately on Windows.

use serde::{Deserialize, Serialize};

pub use crate::clock::FakeClock;

/// Scenario fixture id for the fake app catalog.
pub const APPS_FIXTURE_ID: &str = "apps:realistic-pc";
/// Scenario fixture id for the fake file tree.
pub const FILES_FIXTURE_ID: &str = "files:realistic-tree";
/// Frecency profile where Arc dominates (ranking.toml case `query = "a"`).
pub const FRECENCY_ARC_HEAVY: &str = "arc-heavy";
/// Nominal app-catalog size (~300 apps + commands + settings).
pub const REALISTIC_PC_TARGET: usize = 300;
/// Exact file count for [`realistic_tree_files`].
pub const REALISTIC_TREE_COUNT: usize = 50_000;

/// Whether `id` is a fixture id declared by a lab scenario.
pub fn is_known_fixture(id: &str) -> bool {
    matches!(id, APPS_FIXTURE_ID | FILES_FIXTURE_ID)
}

/// Every scenario fixture id, for scenario validation.
pub fn known_fixture_ids() -> [&'static str; 2] {
    [APPS_FIXTURE_ID, FILES_FIXTURE_ID]
}

/// Every title `tests/ranking.toml` requires to exist verbatim in the
/// fixture catalog, as asserted by `ranking_toml_titles_all_covered`.
pub const REQUIRED_RANKING_TITLES: &[&str] = &[
    "Arc",
    "Application Verifier (WOW)",
    "Application Verifier (X64)",
    "Authorization Manager",
    "Windows App Cert Kit",
    "Visual Studio Code",
    "Toggle HDR",
    "HDR Settings",
    "Windows HDR Calibration",
    "Sleep",
    "Sleep Displays",
    "Change When the Computer Sleeps",
    "Show or Hide File Extensions",
    "Next Track",
    "Wi-Fi",
    "Toggle Wi-Fi",
    "Wi-Fi Settings",
    "Open Recycle Bin",
    "Empty Recycle Bin",
    "Microsoft Teams",
    "Toggle System Appearance",
    "Colors (Dark mode)",
];

/// The kind of a catalog entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    /// An application (also shows up as a launcher row).
    App,
    /// A launcher command (`Verb + Object`).
    Command,
    /// A Windows Settings page.
    Setting,
}

impl ItemKind {
    /// Stable string form used in scenario and state dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Command => "command",
            Self::Setting => "setting",
        }
    }
}

/// One fake catalog entry: an app, command or setting row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixtureItem {
    /// Stable slug used by `zugctl` (`arc`, `toggle-hdr`).
    pub id: String,
    /// Display title; ranking-toml titles must match verbatim.
    pub title: String,
    /// Short subtitle shown under the title.
    pub subtitle: String,
    /// Whether this is an app, command or settings page.
    pub kind: ItemKind,
    /// Lowercase match terms (synonyms, actions, category words).
    pub keywords: Vec<String>,
    /// Extra names the row also answers to (exe stems, short forms).
    pub aliases: Vec<String>,
    /// Executable for apps (`arc.exe`); `None` for commands/settings.
    pub exe: Option<String>,
    /// Cold-start popularity prior, `-0.15..=0.10` (see `fuzzy-search.md`).
    pub popularity_prior: f32,
    /// How often the row is used, `0..=1` (baseline profile, no overrides).
    pub frecency: f32,
}

impl FixtureItem {
    /// Obscure system tools carry the negative popularity prior from
    /// `docs/spec/fuzzy-search.md` (Application Verifier, Authorization
    /// Manager, App Cert Kit) until they are used.
    pub fn is_obscure(&self) -> bool {
        self.popularity_prior < 0.0
    }

    /// Whether `needle` (already lowercase) appears in the title, a keyword
    /// or an alias.
    pub fn matches_term(&self, needle: &str) -> bool {
        let needle = needle.trim();
        if needle.is_empty() {
            return false;
        }
        self.title.to_ascii_lowercase().contains(needle)
            || self.keywords.iter().any(|keyword| keyword.contains(needle))
            || self.aliases.iter().any(|alias| alias.contains(needle))
    }
}

/// (id, title, subtitle, kind, keywords, exe, popularity, frecency)
type CatalogRow = (
    &'static str,
    &'static str,
    &'static str,
    ItemKind,
    &'static [&'static str],
    Option<&'static str>,
    f32,
    f32,
);

// ---- apps:realistic-pc -------------------------------------------------
//
// ~300 real-world Windows apps, commands and settings. Ids are stable
// slugs; titles must match `tests/ranking.toml` verbatim where the suite
// names them. Popularity priors follow `docs/spec/fuzzy-search.md`:
// common apps up to `0.10`, obscure system tools `-0.15`.

const CATALOG: &[CatalogRow] = &[
    // Browsers & office.
    (
        "arc",
        "Arc",
        "Browser",
        ItemKind::App,
        &["browser", "browse", "web", "arc browser", "tab"],
        Some("arc.exe"),
        0.10,
        0.85,
    ),
    (
        "chrome",
        "Google Chrome",
        "Browser",
        ItemKind::App,
        &["browser", "chrome", "google"],
        Some("chrome.exe"),
        0.10,
        0.80,
    ),
    (
        "edge",
        "Microsoft Edge",
        "Browser",
        ItemKind::App,
        &["browser", "edge", "microsoft"],
        Some("msedge.exe"),
        0.09,
        0.70,
    ),
    (
        "firefox",
        "Mozilla Firefox",
        "Browser",
        ItemKind::App,
        &["browser", "firefox", "mozilla"],
        Some("firefox.exe"),
        0.08,
        0.60,
    ),
    (
        "brave",
        "Brave",
        "Browser",
        ItemKind::App,
        &["browser", "brave", "shield"],
        Some("brave.exe"),
        0.07,
        0.55,
    ),
    (
        "opera-gx",
        "Opera GX",
        "Gaming browser",
        ItemKind::App,
        &["browser", "opera", "gaming"],
        Some("opera_gx.exe"),
        0.05,
        0.40,
    ),
    (
        "word",
        "Microsoft Word",
        "Documents",
        ItemKind::App,
        &["word", "document", "docs", "writer"],
        Some("winword.exe"),
        0.08,
        0.65,
    ),
    (
        "excel",
        "Microsoft Excel",
        "Spreadsheets",
        ItemKind::App,
        &["excel", "spreadsheet", "sheets"],
        Some("excel.exe"),
        0.08,
        0.60,
    ),
    (
        "powerpoint",
        "Microsoft PowerPoint",
        "Presentations",
        ItemKind::App,
        &["powerpoint", "slides", "presentation"],
        Some("powerpnt.exe"),
        0.07,
        0.50,
    ),
    (
        "outlook",
        "Outlook (new)",
        "Email",
        ItemKind::App,
        &["email", "mail", "outlook"],
        Some("outlook.exe"),
        0.08,
        0.55,
    ),
    (
        "onenote",
        "Microsoft OneNote",
        "Notes",
        ItemKind::App,
        &["note", "onenote", "notebook"],
        Some("onenote.exe"),
        0.06,
        0.40,
    ),
    (
        "teams",
        "Microsoft Teams",
        "Chat & meetings",
        ItemKind::App,
        &["teams", "chat", "meeting", "microsoft teams", "video call"],
        Some("ms-teams.exe"),
        0.07,
        0.60,
    ),
    (
        "slack",
        "Slack",
        "Team chat",
        ItemKind::App,
        &["slack", "chat", "team"],
        Some("slack.exe"),
        0.07,
        0.60,
    ),
    (
        "discord",
        "Discord",
        "Chat & voice",
        ItemKind::App,
        &["discord", "chat", "voice", "gaming"],
        Some("Discord.exe"),
        0.08,
        0.65,
    ),
    (
        "zoom",
        "Zoom",
        "Video meetings",
        ItemKind::App,
        &["zoom", "meeting", "video"],
        Some("zoom.exe"),
        0.06,
        0.45,
    ),
    (
        "telegram",
        "Telegram",
        "Messages",
        ItemKind::App,
        &["telegram", "messages", "chat"],
        Some("Telegram.exe"),
        0.06,
        0.40,
    ),
    (
        "whatsapp",
        "WhatsApp",
        "Messages",
        ItemKind::App,
        &["whatsapp", "messages"],
        Some("WhatsApp.exe"),
        0.06,
        0.35,
    ),
    (
        "signal",
        "Signal",
        "Messages",
        ItemKind::App,
        &["signal", "messages", "encrypted"],
        Some("signal.exe"),
        0.05,
        0.30,
    ),
    (
        "skype",
        "Skype",
        "Calls",
        ItemKind::App,
        &["skype", "call", "video"],
        Some("Skype.exe"),
        0.04,
        0.20,
    ),
    (
        "element",
        "Element",
        "Chat",
        ItemKind::App,
        &["element", "matrix", "chat"],
        Some("Element.exe"),
        0.03,
        0.15,
    ),
    // Development.
    (
        "vscode",
        "Visual Studio Code",
        "Code editor",
        ItemKind::App,
        &["code", "editor", "vscode", "visual studio code", "electron"],
        Some("code.exe"),
        0.10,
        0.90,
    ),
    (
        "visual-studio",
        "Visual Studio 2022",
        "IDE",
        ItemKind::App,
        &["visual studio", "ide", "csharp", "dotnet"],
        Some("devenv.exe"),
        0.08,
        0.60,
    ),
    (
        "cursor",
        "Cursor",
        "AI code editor",
        ItemKind::App,
        &["cursor", "editor", "ai editor"],
        Some("Cursor.exe"),
        0.07,
        0.55,
    ),
    (
        "intellij",
        "IntelliJ IDEA",
        "IDE",
        ItemKind::App,
        &["intellij", "java", "ide", "jetbrains"],
        Some("idea64.exe"),
        0.06,
        0.35,
    ),
    (
        "pycharm",
        "PyCharm",
        "Python IDE",
        ItemKind::App,
        &["pycharm", "python", "ide"],
        Some("pycharm64.exe"),
        0.05,
        0.30,
    ),
    (
        "webstorm",
        "WebStorm",
        "JavaScript IDE",
        ItemKind::App,
        &["webstorm", "javascript", "ide"],
        Some("webstorm64.exe"),
        0.05,
        0.30,
    ),
    (
        "android-studio",
        "Android Studio",
        "Android IDE",
        ItemKind::App,
        &["android", "studio", "kotlin"],
        Some("studio64.exe"),
        0.05,
        0.30,
    ),
    (
        "jetbrains-toolbox",
        "JetBrains Toolbox",
        "IDE manager",
        ItemKind::App,
        &["jetbrains", "ide", "intellij"],
        Some("jetbrains-toolbox.exe"),
        0.05,
        0.30,
    ),
    (
        "windows-terminal",
        "Windows Terminal",
        "Terminal",
        ItemKind::App,
        &["terminal", "cmd", "powershell", "console"],
        Some("WindowsTerminal.exe"),
        0.08,
        0.55,
    ),
    (
        "pwsh",
        "PowerShell 7",
        "Shell",
        ItemKind::App,
        &["powershell", "shell", "pwsh"],
        Some("pwsh.exe"),
        0.06,
        0.35,
    ),
    (
        "cmd",
        "Command Prompt",
        "Shell",
        ItemKind::App,
        &["cmd", "command prompt", "console"],
        Some("cmd.exe"),
        0.05,
        0.40,
    ),
    (
        "git-bash",
        "Git Bash",
        "Shell with Git",
        ItemKind::App,
        &["git", "bash", "shell"],
        Some("git-bash.exe"),
        0.06,
        0.40,
    ),
    (
        "putty",
        "PuTTY",
        "SSH client",
        ItemKind::App,
        &["putty", "ssh"],
        Some("putty.exe"),
        0.03,
        0.15,
    ),
    (
        "node",
        "Node.js",
        "JavaScript runtime",
        ItemKind::App,
        &["node", "nodejs", "javascript"],
        Some("node.exe"),
        0.06,
        0.40,
    ),
    (
        "python",
        "Python 3.13",
        "Programming language",
        ItemKind::App,
        &["python", "pip"],
        Some("python.exe"),
        0.06,
        0.40,
    ),
    (
        "jdk",
        "Java (JDK 21)",
        "Programming language",
        ItemKind::App,
        &["java", "jdk"],
        Some("java.exe"),
        0.05,
        0.30,
    ),
    (
        "go",
        "Go",
        "Programming language",
        ItemKind::App,
        &["go", "golang"],
        Some("go.exe"),
        0.04,
        0.20,
    ),
    (
        "dotnet-sdk",
        ".NET SDK",
        "Software development kit",
        ItemKind::App,
        &["dotnet", "sdk", "csharp"],
        Some("dotnet.exe"),
        0.05,
        0.30,
    ),
    (
        "rust",
        "Rust (rustup)",
        "Programming language",
        ItemKind::App,
        &["rust", "cargo", "rustup"],
        Some("rustup.exe"),
        0.05,
        0.25,
    ),
    (
        "docker",
        "Docker Desktop",
        "Containers",
        ItemKind::App,
        &["docker", "containers"],
        Some("Docker Desktop.exe"),
        0.06,
        0.35,
    ),
    (
        "postman",
        "Postman",
        "API client",
        ItemKind::App,
        &["postman", "api", "http"],
        Some("Postman.exe"),
        0.05,
        0.30,
    ),
    (
        "github-desktop",
        "GitHub Desktop",
        "Git client",
        ItemKind::App,
        &["github", "git"],
        Some("GitHubDesktop.exe"),
        0.05,
        0.30,
    ),
    (
        "wsl",
        "Windows Subsystem for Linux",
        "Linux on Windows",
        ItemKind::App,
        &["wsl", "linux", "ubuntu"],
        Some("wsl.exe"),
        0.06,
        0.35,
    ),
    (
        "git",
        "Git",
        "Version control",
        ItemKind::App,
        &["git"],
        Some("git.exe"),
        0.06,
        0.40,
    ),
    (
        "unity-hub",
        "Unity Hub",
        "Game engine",
        ItemKind::App,
        &["unity", "game"],
        Some("Unity Hub.exe"),
        0.05,
        0.30,
    ),
    (
        "unreal",
        "Unreal Engine",
        "Game engine",
        ItemKind::App,
        &["unreal", "game", "epic"],
        Some("UE5.exe"),
        0.05,
        0.25,
    ),
    (
        "godot",
        "Godot",
        "Game engine",
        ItemKind::App,
        &["godot", "game", "engine"],
        Some("Godot.exe"),
        0.04,
        0.20,
    ),
    (
        "blender",
        "Blender",
        "3D modelling",
        ItemKind::App,
        &["blender", "3d", "modelling"],
        Some("blender.exe"),
        0.05,
        0.30,
    ),
    (
        "notepadpp",
        "Notepad++",
        "Text editor",
        ItemKind::App,
        &["notepad++", "notepad", "text", "editor"],
        Some("notepad++.exe"),
        0.06,
        0.40,
    ),
    (
        "db-browser",
        "DB Browser for SQLite",
        "Database tool",
        ItemKind::App,
        &["sqlite", "database", "db"],
        Some("DB Browser for SQLite.exe"),
        0.04,
        0.20,
    ),
    // Media & creative.
    (
        "spotify",
        "Spotify",
        "Music streaming",
        ItemKind::App,
        &["spotify", "music"],
        Some("Spotify.exe"),
        0.08,
        0.60,
    ),
    (
        "youtube-music",
        "YouTube Music",
        "Music streaming",
        ItemKind::App,
        &["youtube", "music"],
        Some("ytmusic.exe"),
        0.05,
        0.30,
    ),
    (
        "vlc",
        "VLC media player",
        "Video player",
        ItemKind::App,
        &["vlc", "video", "player"],
        Some("vlc.exe"),
        0.07,
        0.50,
    ),
    (
        "mpv",
        "mpv",
        "Video player",
        ItemKind::App,
        &["mpv", "video"],
        Some("mpv.exe"),
        0.03,
        0.15,
    ),
    (
        "media-player",
        "Media Player",
        "Music & video",
        ItemKind::App,
        &["media player", "music", "video"],
        Some("MediaPlayerApp.exe"),
        0.06,
        0.40,
    ),
    (
        "plex",
        "Plex",
        "Media library",
        ItemKind::App,
        &["plex", "media"],
        Some("Plex Media Server.exe"),
        0.04,
        0.20,
    ),
    (
        "obs",
        "OBS Studio",
        "Screen recording",
        ItemKind::App,
        &["obs", "screen", "recording", "streaming"],
        Some("obs64.exe"),
        0.06,
        0.40,
    ),
    (
        "sharex",
        "ShareX",
        "Screenshots",
        ItemKind::App,
        &["sharex", "screenshot", "capture"],
        Some("ShareX.exe"),
        0.05,
        0.30,
    ),
    (
        "greenshot",
        "Greenshot",
        "Screenshots",
        ItemKind::App,
        &["greenshot", "screenshot"],
        Some("Greenshot.exe"),
        0.03,
        0.15,
    ),
    (
        "screen-to-gif",
        "ScreenToGif",
        "GIF recorder",
        ItemKind::App,
        &["screentogif", "gif", "recorder"],
        Some("ScreenToGif.exe"),
        0.03,
        0.15,
    ),
    (
        "handbrake",
        "HandBrake",
        "Video converter",
        ItemKind::App,
        &["handbrake", "video", "convert"],
        Some("HandBrake.exe"),
        0.04,
        0.20,
    ),
    (
        "makemkv",
        "MakeMKV",
        "Rip DVDs",
        ItemKind::App,
        &["makemkv", "dvd", "rip"],
        Some("MakeMKV.exe"),
        0.03,
        0.15,
    ),
    (
        "shotcut",
        "Shotcut",
        "Video editor",
        ItemKind::App,
        &["shotcut", "video", "editor"],
        Some("Shotcut.exe"),
        0.03,
        0.15,
    ),
    (
        "davinci",
        "DaVinci Resolve",
        "Video editor",
        ItemKind::App,
        &["davinci", "resolve", "video"],
        Some("Resolve.exe"),
        0.05,
        0.30,
    ),
    (
        "audacity",
        "Audacity",
        "Audio editor",
        ItemKind::App,
        &["audacity", "audio", "edit"],
        Some("audacity.exe"),
        0.04,
        0.25,
    ),
    (
        "figma",
        "Figma",
        "Design",
        ItemKind::App,
        &["figma", "design", "ui"],
        Some("Figma.exe"),
        0.06,
        0.45,
    ),
    (
        "canva",
        "Canva",
        "Design",
        ItemKind::App,
        &["canva", "design"],
        Some("Canva.exe"),
        0.04,
        0.25,
    ),
    (
        "photoshop",
        "Adobe Photoshop",
        "Photo editor",
        ItemKind::App,
        &["photoshop", "photo", "adobe"],
        Some("Photoshop.exe"),
        0.05,
        0.30,
    ),
    (
        "illustrator",
        "Adobe Illustrator",
        "Vector design",
        ItemKind::App,
        &["illustrator", "vector", "adobe"],
        Some("Illustrator.exe"),
        0.04,
        0.25,
    ),
    (
        "premiere",
        "Adobe Premiere Pro",
        "Video editor",
        ItemKind::App,
        &["premiere", "video", "adobe"],
        Some("Premiere.exe"),
        0.04,
        0.20,
    ),
    (
        "acrobat",
        "Adobe Acrobat",
        "PDF reader",
        ItemKind::App,
        &["acrobat", "pdf", "reader"],
        Some("Acrobat.exe"),
        0.05,
        0.30,
    ),
    (
        "inkscape",
        "Inkscape",
        "Vector design",
        ItemKind::App,
        &["inkscape", "vector"],
        Some("inkscape.exe"),
        0.03,
        0.15,
    ),
    (
        "gimp",
        "GIMP",
        "Photo editor",
        ItemKind::App,
        &["gimp", "photo"],
        Some("gimp.exe"),
        0.04,
        0.20,
    ),
    (
        "krita",
        "Krita",
        "Digital painting",
        ItemKind::App,
        &["krita", "paint"],
        Some("krita.exe"),
        0.03,
        0.15,
    ),
    (
        "paint-net",
        "Paint.NET",
        "Photo editor",
        ItemKind::App,
        &["paint.net", "photo"],
        Some("PaintDotNet.exe"),
        0.04,
        0.25,
    ),
    // Productivity & utilities.
    (
        "notion",
        "Notion",
        "Notes & docs",
        ItemKind::App,
        &["notion", "notes", "docs"],
        Some("Notion.exe"),
        0.07,
        0.50,
    ),
    (
        "obsidian",
        "Obsidian",
        "Notes",
        ItemKind::App,
        &["obsidian", "notes", "markdown"],
        Some("Obsidian.exe"),
        0.06,
        0.45,
    ),
    (
        "todoist",
        "Todoist",
        "Tasks",
        ItemKind::App,
        &["todoist", "tasks", "todo"],
        Some("Todoist.exe"),
        0.04,
        0.25,
    ),
    (
        "microsoft-to-do",
        "Microsoft To Do",
        "Tasks",
        ItemKind::App,
        &["to do", "todo", "tasks"],
        Some("Todo.exe"),
        0.04,
        0.25,
    ),
    (
        "trello",
        "Trello",
        "Boards",
        ItemKind::App,
        &["trello", "boards"],
        Some("Trello.exe"),
        0.04,
        0.20,
    ),
    (
        "asana",
        "Asana",
        "Projects",
        ItemKind::App,
        &["asana", "projects"],
        Some("Asana.exe"),
        0.03,
        0.15,
    ),
    (
        "linear",
        "Linear",
        "Issue tracking",
        ItemKind::App,
        &["linear", "issues", "project"],
        Some("Linear.exe"),
        0.03,
        0.15,
    ),
    (
        "miro",
        "Miro",
        "Whiteboards",
        ItemKind::App,
        &["miro", "whiteboard"],
        Some("Miro.exe"),
        0.03,
        0.15,
    ),
    (
        "excalidraw",
        "Excalidraw",
        "Sketching",
        ItemKind::App,
        &["excalidraw", "sketch"],
        Some("excalidraw.exe"),
        0.03,
        0.15,
    ),
    (
        "7zip",
        "7-Zip",
        "File archiver",
        ItemKind::App,
        &["7-zip", "7zip", "zip", "archive"],
        Some("7zFM.exe"),
        0.06,
        0.40,
    ),
    (
        "winrar",
        "WinRAR",
        "File archiver",
        ItemKind::App,
        &["winrar", "rar", "archive"],
        Some("WinRAR.exe"),
        0.04,
        0.20,
    ),
    (
        "powertoys",
        "PowerToys",
        "System utilities",
        ItemKind::App,
        &["powertoys", "utilities", "fancyzones"],
        Some("PowerToys.exe"),
        0.07,
        0.50,
    ),
    (
        "everything",
        "Everything",
        "File search",
        ItemKind::App,
        &["everything", "file search", "voidtools"],
        Some("Everything.exe"),
        0.06,
        0.40,
    ),
    (
        "quicklook",
        "QuickLook",
        "File preview",
        ItemKind::App,
        &["quicklook", "preview"],
        Some("QuickLook.exe"),
        0.03,
        0.10,
    ),
    (
        "ditto",
        "Ditto",
        "Clipboard manager",
        ItemKind::App,
        &["ditto", "clipboard"],
        Some("Ditto.exe"),
        0.04,
        0.20,
    ),
    (
        "eartrumpet",
        "EarTrumpet",
        "Volume control",
        ItemKind::App,
        &["eartrumpet", "volume", "audio"],
        Some("EarTrumpet.exe"),
        0.04,
        0.20,
    ),
    (
        "displayfusion",
        "DisplayFusion",
        "Multi-monitor",
        ItemKind::App,
        &["displayfusion", "monitor"],
        Some("DisplayFusion.exe"),
        0.03,
        0.15,
    ),
    (
        "rufus",
        "Rufus",
        "Bootable USB",
        ItemKind::App,
        &["rufus", "usb", "boot"],
        Some("rufus.exe"),
        0.05,
        0.30,
    ),
    (
        "ventoy",
        "Ventoy",
        "Bootable USB",
        ItemKind::App,
        &["ventoy", "usb"],
        Some("Ventoy2Disk.exe"),
        0.03,
        0.15,
    ),
    (
        "etcher",
        "Balena Etcher",
        "Image flasher",
        ItemKind::App,
        &["etcher", "usb", "flash"],
        Some("balenaEtcher.exe"),
        0.03,
        0.15,
    ),
    (
        "virtualbox",
        "VirtualBox",
        "Virtual machines",
        ItemKind::App,
        &["virtualbox", "vm"],
        Some("VirtualBox.exe"),
        0.04,
        0.20,
    ),
    (
        "vmware",
        "VMware Workstation",
        "Virtual machines",
        ItemKind::App,
        &["vmware", "vm"],
        Some("vmware.exe"),
        0.03,
        0.15,
    ),
    (
        "winscp",
        "WinSCP",
        "File transfer",
        ItemKind::App,
        &["winscp", "ftp", "scp"],
        Some("WinSCP.exe"),
        0.03,
        0.15,
    ),
    (
        "filezilla",
        "FileZilla",
        "FTP client",
        ItemKind::App,
        &["filezilla", "ftp"],
        Some("filezilla.exe"),
        0.03,
        0.15,
    ),
    (
        "wireshark",
        "Wireshark",
        "Network analyser",
        ItemKind::App,
        &["wireshark", "network"],
        Some("Wireshark.exe"),
        0.03,
        0.15,
    ),
    (
        "proc-explorer",
        "Process Explorer",
        "Task manager",
        ItemKind::App,
        &["process explorer", "sysinternals", "task"],
        Some("procexp.exe"),
        0.05,
        0.30,
    ),
    (
        "autoruns",
        "Autoruns",
        "Startup manager",
        ItemKind::App,
        &["autoruns", "startup", "sysinternals"],
        Some("Autoruns.exe"),
        0.04,
        0.20,
    ),
    (
        "wiztree",
        "WizTree",
        "Disk usage",
        ItemKind::App,
        &["wiztree", "disk", "space"],
        Some("WizTree.exe"),
        0.04,
        0.20,
    ),
    (
        "keepass",
        "KeePassXC",
        "Password manager",
        ItemKind::App,
        &["keepass", "password", "vault"],
        Some("KeePassXC.exe"),
        0.05,
        0.30,
    ),
    (
        "bitwarden",
        "Bitwarden",
        "Password manager",
        ItemKind::App,
        &["bitwarden", "password"],
        Some("Bitwarden.exe"),
        0.05,
        0.30,
    ),
    (
        "1password",
        "1Password",
        "Password manager",
        ItemKind::App,
        &["1password", "password"],
        Some("1Password.exe"),
        0.04,
        0.25,
    ),
    (
        "veracrypt",
        "VeraCrypt",
        "Disk encryption",
        ItemKind::App,
        &["veracrypt", "encryption"],
        Some("VeraCrypt.exe"),
        0.04,
        0.20,
    ),
    (
        "autohotkey",
        "AutoHotkey",
        "Automation",
        ItemKind::App,
        &["autohotkey", "macro", "ahk"],
        Some("AutoHotkey64.exe"),
        0.05,
        0.30,
    ),
    (
        "espanso",
        "Espanso",
        "Text expansion",
        ItemKind::App,
        &["espanso", "snippets"],
        Some("espanso.exe"),
        0.03,
        0.10,
    ),
    (
        "revo",
        "Revo Uninstaller",
        "Uninstaller",
        ItemKind::App,
        &["revo", "uninstall"],
        Some("Revo Uninstaller.exe"),
        0.04,
        0.20,
    ),
    // Games.
    (
        "steam",
        "Steam",
        "Games",
        ItemKind::App,
        &["steam", "games"],
        Some("steam.exe"),
        0.08,
        0.60,
    ),
    (
        "epic",
        "Epic Games Launcher",
        "Games",
        ItemKind::App,
        &["epic", "games"],
        Some("EpicGamesLauncher.exe"),
        0.06,
        0.40,
    ),
    (
        "gog",
        "GOG Galaxy",
        "Games",
        ItemKind::App,
        &["gog", "games"],
        Some("GOG Galaxy.exe"),
        0.04,
        0.25,
    ),
    (
        "xbox",
        "Xbox app",
        "Games",
        ItemKind::App,
        &["xbox", "games", "game pass"],
        Some("XboxApp.exe"),
        0.05,
        0.30,
    ),
    (
        "ea",
        "EA app",
        "Games",
        ItemKind::App,
        &["ea", "origin", "games"],
        Some("EAApp.exe"),
        0.04,
        0.25,
    ),
    (
        "battlenet",
        "Battle.net",
        "Games",
        ItemKind::App,
        &["battlenet", "blizzard"],
        Some("Battle.net.exe"),
        0.04,
        0.20,
    ),
    (
        "riot",
        "Riot Client",
        "Games",
        ItemKind::App,
        &["riot", "valorant", "league"],
        Some("Riot Client.exe"),
        0.04,
        0.20,
    ),
    (
        "ubisoft",
        "Ubisoft Connect",
        "Games",
        ItemKind::App,
        &["ubisoft", "uplay"],
        Some("Ubisoft Connect.exe"),
        0.03,
        0.15,
    ),
    (
        "rockstar",
        "Rockstar Games Launcher",
        "Games",
        ItemKind::App,
        &["rockstar", "gta"],
        Some("PlayGTAV.exe"),
        0.03,
        0.10,
    ),
    (
        "minecraft",
        "Minecraft Launcher",
        "Games",
        ItemKind::App,
        &["minecraft", "game"],
        Some("MinecraftLauncher.exe"),
        0.05,
        0.30,
    ),
    (
        "roblox",
        "Roblox Player",
        "Games",
        ItemKind::App,
        &["roblox", "game"],
        Some("RobloxPlayerBeta.exe"),
        0.05,
        0.30,
    ),
    (
        "playnite",
        "Playnite",
        "Game library",
        ItemKind::App,
        &["playnite", "games"],
        Some("Playnite.DesktopApp.exe"),
        0.02,
        0.10,
    ),
    // Cloud, VPN & security.
    (
        "dropbox",
        "Dropbox",
        "File sync",
        ItemKind::App,
        &["dropbox", "files", "sync"],
        Some("Dropbox.exe"),
        0.05,
        0.30,
    ),
    (
        "gdrive",
        "Google Drive",
        "File sync",
        ItemKind::App,
        &["google drive", "drive", "sync"],
        Some("GoogleDriveFS.exe"),
        0.05,
        0.30,
    ),
    (
        "onedrive",
        "OneDrive",
        "File sync",
        ItemKind::App,
        &["onedrive", "files", "sync"],
        Some("OneDrive.exe"),
        0.06,
        0.40,
    ),
    (
        "syncthing",
        "Syncthing",
        "File sync",
        ItemKind::App,
        &["syncthing", "sync"],
        Some("syncthing.exe"),
        0.03,
        0.15,
    ),
    (
        "nextcloud",
        "Nextcloud",
        "File sync",
        ItemKind::App,
        &["nextcloud", "files"],
        Some("nextcloud.exe"),
        0.02,
        0.10,
    ),
    (
        "nordvpn",
        "NordVPN",
        "VPN",
        ItemKind::App,
        &["nordvpn", "vpn"],
        Some("NordVPN.exe"),
        0.05,
        0.30,
    ),
    (
        "mullvad",
        "Mullvad VPN",
        "VPN",
        ItemKind::App,
        &["mullvad", "vpn"],
        Some("MullvadVPN.exe"),
        0.04,
        0.25,
    ),
    (
        "proton-vpn",
        "Proton VPN",
        "VPN",
        ItemKind::App,
        &["proton", "vpn"],
        Some("ProtonVPN.exe"),
        0.04,
        0.25,
    ),
    (
        "tailscale",
        "Tailscale",
        "VPN",
        ItemKind::App,
        &["tailscale", "vpn"],
        Some("tailscale.exe"),
        0.05,
        0.30,
    ),
    (
        "wireguard",
        "WireGuard",
        "VPN",
        ItemKind::App,
        &["wireguard", "vpn"],
        Some("wireguard.exe"),
        0.03,
        0.15,
    ),
    (
        "malwarebytes",
        "Malwarebytes",
        "Antivirus",
        ItemKind::App,
        &["malwarebytes", "antivirus"],
        Some("mbam.exe"),
        0.05,
        0.30,
    ),
    (
        "windows-security",
        "Windows Security",
        "Antivirus",
        ItemKind::App,
        &["windows security", "defender", "antivirus"],
        Some("SecurityHealthSystray.exe"),
        0.06,
        0.40,
    ),
    (
        "bitdefender",
        "Bitdefender",
        "Antivirus",
        ItemKind::App,
        &["bitdefender", "antivirus"],
        Some("bdservicehost.exe"),
        0.03,
        0.15,
    ),
    // Windows apps.
    (
        "store",
        "Microsoft Store",
        "Apps",
        ItemKind::App,
        &["store", "apps", "microsoft store", "install"],
        Some("WinStore.exe"),
        0.07,
        0.45,
    ),
    (
        "file-explorer",
        "File Explorer",
        "Files",
        ItemKind::App,
        &["files", "explorer", "file explorer"],
        Some("explorer.exe"),
        0.08,
        0.55,
    ),
    (
        "calculator",
        "Calculator",
        "Calculations",
        ItemKind::App,
        &["calculator", "calc", "math"],
        Some("Calculator.exe"),
        0.06,
        0.45,
    ),
    (
        "notepad",
        "Notepad",
        "Text editor",
        ItemKind::App,
        &["notepad", "text", "notes"],
        Some("Notepad.exe"),
        0.06,
        0.45,
    ),
    (
        "paint",
        "Paint",
        "Drawing",
        ItemKind::App,
        &["paint", "drawing"],
        Some("PaintStudio.exe"),
        0.05,
        0.35,
    ),
    (
        "photos",
        "Photos",
        "Photos",
        ItemKind::App,
        &["photos", "pictures", "images"],
        Some("Photos.exe"),
        0.05,
        0.35,
    ),
    (
        "snipping",
        "Snipping Tool",
        "Screenshots",
        ItemKind::App,
        &["snipping", "screenshot", "snip"],
        Some("SnippingTool.exe"),
        0.06,
        0.40,
    ),
    (
        "camera",
        "Camera",
        "Photos",
        ItemKind::App,
        &["camera", "photo"],
        Some("Camera.exe"),
        0.04,
        0.25,
    ),
    (
        "clock",
        "Clock",
        "Timers & alarms",
        ItemKind::App,
        &["clock", "timer", "alarm", "stopwatch"],
        Some("Clock.exe"),
        0.05,
        0.30,
    ),
    (
        "weather",
        "Weather",
        "Forecast",
        ItemKind::App,
        &["weather", "forecast"],
        Some("Weather.exe"),
        0.04,
        0.25,
    ),
    (
        "maps",
        "Maps",
        "Directions",
        ItemKind::App,
        &["maps", "directions"],
        Some("Maps.exe"),
        0.03,
        0.15,
    ),
    (
        "control-panel",
        "Control Panel",
        "Settings",
        ItemKind::App,
        &["control panel", "settings"],
        Some("control.exe"),
        0.05,
        0.30,
    ),
    (
        "task-manager",
        "Task Manager",
        "Performance",
        ItemKind::App,
        &["task manager", "performance", "processes"],
        Some("Taskmgr.exe"),
        0.06,
        0.40,
    ),
    (
        "device-manager",
        "Device Manager",
        "Hardware",
        ItemKind::App,
        &["device manager", "hardware", "drivers"],
        Some("devmgmt.msc"),
        0.05,
        0.30,
    ),
    (
        "event-viewer",
        "Event Viewer",
        "Logs",
        ItemKind::App,
        &["event viewer", "logs", "events"],
        Some("eventvwr.exe"),
        0.04,
        0.20,
    ),
    (
        "disk-management",
        "Disk Management",
        "Storage",
        ItemKind::App,
        &["disk management", "storage", "disk"],
        Some("diskmgmt.msc"),
        0.04,
        0.20,
    ),
    (
        "registry-editor",
        "Registry Editor",
        "Registry",
        ItemKind::App,
        &["registry", "editor", "regedit"],
        Some("regedit.exe"),
        0.04,
        0.20,
    ),
    (
        "services",
        "Services",
        "Background services",
        ItemKind::App,
        &["services", "background"],
        Some("services.msc"),
        0.04,
        0.20,
    ),
    (
        "copilot",
        "Copilot",
        "AI assistant",
        ItemKind::App,
        &["copilot", "ai"],
        Some("Copilot.exe"),
        0.05,
        0.30,
    ),
    (
        "hdr-calibration",
        "Windows HDR Calibration",
        "Display calibration",
        ItemKind::App,
        &[
            "windows hdr calibration",
            "hdr",
            "calibration",
            "display",
            "colour",
            "color",
            "monitor",
        ],
        Some("HDRCalibration.exe"),
        0.04,
        0.20,
    ),
    (
        "wifi-app",
        "Wi-Fi",
        "Networks",
        ItemKind::App,
        &["wi-fi", "wifi", "wireless", "network", "internet"],
        Some("WiFiApp.exe"),
        0.05,
        0.35,
    ),
    // Obscure system tools (negative popularity prior; see fuzzy-search.md).
    (
        "app-verifier-wow",
        "Application Verifier (WOW)",
        "Compatibility checker",
        ItemKind::App,
        &[
            "application verifier",
            "wow",
            "compatibility",
            "runtime",
            "system tool",
        ],
        Some("appverif.exe"),
        -0.15,
        0.0,
    ),
    (
        "app-verifier-x64",
        "Application Verifier (X64)",
        "Compatibility checker",
        ItemKind::App,
        &[
            "application verifier",
            "x64",
            "64-bit",
            "compatibility",
            "system tool",
        ],
        Some("appverif.exe"),
        -0.15,
        0.0,
    ),
    (
        "authz-manager",
        "Authorization Manager",
        "Authorisation",
        ItemKind::App,
        &["authorization manager", "authz", "security", "policy"],
        Some("azman.msc"),
        -0.15,
        0.0,
    ),
    (
        "app-cert-kit",
        "Windows App Cert Kit",
        "Certification",
        ItemKind::App,
        &[
            "windows app cert kit",
            "app cert kit",
            "certification",
            "wack",
            "validation",
        ],
        Some("appcert.exe"),
        -0.15,
        0.0,
    ),
    // Commands (Verb + Object; see DESIGN rule in AGENTS.md §8).
    (
        "toggle-hdr",
        "Toggle HDR",
        "Display",
        ItemKind::Command,
        &["hdr", "toggle", "display", "brightness", "monitor"],
        None,
        0.06,
        0.55,
    ),
    (
        "toggle-wifi",
        "Toggle Wi-Fi",
        "Network",
        ItemKind::Command,
        &["toggle", "wi-fi", "wifi", "wireless", "network"],
        None,
        0.06,
        0.50,
    ),
    (
        "sleep",
        "Sleep",
        "Power",
        ItemKind::Command,
        &["sleep", "power", "standby", "nap"],
        None,
        0.05,
        0.60,
    ),
    (
        "next-track",
        "Next Track",
        "Media",
        ItemKind::Command,
        &["next track", "media", "music", "skip"],
        None,
        0.04,
        0.40,
    ),
    (
        "open-recycle-bin",
        "Open Recycle Bin",
        "Files",
        ItemKind::Command,
        &["open", "recycle bin", "trash", "bin"],
        None,
        0.04,
        0.35,
    ),
    (
        "empty-recycle-bin",
        "Empty Recycle Bin",
        "Files",
        ItemKind::Command,
        &["empty", "recycle bin", "trash", "bin", "delete"],
        None,
        0.04,
        0.30,
    ),
    (
        "toggle-system-appearance",
        "Toggle System Appearance",
        "Personalization",
        ItemKind::Command,
        &[
            "toggle",
            "system appearance",
            "dark",
            "light",
            "theme",
            "appearance",
            "dark mode",
            "set",
        ],
        None,
        0.04,
        0.35,
    ),
    (
        "toggle-dark-mode",
        "Toggle Dark Mode",
        "Personalization",
        ItemKind::Command,
        &["toggle", "dark mode", "dark", "theme"],
        None,
        0.05,
        0.45,
    ),
    (
        "toggle-do-not-disturb",
        "Toggle Do Not Disturb",
        "Notifications",
        ItemKind::Command,
        &["toggle", "do not disturb", "focus", "notifications"],
        None,
        0.03,
        0.15,
    ),
    (
        "toggle-bluetooth",
        "Toggle Bluetooth",
        "Devices",
        ItemKind::Command,
        &["toggle", "bluetooth"],
        None,
        0.04,
        0.25,
    ),
    (
        "toggle-airplane-mode",
        "Toggle Airplane Mode",
        "Network",
        ItemKind::Command,
        &["toggle", "airplane mode"],
        None,
        0.03,
        0.15,
    ),
    (
        "toggle-night-light",
        "Toggle Night Light",
        "Display",
        ItemKind::Command,
        &["toggle", "night light", "display"],
        None,
        0.03,
        0.15,
    ),
    (
        "turn-on-vpn",
        "Turn On VPN",
        "Network",
        ItemKind::Command,
        &["turn on", "vpn", "connect"],
        None,
        0.03,
        0.15,
    ),
    (
        "turn-off-vpn",
        "Turn Off VPN",
        "Network",
        ItemKind::Command,
        &["turn off", "vpn", "disconnect"],
        None,
        0.03,
        0.15,
    ),
    (
        "toggle-game-mode",
        "Toggle Game Mode",
        "Gaming",
        ItemKind::Command,
        &["toggle", "game mode", "gaming"],
        None,
        0.02,
        0.10,
    ),
    (
        "restart",
        "Restart",
        "Power",
        ItemKind::Command,
        &["restart", "reboot", "power"],
        None,
        0.04,
        0.30,
    ),
    (
        "shut-down",
        "Shut Down",
        "Power",
        ItemKind::Command,
        &["shut down", "shutdown", "power", "off"],
        None,
        0.04,
        0.30,
    ),
    (
        "lock",
        "Lock",
        "Power",
        ItemKind::Command,
        &["lock", "computer", "secure"],
        None,
        0.04,
        0.30,
    ),
    (
        "log-out",
        "Log Out",
        "Accounts",
        ItemKind::Command,
        &["log out", "sign out"],
        None,
        0.02,
        0.10,
    ),
    (
        "hibernate",
        "Hibernate",
        "Power",
        ItemKind::Command,
        &["hibernate", "power", "sleep"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-camera",
        "Open Camera",
        "Photos",
        ItemKind::Command,
        &["open", "camera", "photo"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-calculator",
        "Open Calculator",
        "Utilities",
        ItemKind::Command,
        &["open", "calculator", "calc"],
        None,
        0.03,
        0.15,
    ),
    (
        "open-clock",
        "Open Clock",
        "Utilities",
        ItemKind::Command,
        &["open", "clock", "timer"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-notepad",
        "Open Notepad",
        "Text editor",
        ItemKind::Command,
        &["open", "notepad", "text"],
        None,
        0.03,
        0.15,
    ),
    (
        "open-settings",
        "Open Settings",
        "System",
        ItemKind::Command,
        &["open", "settings"],
        None,
        0.05,
        0.40,
    ),
    (
        "open-control-panel",
        "Open Control Panel",
        "System",
        ItemKind::Command,
        &["open", "control panel", "settings"],
        None,
        0.03,
        0.15,
    ),
    (
        "open-store",
        "Open Microsoft Store",
        "Apps",
        ItemKind::Command,
        &["open", "microsoft store", "apps"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-task-manager",
        "Open Task Manager",
        "Performance",
        ItemKind::Command,
        &["open", "task manager", "performance"],
        None,
        0.03,
        0.15,
    ),
    (
        "open-device-manager",
        "Open Device Manager",
        "Hardware",
        ItemKind::Command,
        &["open", "device manager", "hardware"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-terminal",
        "Open Terminal",
        "Shell",
        ItemKind::Command,
        &["open", "terminal", "shell"],
        None,
        0.03,
        0.15,
    ),
    (
        "show-desktop",
        "Show Desktop",
        "Windows",
        ItemKind::Command,
        &["show", "desktop", "minimize"],
        None,
        0.03,
        0.15,
    ),
    (
        "minimize-all",
        "Minimize All Windows",
        "Windows",
        ItemKind::Command,
        &["minimize", "all", "windows"],
        None,
        0.02,
        0.10,
    ),
    (
        "maximize-window",
        "Maximize Window",
        "Windows",
        ItemKind::Command,
        &["maximize", "window", "fullscreen"],
        None,
        0.02,
        0.10,
    ),
    (
        "close-window",
        "Close Window",
        "Windows",
        ItemKind::Command,
        &["close", "window"],
        None,
        0.02,
        0.10,
    ),
    (
        "previous-track",
        "Previous Track",
        "Media",
        ItemKind::Command,
        &["previous track", "media", "music", "back"],
        None,
        0.03,
        0.20,
    ),
    (
        "play-pause-media",
        "Play or Pause Media",
        "Media",
        ItemKind::Command,
        &["play", "pause", "media", "music"],
        None,
        0.03,
        0.15,
    ),
    (
        "raise-volume",
        "Raise Volume",
        "Audio",
        ItemKind::Command,
        &["raise", "volume", "louder", "audio"],
        None,
        0.02,
        0.10,
    ),
    (
        "lower-volume",
        "Lower Volume",
        "Audio",
        ItemKind::Command,
        &["lower", "volume", "quieter", "audio"],
        None,
        0.02,
        0.10,
    ),
    (
        "mute-volume",
        "Mute Volume",
        "Audio",
        ItemKind::Command,
        &["mute", "volume", "sound"],
        None,
        0.02,
        0.10,
    ),
    (
        "screenshot",
        "Screenshot",
        "Capture",
        ItemKind::Command,
        &["screenshot", "capture", "snip"],
        None,
        0.04,
        0.30,
    ),
    (
        "record-screen",
        "Record Screen",
        "Capture",
        ItemKind::Command,
        &["record", "screen", "video"],
        None,
        0.02,
        0.10,
    ),
    (
        "search-files",
        "Search Files",
        "Search",
        ItemKind::Command,
        &["search", "files", "find"],
        None,
        0.04,
        0.30,
    ),
    (
        "search-web",
        "Search the Web",
        "Search",
        ItemKind::Command,
        &["search", "web", "google"],
        None,
        0.04,
        0.25,
    ),
    (
        "create-note",
        "Create Note",
        "Notes",
        ItemKind::Command,
        &["create", "note", "new note"],
        None,
        0.02,
        0.10,
    ),
    (
        "copy-file-path",
        "Copy File Path",
        "Files",
        ItemKind::Command,
        &["copy", "file path", "path"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-file-location",
        "Open File Location",
        "Files",
        ItemKind::Command,
        &["open", "file location", "folder"],
        None,
        0.02,
        0.10,
    ),
    (
        "create-shortcut",
        "Create Shortcut",
        "Files",
        ItemKind::Command,
        &["create", "shortcut"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-terminal-here",
        "Open Terminal Here",
        "Shell",
        ItemKind::Command,
        &["open", "terminal", "here", "shell"],
        None,
        0.02,
        0.10,
    ),
    (
        "restart-explorer",
        "Restart Windows Explorer",
        "System",
        ItemKind::Command,
        &["restart", "explorer", "taskbar"],
        None,
        0.02,
        0.10,
    ),
    (
        "end-task",
        "End Task",
        "Processes",
        ItemKind::Command,
        &["end task", "kill", "process", "stop"],
        None,
        0.03,
        0.15,
    ),
    (
        "check-updates",
        "Check for Updates",
        "System",
        ItemKind::Command,
        &["check", "updates", "windows update"],
        None,
        0.04,
        0.25,
    ),
    (
        "update-all-apps",
        "Update All Apps",
        "Apps",
        ItemKind::Command,
        &["update", "apps", "microsoft store"],
        None,
        0.02,
        0.10,
    ),
    (
        "clear-recycle-bin",
        "Clear Recycle Bin",
        "Files",
        ItemKind::Command,
        &["clear", "recycle bin", "trash", "empty"],
        None,
        0.03,
        0.20,
    ),
    (
        "free-up-space",
        "Free Up Space",
        "Storage",
        ItemKind::Command,
        &["free", "space", "cleanup", "storage"],
        None,
        0.02,
        0.10,
    ),
    (
        "disk-cleanup",
        "Run Disk Cleanup",
        "Storage",
        ItemKind::Command,
        &["run", "disk cleanup", "cleanup", "storage"],
        None,
        0.02,
        0.10,
    ),
    (
        "show-hidden-files",
        "Show Hidden Files",
        "Files",
        ItemKind::Command,
        &["show", "hidden", "files"],
        None,
        0.01,
        0.05,
    ),
    (
        "hide-hidden-files",
        "Hide Hidden Files",
        "Files",
        ItemKind::Command,
        &["hide", "hidden", "files"],
        None,
        0.01,
        0.05,
    ),
    (
        "set-wallpaper",
        "Set Desktop Wallpaper",
        "Personalization",
        ItemKind::Command,
        &["set", "wallpaper", "background", "desktop"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-personalization",
        "Open Personalization",
        "Personalization",
        ItemKind::Command,
        &["open", "personalization", "background", "theme"],
        None,
        0.02,
        0.10,
    ),
    (
        "add-bluetooth-device",
        "Add Bluetooth Device",
        "Devices",
        ItemKind::Command,
        &["add", "bluetooth", "pair", "device"],
        None,
        0.02,
        0.10,
    ),
    (
        "forget-bluetooth-device",
        "Forget Bluetooth Device",
        "Devices",
        ItemKind::Command,
        &["forget", "bluetooth", "device", "remove"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-display-settings",
        "Open Display Settings",
        "Display",
        ItemKind::Command,
        &["open", "display", "settings", "resolution"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-sound-settings",
        "Open Sound Settings",
        "Audio",
        ItemKind::Command,
        &["open", "sound", "settings", "audio"],
        None,
        0.02,
        0.10,
    ),
    (
        "switch-audio-output",
        "Switch Audio Output",
        "Audio",
        ItemKind::Command,
        &["switch", "audio", "output", "device"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-bluetooth-settings",
        "Open Bluetooth Settings",
        "Devices",
        ItemKind::Command,
        &["open", "bluetooth", "settings"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-mouse-settings",
        "Open Mouse Settings",
        "Devices",
        ItemKind::Command,
        &["open", "mouse", "settings"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-keyboard-settings",
        "Open Keyboard Settings",
        "Devices",
        ItemKind::Command,
        &["open", "keyboard", "settings"],
        None,
        0.01,
        0.05,
    ),
    (
        "create-virtual-desktop",
        "Create Virtual Desktop",
        "Windows",
        ItemKind::Command,
        &["create", "virtual desktop", "desktop"],
        None,
        0.01,
        0.05,
    ),
    (
        "close-virtual-desktop",
        "Close Virtual Desktop",
        "Windows",
        ItemKind::Command,
        &["close", "virtual desktop", "desktop"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-task-view",
        "Open Task View",
        "Windows",
        ItemKind::Command,
        &["open", "task view", "windows", "desktops"],
        None,
        0.02,
        0.10,
    ),
    (
        "empty-temp-files",
        "Empty Temp Files",
        "Storage",
        ItemKind::Command,
        &["empty", "temp", "files", "cleanup"],
        None,
        0.01,
        0.05,
    ),
    (
        "flush-dns",
        "Flush DNS",
        "Network",
        ItemKind::Command,
        &["flush", "dns", "network"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-network-settings",
        "Open Network Settings",
        "Network",
        ItemKind::Command,
        &["open", "network", "settings"],
        None,
        0.02,
        0.10,
    ),
    (
        "view-wifi-password",
        "View Wi-Fi Password",
        "Network",
        ItemKind::Command,
        &["view", "wi-fi", "wifi", "password"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-notifications",
        "Open Notifications",
        "System",
        ItemKind::Command,
        &["open", "notifications", "alerts"],
        None,
        0.02,
        0.10,
    ),
    (
        "clear-notifications",
        "Clear Notifications",
        "System",
        ItemKind::Command,
        &["clear", "notifications"],
        None,
        0.01,
        0.05,
    ),
    (
        "set-display-scale",
        "Set Display Scale",
        "Display",
        ItemKind::Command,
        &["set", "display", "scale", "size"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-emoji-panel",
        "Open Emoji Panel",
        "Input",
        ItemKind::Command,
        &["open", "emoji", "panel", "symbols"],
        None,
        0.01,
        0.05,
    ),
    (
        "create-restore-point",
        "Create Restore Point",
        "System",
        ItemKind::Command,
        &["create", "restore point", "backup"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-clipboard-history",
        "Open Clipboard History",
        "Clipboard",
        ItemKind::Command,
        &["open", "clipboard", "history"],
        None,
        0.02,
        0.10,
    ),
    (
        "clear-clipboard-history",
        "Clear Clipboard History",
        "Clipboard",
        ItemKind::Command,
        &["clear", "clipboard", "history"],
        None,
        0.01,
        0.05,
    ),
    (
        "toggle-file-extensions",
        "Toggle File Extensions",
        "Files",
        ItemKind::Command,
        &["toggle", "file extensions", "extensions"],
        None,
        0.01,
        0.05,
    ),
    (
        "enable-developer-mode",
        "Enable Developer Mode",
        "System",
        ItemKind::Command,
        &["enable", "developer mode", "developers"],
        None,
        0.01,
        0.05,
    ),
    (
        "disable-developer-mode",
        "Disable Developer Mode",
        "System",
        ItemKind::Command,
        &["disable", "developer mode", "developers"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-downloads",
        "Open Downloads Folder",
        "Files",
        ItemKind::Command,
        &["open", "downloads", "folder"],
        None,
        0.02,
        0.10,
    ),
    (
        "open-documents",
        "Open Documents Folder",
        "Files",
        ItemKind::Command,
        &["open", "documents", "folder"],
        None,
        0.02,
        0.10,
    ),
    (
        "empty-downloads",
        "Empty Downloads Folder",
        "Files",
        ItemKind::Command,
        &["empty", "downloads", "folder", "cleanup"],
        None,
        0.01,
        0.05,
    ),
    (
        "toggle-accessibility",
        "Toggle Accessibility",
        "Accessibility",
        ItemKind::Command,
        &["toggle", "accessibility"],
        None,
        0.01,
        0.05,
    ),
    (
        "open-on-screen-keyboard",
        "Open On-Screen Keyboard",
        "Accessibility",
        ItemKind::Command,
        &["open", "on-screen keyboard", "keyboard"],
        None,
        0.01,
        0.05,
    ),
    (
        "start-dictation",
        "Start Dictation",
        "Input",
        ItemKind::Command,
        &["start", "dictation", "voice"],
        None,
        0.01,
        0.05,
    ),
    (
        "quit-all-apps",
        "Quit All Apps",
        "Processes",
        ItemKind::Command,
        &["quit", "all", "apps", "close"],
        None,
        0.01,
        0.05,
    ),
    // Settings pages.
    (
        "hdr-settings",
        "HDR Settings",
        "Display",
        ItemKind::Setting,
        &["hdr", "display", "settings", "display settings", "monitor"],
        None,
        0.03,
        0.25,
    ),
    (
        "sleep-displays",
        "Sleep Displays",
        "Power",
        ItemKind::Setting,
        &[
            "sleep",
            "displays",
            "display",
            "power",
            "screen off",
            "hibernate",
        ],
        None,
        0.03,
        0.20,
    ),
    (
        "change-sleep-timeout",
        "Change When the Computer Sleeps",
        "Power",
        ItemKind::Setting,
        &[
            "change",
            "sleep",
            "computer sleeps",
            "power",
            "timeout",
            "standby",
        ],
        None,
        0.03,
        0.20,
    ),
    (
        "show-hide-extensions",
        "Show or Hide File Extensions",
        "File Explorer",
        ItemKind::Setting,
        &["show", "hide", "file extensions", "extensions", "explorer"],
        None,
        0.02,
        0.10,
    ),
    (
        "wifi-settings",
        "Wi-Fi Settings",
        "Network",
        ItemKind::Setting,
        &[
            "wi-fi",
            "wifi",
            "wireless",
            "settings",
            "network settings",
            "internet",
        ],
        None,
        0.04,
        0.30,
    ),
    (
        "colors-dark-mode",
        "Colors (Dark mode)",
        "Personalization",
        ItemKind::Setting,
        &[
            "dark",
            "dark mode",
            "theme",
            "appearance",
            "colors",
            "set",
            "personalization",
        ],
        None,
        0.04,
        0.30,
    ),
    (
        "display",
        "Display",
        "System",
        ItemKind::Setting,
        &["display", "resolution", "monitor", "screen"],
        None,
        0.04,
        0.30,
    ),
    (
        "sound",
        "Sound",
        "System",
        ItemKind::Setting,
        &["sound", "audio", "volume"],
        None,
        0.04,
        0.30,
    ),
    (
        "bluetooth",
        "Bluetooth",
        "Devices",
        ItemKind::Setting,
        &["bluetooth", "devices"],
        None,
        0.04,
        0.30,
    ),
    (
        "printers",
        "Printers & scanners",
        "Devices",
        ItemKind::Setting,
        &["printers", "scanners", "print", "scan"],
        None,
        0.02,
        0.10,
    ),
    (
        "mouse",
        "Mouse",
        "Devices",
        ItemKind::Setting,
        &["mouse", "pointer"],
        None,
        0.02,
        0.10,
    ),
    (
        "keyboard",
        "Keyboard",
        "Devices",
        ItemKind::Setting,
        &["keyboard"],
        None,
        0.02,
        0.10,
    ),
    (
        "touchpad",
        "Touchpad",
        "Devices",
        ItemKind::Setting,
        &["touchpad"],
        None,
        0.01,
        0.05,
    ),
    (
        "pen-ink",
        "Pen & Windows Ink",
        "Devices",
        ItemKind::Setting,
        &["pen", "windows ink"],
        None,
        0.01,
        0.05,
    ),
    (
        "usb",
        "USB",
        "Devices",
        ItemKind::Setting,
        &["usb"],
        None,
        0.01,
        0.05,
    ),
    (
        "power-battery",
        "Power & battery",
        "System",
        ItemKind::Setting,
        &["power", "battery", "sleep"],
        None,
        0.03,
        0.15,
    ),
    (
        "storage",
        "Storage",
        "System",
        ItemKind::Setting,
        &["storage", "disk", "space"],
        None,
        0.03,
        0.15,
    ),
    (
        "multitasking",
        "Multitasking",
        "System",
        ItemKind::Setting,
        &["multitasking", "snap", "window"],
        None,
        0.02,
        0.10,
    ),
    (
        "notifications",
        "Notifications",
        "System",
        ItemKind::Setting,
        &["notifications", "alerts"],
        None,
        0.03,
        0.15,
    ),
    (
        "activation",
        "Activation",
        "System",
        ItemKind::Setting,
        &["activation", "license"],
        None,
        0.02,
        0.10,
    ),
    (
        "troubleshooting",
        "Troubleshooting",
        "System",
        ItemKind::Setting,
        &["troubleshooting", "fix"],
        None,
        0.02,
        0.10,
    ),
    (
        "recovery",
        "Recovery",
        "System",
        ItemKind::Setting,
        &["recovery", "reset", "restore"],
        None,
        0.02,
        0.10,
    ),
    (
        "about",
        "About",
        "System",
        ItemKind::Setting,
        &["about", "windows version"],
        None,
        0.02,
        0.10,
    ),
    (
        "windows-update",
        "Windows Update",
        "System",
        ItemKind::Setting,
        &["windows update", "updates"],
        None,
        0.05,
        0.35,
    ),
    (
        "date-time",
        "Date & time",
        "System",
        ItemKind::Setting,
        &["date", "time"],
        None,
        0.02,
        0.10,
    ),
    (
        "language-region",
        "Language & region",
        "Time & language",
        ItemKind::Setting,
        &["language", "region", "locale"],
        None,
        0.02,
        0.10,
    ),
    (
        "colors",
        "Colors",
        "Personalization",
        ItemKind::Setting,
        &["colors", "theme", "accent"],
        None,
        0.02,
        0.10,
    ),
    (
        "themes",
        "Themes",
        "Personalization",
        ItemKind::Setting,
        &["themes", "theme"],
        None,
        0.02,
        0.10,
    ),
    (
        "start",
        "Start",
        "Personalization",
        ItemKind::Setting,
        &["start", "taskbar"],
        None,
        0.02,
        0.10,
    ),
    (
        "taskbar",
        "Taskbar",
        "Personalization",
        ItemKind::Setting,
        &["taskbar"],
        None,
        0.02,
        0.10,
    ),
    (
        "background",
        "Background",
        "Personalization",
        ItemKind::Setting,
        &["background", "wallpaper"],
        None,
        0.02,
        0.10,
    ),
    (
        "lock-screen",
        "Lock screen",
        "Personalization",
        ItemKind::Setting,
        &["lock screen"],
        None,
        0.01,
        0.05,
    ),
    (
        "fonts",
        "Fonts",
        "Personalization",
        ItemKind::Setting,
        &["fonts"],
        None,
        0.01,
        0.05,
    ),
    (
        "installed-apps",
        "Installed apps",
        "Apps",
        ItemKind::Setting,
        &["installed apps", "apps", "uninstall"],
        None,
        0.03,
        0.15,
    ),
    (
        "default-apps",
        "Default apps",
        "Apps",
        ItemKind::Setting,
        &["default apps", "apps"],
        None,
        0.02,
        0.10,
    ),
    (
        "optional-features",
        "Optional features",
        "Apps",
        ItemKind::Setting,
        &["optional features", "windows features"],
        None,
        0.02,
        0.10,
    ),
    (
        "your-info",
        "Your info",
        "Accounts",
        ItemKind::Setting,
        &["your info", "account"],
        None,
        0.01,
        0.05,
    ),
    (
        "email-accounts",
        "Email & accounts",
        "Accounts",
        ItemKind::Setting,
        &["email", "accounts", "account"],
        None,
        0.02,
        0.10,
    ),
    (
        "sign-in-options",
        "Sign-in options",
        "Accounts",
        ItemKind::Setting,
        &["sign-in", "sign in", "password", "pin", "hello"],
        None,
        0.02,
        0.10,
    ),
    (
        "windows-backup",
        "Windows backup",
        "Accounts",
        ItemKind::Setting,
        &["backup", "onedrive"],
        None,
        0.02,
        0.10,
    ),
    (
        "sync-settings",
        "Sync your settings",
        "Accounts",
        ItemKind::Setting,
        &["sync", "settings"],
        None,
        0.01,
        0.05,
    ),
    (
        "game-mode",
        "Game Mode",
        "Gaming",
        ItemKind::Setting,
        &["game mode", "gaming"],
        None,
        0.02,
        0.10,
    ),
    (
        "game-bar",
        "Game Bar",
        "Gaming",
        ItemKind::Setting,
        &["game bar", "xbox"],
        None,
        0.01,
        0.05,
    ),
    (
        "captures",
        "Captures",
        "Gaming",
        ItemKind::Setting,
        &["captures", "recording"],
        None,
        0.01,
        0.05,
    ),
    (
        "vision",
        "Vision",
        "Accessibility",
        ItemKind::Setting,
        &["vision", "magnifier", "screen reader"],
        None,
        0.01,
        0.05,
    ),
    (
        "hearing",
        "Hearing",
        "Accessibility",
        ItemKind::Setting,
        &["hearing"],
        None,
        0.01,
        0.05,
    ),
    (
        "interaction",
        "Interaction",
        "Accessibility",
        ItemKind::Setting,
        &["interaction"],
        None,
        0.01,
        0.05,
    ),
    (
        "speech",
        "Speech",
        "Accessibility",
        ItemKind::Setting,
        &["speech", "voice"],
        None,
        0.01,
        0.05,
    ),
    (
        "location",
        "Location",
        "Privacy",
        ItemKind::Setting,
        &["location", "privacy"],
        None,
        0.01,
        0.05,
    ),
    (
        "camera-access",
        "Camera access",
        "Privacy",
        ItemKind::Setting,
        &["camera", "privacy"],
        None,
        0.01,
        0.05,
    ),
    (
        "microphone-access",
        "Microphone access",
        "Privacy",
        ItemKind::Setting,
        &["microphone", "privacy"],
        None,
        0.01,
        0.05,
    ),
    (
        "privacy-general",
        "Privacy & security",
        "Privacy",
        ItemKind::Setting,
        &["privacy", "security"],
        None,
        0.01,
        0.05,
    ),
    (
        "ethernet",
        "Ethernet",
        "Network",
        ItemKind::Setting,
        &["ethernet", "network", "wired"],
        None,
        0.01,
        0.05,
    ),
    (
        "vpn-settings",
        "VPN",
        "Network",
        ItemKind::Setting,
        &["vpn", "network"],
        None,
        0.01,
        0.05,
    ),
    (
        "mobile-hotspot",
        "Mobile hotspot",
        "Network",
        ItemKind::Setting,
        &["mobile hotspot", "hotspot", "tethering"],
        None,
        0.01,
        0.05,
    ),
    (
        "airplane-mode",
        "Airplane mode",
        "Network",
        ItemKind::Setting,
        &["airplane mode", "flight"],
        None,
        0.01,
        0.05,
    ),
    (
        "nearby-sharing",
        "Nearby sharing",
        "Network",
        ItemKind::Setting,
        &["nearby sharing", "share"],
        None,
        0.01,
        0.05,
    ),
    (
        "data-usage",
        "Data usage",
        "Network",
        ItemKind::Setting,
        &["data usage", "metered"],
        None,
        0.01,
        0.05,
    ),
    (
        "proxy",
        "Proxy server",
        "Network",
        ItemKind::Setting,
        &["proxy", "server"],
        None,
        0.01,
        0.05,
    ),
    (
        "copilot-settings",
        "Copilot Settings",
        "AI",
        ItemKind::Setting,
        &["copilot", "ai"],
        None,
        0.01,
        0.05,
    ),
    (
        "for-developers",
        "For developers",
        "System",
        ItemKind::Setting,
        &["developers", "developer mode"],
        None,
        0.01,
        0.05,
    ),
    (
        "device-encryption",
        "Device encryption",
        "Privacy",
        ItemKind::Setting,
        &["encryption", "bitlocker"],
        None,
        0.01,
        0.05,
    ),
    (
        "find-my-device",
        "Find my device",
        "Privacy",
        ItemKind::Setting,
        &["find my device", "locate"],
        None,
        0.01,
        0.05,
    ),
    (
        "activity-history",
        "Activity history",
        "Privacy",
        ItemKind::Setting,
        &["activity history"],
        None,
        0.01,
        0.05,
    ),
];

/// Builds one owned FixtureItem from a catalog row. Aliases are derived
/// as the exe stem for apps, so `code` also answers to `code.exe`.
fn item_from_row(row: &CatalogRow) -> FixtureItem {
    let (id, title, subtitle, kind, keywords, exe, popularity_prior, frecency) = *row;
    let mut aliases: Vec<String> = Vec::new();
    if let Some(exe_name) = exe {
        if let Some(stem) = exe_name.strip_suffix(".exe") {
            aliases.push(stem.to_ascii_lowercase());
        }
    }
    // A couple of hand-checked short forms ranking relies on.
    if id == "vscode" {
        aliases.push("vsc".to_owned());
    }
    FixtureItem {
        id: id.to_owned(),
        title: title.to_owned(),
        subtitle: subtitle.to_owned(),
        kind,
        keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
        aliases,
        exe: exe.map(str::to_owned),
        popularity_prior,
        frecency,
    }
}

/// The full `apps:realistic-pc` catalog with the baseline frecency profile.
///
/// Deterministic: same tables, same order, every call.
pub fn realistic_pc_apps() -> Vec<FixtureItem> {
    CATALOG.iter().map(item_from_row).collect()
}

/// The `apps:realistic-pc` catalog with a frecency profile applied.
///
/// The `arc-heavy` profile gives Arc the maximum frecency and clears the
/// obscure tools, matching the `query = "a"` case in `tests/ranking.toml`;
/// `"none"` clears every frecency score; any other value (including `""`)
/// keeps the baseline.
pub fn realistic_pc_apps_with_frecency(profile: &str) -> Vec<FixtureItem> {
    let mut apps = realistic_pc_apps();
    match profile {
        FRECENCY_ARC_HEAVY => {
            for item in &mut apps {
                if item.id == "arc" {
                    item.frecency = 1.0;
                } else if item.is_obscure() {
                    item.frecency = 0.0;
                } else if item.id == "vscode" {
                    item.frecency = 0.9;
                }
            }
        }
        "none" => {
            for item in &mut apps {
                item.frecency = 0.0;
            }
        }
        _ => {}
    }
    apps
}

/// The most frequent item under `profile`, by `(frecency, popularity)`.
///
/// Lets scenarios assert the `arc-heavy` winner without ranking.
pub fn most_frequent(profile: &str) -> Option<FixtureItem> {
    realistic_pc_apps_with_frecency(profile)
        .into_iter()
        .max_by(|a, b| {
            a.frecency
                .partial_cmp(&b.frecency)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.popularity_prior.total_cmp(&b.popularity_prior))
        })
}

/// Every catalog title, sorted (for coverage assertions and dumps).
pub fn catalog_titles() -> Vec<String> {
    let mut titles: Vec<String> = realistic_pc_apps()
        .iter()
        .map(|item| item.title.clone())
        .collect();
    titles.sort();
    titles
}

/// Finds a catalog entry by exact title, if present.
pub fn catalog_by_title(title: &str) -> Option<FixtureItem> {
    realistic_pc_apps()
        .into_iter()
        .find(|item| item.title == title)
}

/// Finds a catalog entry by stable id, if present.
pub fn catalog_by_id(id: &str) -> Option<FixtureItem> {
    realistic_pc_apps().into_iter().find(|item| item.id == id)
}
// ---- files:realistic-tree -----------------------------------------------

/// Whether a [`FixtureFile`] is a file or a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    /// A regular file.
    File,
    /// A directory.
    Folder,
}

impl FileKind {
    /// Stable string form used in scenario and state dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
        }
    }
}

/// One fake file-tree entry: a Windows path with size and age metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureFile {
    /// Full Windows path with backslashes (`C:\\Users\\dev\\...`).
    pub path: String,
    /// Whether this is a file or a folder.
    pub kind: FileKind,
    /// Size in bytes (0 for folders).
    pub size_bytes: u64,
    /// Days since last modification.
    pub modified_days_ago: u32,
}

impl FixtureFile {
    /// File or folder name (portion after the last backslash).
    pub fn file_name(&self) -> &str {
        match self.path.rfind('\\') {
            Some(index) => &self.path[index + 1..],
            None => self.path.as_str(),
        }
    }

    /// Extension in lowercase, without the dot (`pdf`); empty for folders.
    pub fn extension(&self) -> &str {
        let name = self.file_name();
        match name.rfind('.') {
            Some(index) if index > 0 => &name[index + 1..],
            _ => "",
        }
    }

    /// Whether the name (lowercased) contains `needle` (already lowercase).
    pub fn name_contains(&self, needle: &str) -> bool {
        self.file_name().to_ascii_lowercase().contains(needle)
    }

    /// Layer of down-ranking advice for search: `true` for paths under
    /// build, vendor and cache directories (see `fuzzy-search.md`).
    pub fn is_under_vendor_dir(&self) -> bool {
        let path = self.path.to_ascii_lowercase();
        [
            "\\target\\",
            "\\node_modules\\",
            "\\.git\\",
            "\\dist\\",
            "\\build\\",
            "\\obj\\",
            "\\packages\\",
            "\\appcache\\",
        ]
        .iter()
        .any(|segment| path.contains(segment))
    }
}

/// Fixed seed: the file tree is a pure function of [`REALISTIC_TREE_COUNT`].
const FILE_TREE_SEED: u64 = 0x5EED_2026_0029;

/// The curated seed entries plus synthetic fill, exactly
/// [`REALISTIC_TREE_COUNT`] long, in one deterministic pass.
///
/// Curated entries carry the exact basenames ranking searches for
/// (`hdr_ui_spv.h` under `target\\` and `node_modules\\`, `invoice*.pdf`
/// files, `%appdata%` folders); the rest is generated from small word banks
/// with a splitmix64 PRNG, with the loop index embedded in every synthetic
/// stem so paths are unique by construction. Generation is one allocation
/// per file, so 50k entries land in milliseconds with no disk I/O.
pub fn realistic_tree_files() -> Vec<FixtureFile> {
    let mut files = curated_files();
    let mut state = FILE_TREE_SEED;
    let start = files.len();
    for index in start..REALISTIC_TREE_COUNT {
        files.push(synthetic_file(&mut state, index));
    }
    files
}

/// The hand-written entries every ranking case needs verbatim.
fn curated_files() -> Vec<FixtureFile> {
    let file = |path: &str, size_bytes: u64, days: u32| FixtureFile {
        path: path.to_owned(),
        kind: FileKind::File,
        size_bytes,
        modified_days_ago: days,
    };
    let folder = |path: &str| FixtureFile {
        path: path.to_owned(),
        kind: FileKind::Folder,
        size_bytes: 0,
        modified_days_ago: 30,
    };
    vec![
        // Deep build/vendor/cache paths the `hdr` case down-ranks.
        file(
            r"C:\Projects\zug\target\release\build\zug-hdr\hdr_ui_spv.h",
            412,
            3,
        ),
        file(
            r"C:\Projects\zug\target\debug\build\zug-hdr\out\hdr_ui_spv.h",
            412,
            1,
        ),
        file(
            r"C:\Users\dev\Projects\hdr-ui\node_modules\hdr-ui\dist\hdr_ui_spv.h",
            380,
            45,
        ),
        file(
            r"C:\Users\dev\Projects\hdr-ui\node_modules\.pnpm\hdr-ui@1.4.2\hdr_ui_spv.h",
            380,
            45,
        ),
        file(
            r"C:\Projects\zug\target\release\deps\hdr_ui_spv.d",
            3_201,
            3,
        ),
        file(
            r"C:\Users\dev\Projects\hdr-ui\node_modules\react\cjs\react.development.js",
            92_114,
            12,
        ),
        // Invoice PDFs the `ext:pdf invoice` case filters on.
        file(
            r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf",
            48_211,
            210,
        ),
        file(
            r"C:\Users\dev\Documents\Invoices\invoice-2025-02.pdf",
            51_902,
            181,
        ),
        file(
            r"C:\Users\dev\Documents\Invoices\invoice-2025-03.pdf",
            47_330,
            150,
        ),
        file(
            r"C:\Users\dev\Documents\Invoices\invoice-acme-march.pdf",
            66_418,
            95,
        ),
        file(r"C:\Users\dev\Downloads\invoice-paid-2025.pdf", 39_881, 22),
        file(r"C:\Users\dev\Desktop\invoice-draft.pdf", 12_044, 2),
        // Path-mode folders (`%appdata%` and friends).
        folder(r"C:\Users\dev\AppData"),
        folder(r"C:\Users\dev\AppData\Roaming"),
        folder(r"C:\Users\dev\AppData\Local"),
        folder(r"C:\Users\dev\Documents"),
        folder(r"C:\Users\dev\Documents\Invoices"),
        folder(r"C:\Users\dev\Downloads"),
        folder(r"C:\Users\dev\Desktop"),
        folder(r"C:\Users\dev\Pictures"),
        folder(r"C:\Users\dev\Music"),
        folder(r"C:\Users\dev\Videos"),
        // A few ordinary top-level files for variety.
        file(r"C:\Users\dev\Documents\notes.md", 1_204, 1),
        file(r"C:\Users\dev\Desktop\screenshot-2026.png", 1_842_311, 0),
    ]
}

/// splitmix64 step: one `u64` of deterministic randomness per call.
fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Picks one bank entry with the running PRNG.
fn pick<'a>(state: &mut u64, bank: &'a [&'a str]) -> &'a str {
    bank[(next_u64(state) % bank.len() as u64) as usize]
}

const ROOTS: &[&str] = &[r"C:\Users\dev", r"C:\Users\dev\OneDrive", r"D:\Projects"];
const HOME_DIRS: &[&str] = &[
    "Documents",
    "Projects",
    "Downloads",
    "Desktop",
    "Pictures",
    "Music",
    "Videos",
    r"AppData\Roaming",
    r"AppData\Local",
];
const PROJECTS: &[&str] = &[
    "zug",
    "hdr-ui",
    "invoice-app",
    "photo-lab",
    "blog",
    "game-mod",
    "backup",
    "config",
    "scripts",
    "dotfiles",
];
const VENDOR_SEGMENTS: &[&str] = &[
    "target",
    "node_modules",
    ".git",
    "dist",
    "build",
    "bin",
    "obj",
    "packages",
];
const STEMS: &[&str] = &[
    "report", "notes", "build", "log", "spec", "design", "backup", "invoice", "photo", "video",
    "music", "config", "cache", "export", "archive", "draft", "final", "budget", "contract",
    "meeting",
];
const EXTENSIONS: &[&str] = &[
    "pdf", "txt", "md", "rs", "h", "js", "json", "log", "png", "jpg", "mp3", "mp4", "zip", "toml",
    "html", "css",
];

/// One synthetic entry; `index` guarantees a unique leaf name.
fn synthetic_file(state: &mut u64, index: usize) -> FixtureFile {
    let root = pick(state, ROOTS);
    let dir = pick(state, HOME_DIRS);
    // Every eighth entry dives into a project, and every third of those
    // into a build/vendor/cache subtree: the deep-path shape ranking
    // down-ranks (`hdr_ui_spv.h` lives here too, as a curated entry).
    let mut segments: Vec<String> = Vec::new();
    if index.is_multiple_of(8) {
        segments.push(pick(state, PROJECTS).to_owned());
        if index.is_multiple_of(4) {
            segments.push(pick(state, VENDOR_SEGMENTS).to_owned());
            if index.is_multiple_of(12) {
                segments.push(pick(state, &["debug", "release", "cache", "deps"]).to_owned());
            }
        }
    }
    // Every 23rd synthetic entry is a folder; every 97th is an invoice PDF.
    if index.is_multiple_of(23) {
        let leaf = format!(
            "{}_{index:05}",
            pick(state, &["data", "snapshot", "export", "archive"])
        );
        segments.push(leaf);
        return FixtureFile {
            path: join_path(root, dir, &segments),
            kind: FileKind::Folder,
            size_bytes: 0,
            modified_days_ago: (next_u64(state) % 365) as u32,
        };
    }
    let mut stem = pick(state, STEMS).to_owned();
    let mut extension = pick(state, EXTENSIONS).to_owned();
    // Invoice-named files are always pdfs, so name+extension filters
    // (`ext:pdf invoice`) never drift.
    if stem == "invoice" {
        extension = "pdf".to_owned();
    }
    if index.is_multiple_of(97) {
        stem.push_str(&format!("_2025_{index:04}"));
        extension = "pdf".to_owned();
    } else if index.is_multiple_of(61) {
        stem.push_str(&format!("_copy_{index:04}"));
    } else {
        stem.push_str(&format!("_{index:05}"));
    }
    let leaf = format!("{stem}.{extension}");
    let size_bytes = (next_u64(state) % 4_000_000) + 1;
    let mut path = join_path(root, dir, &segments);
    path.push('\\');
    path.push_str(&leaf);
    FixtureFile {
        path,
        kind: FileKind::File,
        size_bytes,
        modified_days_ago: (next_u64(state) % 365) as u32,
    }
}

/// Joins path segments with single backslashes.
fn join_path(root: &str, dir: &str, segments: &[String]) -> String {
    let mut path = format!("{root}\\{dir}");
    for segment in segments {
        path.push('\\');
        path.push_str(segment);
    }
    path
}

/// Every entry whose name contains `needle` (lowercase, for file filters
/// like `ext:pdf invoice`).
pub fn files_by_name_containing<'a>(
    files: &'a [FixtureFile],
    needle: &str,
) -> Vec<&'a FixtureFile> {
    let needle = needle.to_ascii_lowercase();
    files
        .iter()
        .filter(|file| file.name_contains(&needle))
        .collect()
}

/// The entry at an exact (case-insensitive) path, if present.
pub fn find_file<'a>(files: &'a [FixtureFile], path: &str) -> Option<&'a FixtureFile> {
    let wanted = path.to_ascii_lowercase();
    files
        .iter()
        .find(|file| file.path.to_ascii_lowercase() == wanted)
}
// ---- fake clipboard -----------------------------------------------------

/// What a clipboard entry holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipboardKind {
    /// Plain text.
    Text,
    /// An image (metadata only; the pixels are never decoded in lab).
    Image,
    /// A URL.
    Link,
    /// Credentials or secrets; never logged verbatim in lab.
    Sensitive,
}

impl ClipboardKind {
    /// Stable string form used in scenario and state dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Link => "link",
            Self::Sensitive => "sensitive",
        }
    }
}

/// One fake clipboard-history entry (newest last). `text` is redacted at
/// display time for [`ClipboardKind::Sensitive`] entries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    /// Stable id (`clip-01`, ...).
    pub id: String,
    /// What the entry holds.
    pub kind: ClipboardKind,
    /// The payload (image entries carry `WxH` metadata instead of pixels).
    pub text: String,
    /// Minutes before the scenario started (fake; see [`FakeClock`]).
    pub created_minutes_ago: u32,
    /// Which app copied it.
    pub source_app: String,
}

impl ClipboardEntry {
    /// Display text: sensitive payloads are masked, everything else verbatim.
    pub fn display_text(&self) -> String {
        match self.kind {
            ClipboardKind::Sensitive => "[redacted]".to_owned(),
            _ => self.text.clone(),
        }
    }

    /// Whether this entry must stay out of logs and screenshots.
    pub fn is_sensitive(&self) -> bool {
        self.kind == ClipboardKind::Sensitive
    }
}

/// Fake clipboard history: text, image metadata, links and one sensitive
/// entry, newest last. Deterministic, newest last.
pub fn fake_clipboard_history() -> Vec<ClipboardEntry> {
    let entry =
        |id: &str, kind: ClipboardKind, text: &str, minutes: u32, app: &str| ClipboardEntry {
            id: id.to_owned(),
            kind,
            text: text.to_owned(),
            created_minutes_ago: minutes,
            source_app: app.to_owned(),
        };
    vec![
        entry(
            "clip-01",
            ClipboardKind::Text,
            "todo: hdr calibration screenshots",
            240,
            "Notepad++",
        ),
        entry(
            "clip-02",
            ClipboardKind::Link,
            "https://example.com/invoice-2025-03.pdf",
            190,
            "Arc",
        ),
        entry(
            "clip-03",
            ClipboardKind::Image,
            "1920x1080 PNG 1.2 MB screenshot.png",
            150,
            "Snipping Tool",
        ),
        entry(
            "clip-04",
            ClipboardKind::Text,
            "cargo xtask lab --filter srch-02",
            120,
            "Windows Terminal",
        ),
        entry(
            "clip-05",
            ClipboardKind::Link,
            "https://example.com/raycast-launcher",
            90,
            "Microsoft Edge",
        ),
        entry(
            "clip-06",
            ClipboardKind::Sensitive,
            "ghp_fake_token_redacted",
            60,
            "KeePassXC",
        ),
        entry(
            "clip-07",
            ClipboardKind::Image,
            "1024x1024 PNG 940 KB logo.png",
            35,
            "ShareX",
        ),
        entry(
            "clip-08",
            ClipboardKind::Text,
            r#"["fixture", "HDR"]"#,
            12,
            "Visual Studio Code",
        ),
        entry(
            "clip-09",
            ClipboardKind::Link,
            "https://example.com/windows-hdr-guide",
            4,
            "Arc",
        ),
        entry(
            "clip-10",
            ClipboardKind::Sensitive,
            "api_key=sk-fake-redacted",
            1,
            "Git",
        ),
    ]
}

/// Only the non-sensitive entries, in copy order.
pub fn clipboard_history_public() -> Vec<ClipboardEntry> {
    fake_clipboard_history()
        .into_iter()
        .filter(|entry| !entry.is_sensitive())
        .collect()
}

// ---- fake windows -------------------------------------------------------

/// One fake top-level window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureWindow {
    /// Owning app title (`Arc`, `Visual Studio Code`, ...).
    pub app: String,
    /// Window title.
    pub title: String,
    /// Fake handle (stable in lab; never `0`).
    pub hwnd: u64,
    /// Which monitor the window sits on (0 = primary).
    pub monitor: u32,
    /// `(left, top, width, height)` in virtual-desktop pixels.
    pub bounds: (i32, i32, u32, u32),
    /// Exactly one window is foreground.
    pub is_foreground: bool,
}

impl FixtureWindow {
    /// `(width, height)` of the window rect.
    pub fn size(&self) -> (u32, u32) {
        (self.bounds.2, self.bounds.3)
    }
}

/// Fake window list: eight windows across two monitors, one foreground.
/// Deterministic order; handles are stable `0x...` values.
pub fn fake_windows() -> Vec<FixtureWindow> {
    let window = |app: &str,
                  title: &str,
                  hwnd: u64,
                  monitor: u32,
                  left: i32,
                  top: i32,
                  width: u32,
                  height: u32,
                  is_foreground: bool| FixtureWindow {
        app: app.to_owned(),
        title: title.to_owned(),
        hwnd,
        monitor,
        bounds: (left, top, width, height),
        is_foreground,
    };
    vec![
        window(
            "Arc",
            "hdr-ui - Google Search",
            0x1001_A001,
            0,
            0,
            0,
            1920,
            1040,
            true,
        ),
        window(
            "Visual Studio Code",
            "main.rs - zug-app",
            0x1001_A002,
            0,
            40,
            40,
            1280,
            800,
            false,
        ),
        window(
            "Microsoft Teams",
            "Zug standup",
            0x1001_A003,
            0,
            80,
            80,
            900,
            640,
            false,
        ),
        window(
            "Spotify",
            "Your Top Mixes",
            0x1001_A004,
            0,
            120,
            120,
            1100,
            720,
            false,
        ),
        window(
            "File Explorer",
            "Documents",
            0x1001_B001,
            1,
            1920,
            0,
            1440,
            900,
            false,
        ),
        window(
            "Windows Terminal",
            "cargo xtask lab",
            0x1001_B002,
            1,
            1960,
            40,
            1200,
            800,
            false,
        ),
        window(
            "Notepad++",
            "notes.md",
            0x1001_B003,
            1,
            2000,
            80,
            900,
            600,
            false,
        ),
        window(
            "Google Chrome",
            "invoice-2025-03.pdf",
            0x1001_B004,
            1,
            2040,
            120,
            1100,
            700,
            false,
        ),
    ]
}

/// Every fake window on one monitor, in list order.
pub fn fake_windows_on_monitor(monitor: u32) -> Vec<FixtureWindow> {
    fake_windows()
        .into_iter()
        .filter(|window| window.monitor == monitor)
        .collect()
}

/// The one foreground fake window.
pub fn fake_foreground_window() -> Option<FixtureWindow> {
    fake_windows()
        .into_iter()
        .find(|window| window.is_foreground)
}
// ---- fake AI provider ---------------------------------------------------

/// One streamed token of a [`FakeAiProvider`] answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiChunk {
    /// Position in the stream (`0` = first chunk).
    pub index: usize,
    /// Markdown text for this chunk (may be empty for a closing chunk).
    pub text: String,
    /// Whether this is the final chunk ([`AiChunk::is_final`]).
    pub is_final: bool,
}

/// The fake AI provider: streams canned markdown chunks deterministically.
///
/// [`FakeAiProvider::new`] takes explicit chunks (tests inject their own);
/// [`FakeAiProvider::canned`] uses the built-in HDR-setup answer (heading,
/// list, code fence and table). Every call returns the same chunks for the
/// same input — no network, no randomness, no wall time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeAiProvider {
    chunks: Vec<String>,
}

/// The canned markdown answer, one chunk per [`FakeAiProvider`] line.
///
/// Chunks are markdown fragments that concatenate verbatim into the full
/// answer (headings, bold, a list, a fenced code block, a table).
pub fn canned_markdown() -> Vec<String> {
    vec![
        "## Summary\n\n".to_owned(),
        "Here is the **HDR** setup for Windows 11:\n\n".to_owned(),
        "- Open **Settings \u{2192} System \u{2192} Display**\n".to_owned(),
        "- Toggle **HDR** on (or run `Toggle HDR` in Zug)\n".to_owned(),
        "- Calibrate with **Windows HDR Calibration**\n\n".to_owned(),
        "```toml\n".to_owned(),
        "# hdr\n".to_owned(),
        "enabled = true\n".to_owned(),
        "```\n\n".to_owned(),
        "| Step | Setting |\n".to_owned(),
        "| --- | --- |\n".to_owned(),
        "| 1 | Display |\n".to_owned(),
        "| 2 | HDR |\n".to_owned(),
    ]
}

impl FakeAiProvider {
    /// A provider streaming the built-in canned markdown answer.
    pub fn canned() -> Self {
        Self::new(canned_markdown())
    }

    /// A provider streaming `chunks` verbatim.
    pub fn new(chunks: Vec<String>) -> Self {
        Self { chunks }
    }

    /// Number of chunks the provider will stream.
    pub fn len_chunks(&self) -> usize {
        self.chunks.len()
    }

    /// Whether the provider streams nothing.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// The chunks a stream carries, in order (without finality flags).
    pub fn stream(&self) -> Vec<String> {
        self.chunks.clone()
    }

    /// The chunks with stream metadata; the last chunk is marked final.
    pub fn stream_chunks(&self) -> Vec<AiChunk> {
        let last = self.chunks.len().saturating_sub(1);
        self.chunks
            .iter()
            .enumerate()
            .map(|(index, text)| AiChunk {
                index,
                text: text.clone(),
                is_final: index == last,
            })
            .collect()
    }

    /// The full answer: every chunk concatenated, exactly as streamed.
    pub fn joined(&self) -> String {
        self.chunks.concat()
    }

    /// Answers `prompt` with the canned chunks.
    ///
    /// The prompt is accepted for API compatibility with the real provider
    /// but never changes the answer: lab runs must be reproducible byte for
    /// byte, so the same prompt always streams the same chunks.
    pub fn respond_to(&self, _prompt: &str) -> Vec<String> {
        self.stream()
    }
}

impl Default for FakeAiProvider {
    fn default() -> Self {
        Self::canned()
    }
}
// ---- clock & dry-run integration ----------------------------------------

/// A fresh [`FakeClock`] for a scenario (virtual time `0`, 16 ms frames).
///
/// Lab animations step this clock, never wall time, so two runs of the same
/// scenario produce identical frames (AGENTS.md §8).
pub fn fixture_clock() -> FakeClock {
    FakeClock::new()
}

/// Registers a dry-run subscriber so a scenario can assert on the exact
/// Win32 calls that were suppressed.
///
/// Thin wrapper over [`zug_platform::register_dry_run_hook`]: cores that
/// must not depend on `zug-platform` only ever see this. Returns how many
/// hooks are now registered. Remember to call
/// [`zug_platform::clear_dry_run_hooks`] in tests to restore global state.
pub fn install_dry_run_recorder(
    hook: impl Fn(&zug_platform::SideEffect) + Send + Sync + 'static,
) -> usize {
    zug_platform::register_dry_run_hook(hook)
}

/// How many dry-run subscribers are currently registered.
pub fn dry_run_hook_count() -> usize {
    zug_platform::dry_run_hook_count()
}

/// Installs a recorder that appends every dry-run side effect to `sink`
/// (typically an `Arc<Mutex<Vec<...>>>` shared with the scenario).
pub fn record_dry_run_to(
    sink: std::sync::Arc<std::sync::Mutex<Vec<zug_platform::SideEffect>>>,
) -> usize {
    install_dry_run_recorder(move |effect| {
        sink.lock()
            .expect("fixture dry-run sink poisoned")
            .push(effect.clone());
    })
}

// ---- FixtureSet: everything a scenario loads in one call ----------------

/// The full fake environment for one lab scenario run.
///
/// Files are generated on demand ([`FixtureSet::files`]) so constructing a
/// set does not allocate the ~50k-entry file tree.
#[derive(Clone, Debug)]
pub struct FixtureSet {
    /// The `apps:realistic-pc` catalog (baseline profile, or `profile`).
    pub apps: Vec<FixtureItem>,
    /// Fake clipboard history (newest last).
    pub clipboard: Vec<ClipboardEntry>,
    /// Fake window list.
    pub windows: Vec<FixtureWindow>,
    /// The fake AI provider.
    pub ai: FakeAiProvider,
    /// The fake clock for the run.
    pub clock: FakeClock,
}

impl FixtureSet {
    /// Loads fixtures with the baseline frecency profile.
    pub fn load() -> Self {
        Self::load_with_profile("")
    }

    /// Loads fixtures with `profile` applied to the app catalog
    /// (`arc-heavy`, `none`, or anything else for the baseline).
    pub fn load_with_profile(profile: &str) -> Self {
        Self {
            apps: realistic_pc_apps_with_frecency(profile),
            clipboard: fake_clipboard_history(),
            windows: fake_windows(),
            ai: FakeAiProvider::canned(),
            clock: fixture_clock(),
        }
    }

    /// The `files:realistic-tree` file tree (50k entries).
    ///
    /// Generated fresh on every call: scenarios that need several trees can
    /// reuse one `Vec` instead.
    pub fn files(&self) -> Vec<FixtureFile> {
        realistic_tree_files()
    }

    /// Finds a catalog app by exact title, if present in this set.
    pub fn app_by_title(&self, title: &str) -> Option<&FixtureItem> {
        self.apps.iter().find(|item| item.title == title)
    }

    /// How many fake windows sit on `monitor`.
    pub fn windows_on_monitor_count(&self, monitor: u32) -> usize {
        self.windows
            .iter()
            .filter(|window| window.monitor == monitor)
            .count()
    }
}

impl Default for FixtureSet {
    fn default() -> Self {
        Self::load()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};

    #[test]
    fn catalog_has_about_three_hundred_items() {
        let apps = realistic_pc_apps();
        assert!(
            (280..=320).contains(&apps.len()),
            "expected ~300 items, got {}",
            apps.len()
        );
        let kinds: HashSet<ItemKind> = apps.iter().map(|item| item.kind).collect();
        assert!(kinds.contains(&ItemKind::App), "apps present");
        assert!(kinds.contains(&ItemKind::Command), "commands present");
        assert!(kinds.contains(&ItemKind::Setting), "settings present");
    }

    #[test]
    fn catalog_ids_and_titles_are_unique() {
        let apps = realistic_pc_apps();
        let ids: HashSet<&str> = apps.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids.len(), apps.len(), "ids unique");
        let titles: HashSet<&str> = apps.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles.len(), apps.len(), "titles unique");
        for item in &apps {
            assert!(
                !item.title.is_empty() && !item.subtitle.is_empty(),
                "{item:?}"
            );
            assert!(!item.keywords.is_empty(), "keywords for {}", item.id);
            assert!(
                (-0.15..=0.10).contains(&item.popularity_prior),
                "prior for {}",
                item.id
            );
            assert!(
                (0.0..=1.0).contains(&item.frecency),
                "frecency for {}",
                item.id
            );
        }
    }

    #[test]
    fn catalog_is_deterministic() {
        assert_eq!(realistic_pc_apps(), realistic_pc_apps());
        assert_eq!(catalog_titles(), catalog_titles());
    }

    #[test]
    fn catalog_covers_every_ranking_required_title() {
        let titles: HashSet<String> = realistic_pc_apps()
            .iter()
            .map(|item| item.title.clone())
            .collect();
        for required in REQUIRED_RANKING_TITLES {
            assert!(
                titles.contains(*required),
                "missing ranking title {required:?}"
            );
        }
        assert!(
            REQUIRED_RANKING_TITLES.len() >= 20,
            "sanity: all mandated titles listed"
        );
    }

    /// Parses `tests/ranking.toml` directly: every `top`/`top_any`/`in_top`/
    /// `not_in_top` title must exist as a catalog title or a file basename.
    /// (The file is single-line arrays only; titles never span lines.)
    #[test]
    fn ranking_toml_titles_all_covered() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/ranking.toml");
        assert!(
            path.exists(),
            "tests/ranking.toml must exist at {} (missing file would make this check vacuously true)",
            path.display()
        );
        let raw = std::fs::read_to_string(&path).expect("ranking.toml readable");
        let mut titles: Vec<String> = Vec::new();
        for line in raw.lines() {
            let line = line.trim();
            if !(line.starts_with("top = [")
                || line.starts_with("top_any = [")
                || line.starts_with("in_top = {")
                || line.starts_with("not_in_top = {"))
            {
                continue;
            }
            let mut rest = line;
            while let Some(open) = rest.find('"') {
                let quoted = &rest[open + 1..];
                let Some(close) = quoted.find('"') else {
                    break;
                };
                titles.push(quoted[..close].to_owned());
                rest = &quoted[close + 1..];
            }
        }
        assert!(titles.len() >= 15, "parsed titles: {titles:?}");
        let catalog: HashSet<String> = realistic_pc_apps()
            .iter()
            .map(|item| item.title.clone())
            .collect();
        let files = realistic_tree_files();
        let basenames: HashSet<String> = files
            .iter()
            .map(|file| file.file_name().to_owned())
            .collect();
        for title in &titles {
            assert!(
                catalog.contains(title) || basenames.contains(title),
                "ranking title {title:?} has no fixture (catalog or file)"
            );
        }
    }

    #[test]
    fn ranking_keywords_present_on_the_right_items() {
        let by_title = |title: &str| catalog_by_title(title).expect(title);
        // Acronym / exe / synonym paths the ranking engine relies on.
        assert!(by_title("Visual Studio Code").matches_term("code"));
        assert!(by_title("Visual Studio Code")
            .aliases
            .iter()
            .any(|a| a == "vsc"));
        for title in ["Open Recycle Bin", "Empty Recycle Bin"] {
            let item = by_title(title);
            assert!(item.matches_term("trash"), "trash synonym for {title}");
            assert!(item.matches_term("recycle bin"), "recycle bin for {title}");
        }
        for title in ["Wi-Fi", "Toggle Wi-Fi", "Wi-Fi Settings"] {
            let item = by_title(title);
            assert!(item.matches_term("wifi"), "wifi keyword for {title}");
            assert!(item.matches_term("wi-fi"), "wi-fi keyword for {title}");
        }
        // `set dark` (multi-token AND) needs both tokens reachable.
        for title in ["Toggle System Appearance", "Colors (Dark mode)"] {
            let item = by_title(title);
            assert!(item.matches_term("set"), "set token for {title}");
            assert!(item.matches_term("dark"), "dark token for {title}");
        }
        assert!(by_title("Next Track")
            .title
            .to_ascii_lowercase()
            .starts_with("nex"));
        assert!(by_title("Sleep").kind == ItemKind::Command);
        assert!(by_title("Toggle HDR").kind == ItemKind::Command);
        assert!(by_title("HDR Settings").kind == ItemKind::Setting);
    }

    #[test]
    fn arc_heavy_profile_makes_arc_most_frequent() {
        let apps = realistic_pc_apps_with_frecency(FRECENCY_ARC_HEAVY);
        let top = most_frequent(FRECENCY_ARC_HEAVY).expect("catalog non-empty");
        assert_eq!(top.title, "Arc", "arc-heavy winner");
        assert_eq!(top.frecency, 1.0);
        for title in [
            "Application Verifier (WOW)",
            "Application Verifier (X64)",
            "Authorization Manager",
            "Windows App Cert Kit",
        ] {
            let item = apps.iter().find(|item| item.title == title).expect(title);
            assert_eq!(item.frecency, 0.0, "{title} unused under arc-heavy");
            assert!(item.is_obscure(), "{title} carries the negative prior");
            assert_eq!(item.popularity_prior, -0.15);
        }
        let zeroed = realistic_pc_apps_with_frecency("none");
        assert!(zeroed.iter().all(|item| item.frecency == 0.0));
        assert_eq!(realistic_pc_apps_with_frecency(""), realistic_pc_apps());
    }

    #[test]
    fn file_tree_has_fifty_thousand_deterministic_entries() {
        let files = realistic_tree_files();
        assert_eq!(files.len(), REALISTIC_TREE_COUNT, "exact 50k file tree");
        assert_eq!(files, realistic_tree_files(), "deterministic file tree");
        let paths: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths.len(), files.len(), "paths unique");
        assert!(
            files.iter().any(|file| file.kind == FileKind::Folder),
            "folders present"
        );
        assert!(
            files.iter().any(|file| file.kind == FileKind::File),
            "files present"
        );
        for file in &files {
            assert!(!file.path.is_empty(), "{file:?}");
            assert!(!file.file_name().is_empty(), "{file:?}");
            if file.kind == FileKind::Folder {
                assert_eq!(file.size_bytes, 0);
                assert_eq!(file.extension(), "", "folders carry no extension");
            }
        }
    }

    #[test]
    fn file_tree_includes_hdr_build_and_invoice_paths() {
        let files = realistic_tree_files();
        let hdr: Vec<&FixtureFile> = files_by_name_containing(&files, "hdr_ui_spv.h");
        assert!(hdr.len() >= 3, "hdr_ui_spv.h x3, got {}", hdr.len());
        assert!(
            hdr.iter().any(|f| f.to_owned().path.contains("target\\")),
            "one hdr_ui_spv.h under target\\"
        );
        assert!(
            hdr.iter().any(|f| f.path.contains("node_modules\\")),
            "one hdr_ui_spv.h under node_modules\\"
        );
        assert!(
            hdr.iter().any(|f| f.is_under_vendor_dir()),
            "vendor dir flagged"
        );
        let invoices: Vec<&FixtureFile> = files_by_name_containing(&files, "invoice")
            .into_iter()
            .filter(|file| file.kind == FileKind::File)
            .collect();
        assert!(invoices.len() >= 6, "invoice files, got {}", invoices.len());
        for invoice in &invoices {
            assert!(
                invoice.file_name().ends_with(".pdf"),
                "invoice is pdf: {}",
                invoice.path
            );
        }
        assert!(
            find_file(
                &files,
                r"C:\Users\dev\Documents\Invoices\invoice-2025-01.pdf"
            )
            .is_some(),
            "curated invoice reachable by exact path"
        );
        assert!(
            files
                .iter()
                .any(|f| f.kind == FileKind::Folder && f.path.contains("AppData")),
            "appdata folders for %appdata% path mode"
        );
    }

    #[test]
    fn clipboard_covers_text_image_link_and_sensitive() {
        let history = fake_clipboard_history();
        for kind in [
            ClipboardKind::Text,
            ClipboardKind::Image,
            ClipboardKind::Link,
            ClipboardKind::Sensitive,
        ] {
            assert!(
                history.iter().any(|entry| entry.kind == kind),
                "clipboard holds {kind:?}"
            );
        }
        let sensitive = history
            .iter()
            .find(|entry| entry.is_sensitive())
            .expect("sensitive entry");
        assert_eq!(
            sensitive.display_text(),
            "[redacted]",
            "sensitive is masked"
        );
        assert!(
            !sensitive.text.is_empty(),
            "payload exists but is never shown"
        );
        let image = history
            .iter()
            .find(|entry| entry.kind == ClipboardKind::Image)
            .expect("image entry");
        assert!(
            image.text.contains("PNG") || image.text.contains("png"),
            "image metadata: {}",
            image.text
        );
        let link = history
            .iter()
            .find(|entry| entry.kind == ClipboardKind::Link)
            .expect("link entry");
        assert!(
            link.text.starts_with("https://"),
            "link payload: {}",
            link.text
        );
        let public = clipboard_history_public();
        assert!(public.iter().all(|entry| !entry.is_sensitive()));
        assert_eq!(
            public.len() + 2,
            history.len(),
            "two sensitive entries filtered"
        );
    }

    #[test]
    fn window_list_is_wellformed() {
        let windows = fake_windows();
        assert_eq!(windows.len(), 8);
        let handles: HashSet<u64> = windows.iter().map(|window| window.hwnd).collect();
        assert_eq!(handles.len(), windows.len(), "handles unique");
        assert!(handles.iter().all(|hwnd| *hwnd != 0), "handles non-zero");
        assert_eq!(
            windows.iter().filter(|window| window.is_foreground).count(),
            1,
            "exactly one foreground window"
        );
        for window in &windows {
            assert!(
                !window.app.is_empty() && !window.title.is_empty(),
                "{window:?}"
            );
            assert!(
                window.size().0 > 0 && window.size().1 > 0,
                "positive size: {window:?}"
            );
        }
        assert_eq!(fake_windows_on_monitor(0).len(), 4);
        assert_eq!(fake_windows_on_monitor(1).len(), 4);
        assert_eq!(
            fake_foreground_window().map(|w| w.app),
            Some("Arc".to_owned())
        );
    }

    #[test]
    fn fake_ai_streams_canned_markdown_deterministically() {
        let provider = FakeAiProvider::canned();
        assert!(!provider.is_empty());
        assert!(provider.len_chunks() >= 10);
        let chunks = provider.stream_chunks();
        assert_eq!(chunks.len(), provider.len_chunks());
        for (expected, chunk) in chunks.iter().enumerate() {
            assert_eq!(chunk.index, expected);
            assert_eq!(chunk.is_final, expected + 1 == chunks.len());
        }
        assert_eq!(
            chunks.iter().map(|c| c.text.clone()).collect::<Vec<_>>(),
            provider.stream(),
            "stream equals concatenated chunk texts"
        );
        let joined = provider.joined();
        assert!(joined.starts_with("## Summary"), "heading");
        assert!(joined.contains("**HDR**"), "bold");
        assert!(
            joined.contains("```toml") && joined.contains("```"),
            "code fence"
        );
        assert!(joined.contains("- Open"), "list");
        assert!(joined.contains("| Step |"), "table");
        // Same prompt, same bytes: fixtures never drift between runs.
        assert_eq!(
            provider.respond_to("how do I turn on HDR?"),
            provider.stream()
        );
        assert_eq!(provider.respond_to("anything else"), provider.stream());
        let custom = FakeAiProvider::new(vec!["a".to_owned()]);
        assert_eq!(custom.stream_chunks().len(), 1);
        assert!(custom.stream_chunks()[0].is_final);
    }

    #[test]
    fn fixture_clock_is_a_deterministic_fake() {
        let clock = fixture_clock();
        assert_eq!(clock.elapsed_ms(), 0);
        clock.advance_frame();
        assert_eq!(clock.elapsed_ms(), 16, "one FRAME_STEP");
        let again = fixture_clock();
        assert_eq!(again.elapsed_ms(), 0, "fresh clocks replay identically");
        assert!(!clock.elapsed().is_zero());
    }

    #[test]
    fn dry_run_recorder_receives_suppressed_effects() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::clear_dry_run_hooks();
        let sink: Arc<Mutex<Vec<zug_platform::SideEffect>>> = Arc::new(Mutex::new(Vec::new()));
        let before = dry_run_hook_count();
        let after = record_dry_run_to(Arc::clone(&sink));
        assert_eq!(after, before + 1, "wrapper registers one hook");
        assert_eq!(dry_run_hook_count(), after);
        zug_platform::log().record_intent("ShellExecuteW", "file=fake-app.exe");
        let received = sink.lock().expect("sink").clone();
        assert_eq!(
            received,
            vec![zug_platform::SideEffect::new(
                "ShellExecuteW",
                "file=fake-app.exe"
            )],
            "recorder sees the exact dry-run effect"
        );
        zug_platform::clear_dry_run_hooks();
        assert_eq!(dry_run_hook_count(), 0, "global hook state restored");
        assert_eq!(
            sink.lock().expect("sink").len(),
            1,
            "sink still holds evidence"
        );
    }

    #[test]
    fn fixture_registry_knows_both_ids() {
        assert!(is_known_fixture(APPS_FIXTURE_ID));
        assert!(is_known_fixture(FILES_FIXTURE_ID));
        assert!(!is_known_fixture("apps:empty"));
        assert_eq!(known_fixture_ids().len(), 2);
        assert_ne!(APPS_FIXTURE_ID, FILES_FIXTURE_ID);
    }

    #[test]
    fn fixture_set_assembles_every_provider() {
        let set = FixtureSet::load_with_profile(FRECENCY_ARC_HEAVY);
        assert_eq!(set.apps.len(), realistic_pc_apps().len());
        assert_eq!(
            set.app_by_title("Arc").map(|item| item.id.as_str()),
            Some("arc")
        );
        assert_eq!(set.app_by_title("No Such App"), None);
        assert_eq!(set.clipboard.len(), fake_clipboard_history().len());
        assert_eq!(set.windows.len(), fake_windows().len());
        assert_eq!(set.windows_on_monitor_count(0), 4);
        assert!(!set.ai.is_empty());
        assert_eq!(set.clock.elapsed_ms(), 0);
        assert_eq!(set.files().len(), REALISTIC_TREE_COUNT);
        let default = FixtureSet::default();
        assert_eq!(
            default.apps,
            realistic_pc_apps(),
            "default profile is baseline"
        );
    }
}
