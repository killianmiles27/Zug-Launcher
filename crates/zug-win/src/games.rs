//! WINT-03 — Games launcher (Steam, Epic, GOG, Xbox and friends).
//!
//! Parsers are pure and offline (fixtures are strings/maps, so tests
//! never touch the registry or disk):
//!
//! * [`parse_libraryfolders_vdf`] — Steam `libraryfolders.vdf` (VDF
//!   `Format` with `"path" "D:\\SteamLibrary"` entries, both the modern
//!   `"1"`-keyed map and numbered `"libraryfolders"` children).
//! * [`parse_appmanifest`] — one `appmanifest_<id>.acf` (VDF `AppState`
//!   with `name`, `appid`, `installdir`, `exe`).
//! * [`parse_epic_item`] — Epic `.item` JSON (`displayName`,
//!   `installLocation`, `launchExecutable`, `appName`).
//! * [`parse_gog_registry`] — GOG `HKLM\\Software\\GOG.com\\Games\\<id>`
//!   modelled as a `(name, value)` map (`gameName`, `gamePath`,
//!   `exeFile`), so the real registry read stays a thin caller.
//! * [`parse_xbox_manifest`] — Xbox/MSIX `AppxManifest.xml`
//!   (`Application Id`/`Executable`/`VisualElements` display name).
//!
//! Every [`GameEntry`] exports a root-search [`SearchItem`]
//! ([`GameEntry::search_item`], `ItemKind::App`, subtitle is the
//! launcher name) and launches through [`launch_game`] /
//! [`launch_game_url`], which are dry-run gated behind
//! [`zug_platform::skip_if_dry_run`] (real launches record through
//! [`zug_platform::applied`]). Hand-rolled VDF parsing is deliberate:
//! the `keyvalues-parser` crate is not in the dependency set and the
//! manifests need only flat `"key" "value"` pairs.

use serde::{Deserialize, Serialize};
use zug_search::{ItemKind, SearchItem};

/// Which launcher owns a game (drives subtitle, icon and launch verb).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameLauncher {
    Steam,
    Epic,
    Gog,
    Xbox,
    BattleNet,
    Ubisoft,
    Ea,
    Itch,
    GeForceNow,
    Riot,
    Rockstar,
    Battlestate,
    Roblox,
}

impl GameLauncher {
    /// Display name used as the row subtitle (`Steam`, `Epic`, …).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Epic => "Epic",
            Self::Gog => "GOG",
            Self::Xbox => "Xbox",
            Self::BattleNet => "Battle.net",
            Self::Ubisoft => "Ubisoft",
            Self::Ea => "EA",
            Self::Itch => "itch.io",
            Self::GeForceNow => "GeForce NOW",
            Self::Riot => "Riot",
            Self::Rockstar => "Rockstar",
            Self::Battlestate => "Battlestate",
            Self::Roblox => "Roblox",
        }
    }

    /// Lowercase match term (`steam`, `epic`, …).
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Epic => "epic",
            Self::Gog => "gog",
            Self::Xbox => "xbox",
            Self::BattleNet => "battlenet",
            Self::Ubisoft => "ubisoft",
            Self::Ea => "ea",
            Self::Itch => "itch",
            Self::GeForceNow => "geforcenow",
            Self::Riot => "riot",
            Self::Rockstar => "rockstar",
            Self::Battlestate => "battlestate",
            Self::Roblox => "roblox",
        }
    }

    /// Stable string for config files / rows (snake_case).
    pub fn slug(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Epic => "epic",
            Self::Gog => "gog",
            Self::Xbox => "xbox",
            Self::BattleNet => "battlenet",
            Self::Ubisoft => "ubisoft",
            Self::Ea => "ea",
            Self::Itch => "itch",
            Self::GeForceNow => "geforce_now",
            Self::Riot => "riot",
            Self::Rockstar => "rockstar",
            Self::Battlestate => "battlestate",
            Self::Roblox => "roblox",
        }
    }
}

/// One installed game discovered from a launcher manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    /// Stable slug (`steam:570`, `epic:Fortnite`, `gog:120…`).
    pub id: String,
    /// Display name (`Dota 2`).
    pub title: String,
    /// Owning launcher.
    pub launcher: GameLauncher,
    /// Install directory (may be empty for MSIX-in-place entries).
    pub install_dir: String,
    /// Executable for direct launch (empty when the launcher URL is used).
    pub exe: String,
    /// Launcher-native numeric / string app id, when known.
    pub app_id: String,
    /// Lowercase keywords (genre, `game`, …).
    pub keywords: Vec<String>,
}

impl GameEntry {
    /// Convenience constructor for fixtures and adapters.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        launcher: GameLauncher,
        install_dir: impl Into<String>,
        exe: impl Into<String>,
        app_id: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            launcher,
            install_dir: install_dir.into(),
            exe: exe.into(),
            app_id: app_id.into(),
            keywords: vec!["game".to_owned()],
        }
    }

    /// The `ShellExecuteW` file used to launch this game: the exe when
    /// known, otherwise the launcher deep link.
    pub fn launch_file(&self) -> String {
        if !self.exe.trim().is_empty() {
            return self.exe.clone();
        }
        self.launch_url()
    }

    /// Launcher deep link for this game (`steam://rungameid/<id>` etc.).
    /// `None` when this launcher has no URL scheme for direct launch.
    pub fn launch_url(&self) -> String {
        match self.launcher {
            GameLauncher::Steam => format!("steam://rungameid/{}", self.app_id),
            GameLauncher::Epic => format!(
                "com.epicgames.launcher://apps/{}?action=launch&silent=true",
                self.app_id
            ),
            GameLauncher::Gog => format!("goggalaxy://launch/{}", self.app_id),
            GameLauncher::Xbox => format!("xbox://games/{}", self.app_id),
            GameLauncher::BattleNet => format!("battlenet://launch/{}", self.app_id),
            GameLauncher::Ubisoft => format!("uplay://launch/{}", self.app_id),
            GameLauncher::Ea => format!("eadl://launch/{}", self.app_id),
            GameLauncher::Itch => format!("itch://game/{}", self.app_id),
            GameLauncher::GeForceNow => "geforcenow://".to_owned(),
            GameLauncher::Riot => format!("riot://launch/{}", self.app_id),
            GameLauncher::Rockstar => format!("rockstar://launch/{}", self.app_id),
            GameLauncher::Battlestate => format!("battlestate://launch/{}", self.app_id),
            GameLauncher::Roblox => "roblox://".to_owned(),
        }
    }

    /// This game as a searchable row. Subtitle is the launcher name so
    /// section grouping by launcher falls out of `group_into_sections`.
    pub fn search_item(&self) -> SearchItem {
        let mut keywords = self.keywords.clone();
        keywords.push("game".to_owned());
        keywords.push(self.launcher.keyword().to_owned());
        SearchItem::new(
            format!("game:{}", self.id),
            self.title.clone(),
            ItemKind::App,
        )
        .subtitle(self.launcher.as_str())
        .keywords(keywords)
        .aliases([self.launch_url()])
        .popularity_prior(0.02)
    }
}

/// Extracts `"key" "value"` pairs from VDF text (flat, no nesting).
///
/// Only the pairs real manifests need are returned; braces and nested
/// blocks are skipped. Returns an empty map for malformed input rather
/// than failing: a broken manifest must never take the launcher down.
fn vdf_pairs(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let read_quoted = |i: &mut usize| -> Option<String> {
        if *i >= bytes.len() || bytes[*i] != b'"' {
            return None;
        }
        *i += 1;
        let mut value = String::new();
        while *i < bytes.len() {
            match bytes[*i] {
                b'"' => {
                    *i += 1;
                    return Some(value);
                }
                b'\\' => {
                    *i += 1;
                    if *i < bytes.len() {
                        value.push(bytes[*i] as char);
                        *i += 1;
                    }
                }
                byte => {
                    value.push(byte as char);
                    *i += 1;
                }
            }
        }
        None
    };
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut probe = i;
            if let Some(key) = read_quoted(&mut probe) {
                let mut after_key = probe;
                while after_key < bytes.len()
                    && (bytes[after_key].is_ascii_whitespace() || bytes[after_key] == b'\r')
                {
                    after_key += 1;
                }
                if after_key < bytes.len() && bytes[after_key] == b'"' {
                    if let Some(value) = read_quoted(&mut after_key) {
                        out.push((key, value));
                        i = after_key;
                        continue;
                    }
                }
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

fn map_get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

/// Parses `libraryfolders.vdf` into Steam library roots (sorted, deduped).
///
/// Handles the modern `libraryfolders { "0" { "path" "..." } }` and the
/// flat `"path"` forms. Malformed input yields an empty vec.
pub fn parse_libraryfolders_vdf(text: &str) -> Vec<String> {
    let pairs = vdf_pairs(text);
    let mut paths: Vec<String> = pairs
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("path"))
        .map(|(_, v)| v.clone())
        .filter(|v| !v.trim().is_empty())
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// Parses one `appmanifest_<id>.acf` into a [`GameEntry`] (`None` when
/// it has no `name` — install-in-progress placeholders are skipped).
pub fn parse_appmanifest(text: &str) -> Option<GameEntry> {
    let pairs = vdf_pairs(text);
    let name = map_get(&pairs, "name")?.trim();
    if name.is_empty() {
        return None;
    }
    let installdir = map_get(&pairs, "installdir").unwrap_or("").trim();
    let exe = map_get(&pairs, "exe").unwrap_or("").trim();
    let app_id = map_get(&pairs, "appid").unwrap_or("").trim().to_owned();
    Some(GameEntry::new(
        format!("steam:{app_id}"),
        name,
        GameLauncher::Steam,
        installdir,
        exe,
        app_id,
    ))
}

/// The on-disk shape of an Epic `.item` manifest (only the fields Zug
/// needs; unknown JSON fields are ignored).
#[derive(Deserialize)]
struct EpicItem {
    #[serde(default)]
    #[serde(rename = "displayName")]
    display_name: String,
    #[serde(default)]
    #[serde(rename = "installLocation")]
    install_location: String,
    #[serde(default)]
    #[serde(rename = "launchExecutable")]
    launch_executable: String,
    #[serde(default, rename = "appName")]
    app_name: String,
    #[serde(default, rename = "uninstallString")]
    #[allow(dead_code)]
    uninstall_string: String,
}

/// Parses an Epic `.item` JSON file into a [`GameEntry`] (`None` on
/// invalid JSON or an empty display name).
pub fn parse_epic_item(text: &str) -> Option<GameEntry> {
    let parsed: EpicItem = serde_json::from_str(text).ok()?;
    let title = parsed.display_name.trim();
    if title.is_empty() {
        return None;
    }
    let app_id = parsed.app_name.trim().to_owned();
    let id = if app_id.is_empty() {
        title.to_ascii_lowercase().replace(' ', "-")
    } else {
        app_id.clone()
    };
    Some(GameEntry::new(
        format!("epic:{id}"),
        title,
        GameLauncher::Epic,
        parsed.install_location.trim(),
        parsed.launch_executable.trim(),
        app_id,
    ))
}

/// Parses a GOG game from its registry values (`(name, value)` pairs as
/// read under `HKLM\\Software\\GOG.com\\Games\\<id>`, e.g.
/// `gameName`/`gamePath`/`exeFile`/`productId`). Returns `None` without
/// a usable name. The live registry read stays with the caller.
pub fn parse_gog_registry(values: &[(String, String)]) -> Option<GameEntry> {
    let get = |key: &str| {
        values
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default()
    };
    let title = get("gameName");
    if title.is_empty() {
        return None;
    }
    let app_id = get("productId");
    let id = if app_id.is_empty() {
        title.to_ascii_lowercase().replace(' ', "-")
    } else {
        app_id.clone()
    };
    Some(GameEntry::new(
        format!("gog:{id}"),
        title,
        GameLauncher::Gog,
        get("gamePath"),
        get("exeFile"),
        app_id,
    ))
}

fn xml_attr(text: &str, tag: &str, attr: &str) -> String {
    // Cheap substring extraction scoped to the element's tag; full XML is
    // unnecessary for manifest display names and executables. Match
    // `<tag ` (attributes follow) so `<Applications>` never shadows
    // `<Application Id=...>`.
    let Some(start) = text
        .find(&format!("<{tag} "))
        .or_else(|| text.find(&format!("<{tag}>")))
    else {
        return String::new();
    };
    let rest = &text[start..];
    let end = rest.find('>').unwrap_or(rest.len());
    let element = &rest[..end];
    if let Some(eq) = element.find(&format!("{attr}=")) {
        let after = &element[eq + attr.len() + 1..];
        let trimmed = after.trim_start();
        if let Some(stripped) = trimmed.strip_prefix('"') {
            if let Some(close) = stripped.find('"') {
                return stripped[..close].to_owned();
            }
        } else if let Some(stripped) = trimmed.strip_prefix('\'') {
            if let Some(close) = stripped.find('\'') {
                return stripped[..close].to_owned();
            }
        }
    }
    String::new()
}

/// Parses an Xbox / MSIX `AppxManifest.xml` entry into a [`GameEntry`]:
/// the `Application` element's `Executable` and its first
/// `VisualElements` `DisplayName`. Returns `None` without a name and
/// executable.
pub fn parse_xbox_manifest(text: &str) -> Option<GameEntry> {
    let name = xml_attr(text, "VisualElements", "DisplayName");
    let exe = xml_attr(text, "Application", "Executable");
    let app_id = xml_attr(text, "Application", "Id");
    if name.trim().is_empty() {
        return None;
    }
    let id = if app_id.trim().is_empty() {
        name.trim().to_ascii_lowercase().replace(' ', "-")
    } else {
        app_id.trim().to_owned()
    };
    Some(GameEntry::new(
        format!("xbox:{id}"),
        name.trim(),
        GameLauncher::Xbox,
        "",
        exe.trim(),
        app_id.trim(),
    ))
}

/// Builds a [`GameEntry`] for launchers without a manifest parser
/// (Battle.net, Ubisoft, EA, itch, …): the title plus the launcher
/// deep link are enough for root search.
pub fn generic_game(
    launcher: GameLauncher,
    title: impl Into<String>,
    app_id: impl Into<String>,
) -> GameEntry {
    let title = title.into();
    let app_id = app_id.into();
    GameEntry::new(
        format!("{}:{}", launcher.slug(), app_id),
        title,
        launcher,
        "",
        "",
        app_id,
    )
}

/// Every entry as a searchable row (the WINT-03 root-search export).
pub fn search_items(entries: &[GameEntry]) -> Vec<SearchItem> {
    entries.iter().map(GameEntry::search_item).collect()
}

/// Ranks `query` over `entries` (best first).
pub fn search(query: &str, entries: &[GameEntry]) -> Vec<zug_search::ScoredItem> {
    let items = search_items(entries);
    zug_search::rank(query, &items)
}

/// Launches `game` (dry-run gated; never launches in lab).
pub fn launch_game(game: &GameEntry) -> std::io::Result<()> {
    launch_game_url(&game.launch_file(), game.id.as_str())
}

/// Launches a raw game deep link / exe (dry-run gated).
pub fn launch_game_url(file: &str, detail: &str) -> std::io::Result<()> {
    if file.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty game target",
        ));
    }
    if file.contains('\0') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "NUL in game target",
        ));
    }
    if zug_platform::skip_if_dry_run(
        "ShellExecuteW",
        format!("hwnd=NULL operation=open file={file:?} game={detail:?}"),
    ) {
        return Ok(());
    }
    shell_open(file)
}

#[cfg(windows)]
fn shell_open(file: &str) -> std::io::Result<()> {
    use windows::{
        core::PCWSTR,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };
    let wide: Vec<u16> = file.encode_utf16().chain(Some(0)).collect();
    // SAFETY: wide is terminated and stays alive during the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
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
    zug_platform::applied().record("ShellExecuteW", format!("file={file:?}"));
    Ok(())
}

#[cfg(not(windows))]
fn shell_open(_file: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// A minimal fixture catalog for tests / lab previews.
pub fn fixture_games() -> Vec<GameEntry> {
    vec![
        GameEntry::new(
            "steam:570",
            "Dota 2",
            GameLauncher::Steam,
            r"D:\SteamLibrary\steamapps\common\dota 2",
            "dota2.exe",
            "570",
        ),
        GameEntry::new(
            "epic:Fortnite",
            "Fortnite",
            GameLauncher::Epic,
            r"C:\Program Files\Epic Games\Fortnite",
            "FortniteClient-Win64-Shipping.exe",
            "Fortnite",
        ),
        generic_game(GameLauncher::Xbox, "Starfield", "222025"),
        generic_game(GameLauncher::Gog, "Cyberpunk 2077", "1423053293"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARYFOLDERS: &str = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\n\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\n\t\t\"D:\\\\SteamLibrary\"\n\t}\n}\n";
    const APPMANIFEST: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"570\"\n\t\"name\"\t\t\"Dota 2\"\n\t\"installdir\"\t\"dota 2\"\n\t\"exe\"\t\t\"dota2.exe\"\n}\n";
    const EPIC_ITEM: &str = r#"{"displayName":"Fortnite","installLocation":"C:\\Program Files\\Epic Games\\Fortnite","launchExecutable":"FortniteClient-Win64-Shipping.exe","appName":"Fortnite"}"#;
    const APPX_MANIFEST: &str = r#"<Package><Applications><Application Id="222025" Executable="Starfield.exe"/><VisualElements DisplayName="Starfield"/></Applications></Package>"#;

    #[test]
    fn steam_libraryfolders_lists_every_root() {
        assert_eq!(
            parse_libraryfolders_vdf(LIBRARYFOLDERS),
            [
                r"C:\Program Files (x86)\Steam".to_owned(),
                r"D:\SteamLibrary".to_owned()
            ]
        );
        // Escaped quotes / junk must not break the walk.
        assert!(parse_libraryfolders_vdf("garbage with no pairs").is_empty());
        assert!(parse_libraryfolders_vdf("").is_empty());
    }

    #[test]
    fn steam_appmanifest_parses_name_and_exe() {
        let game = parse_appmanifest(APPMANIFEST).expect("fixture must parse");
        assert_eq!(game.title, "Dota 2");
        assert_eq!(game.app_id, "570");
        assert_eq!(game.launcher, GameLauncher::Steam);
        assert_eq!(game.exe, "dota2.exe");
        assert_eq!(game.launch_url(), "steam://rungameid/570");
        assert!(parse_appmanifest("\"AppState\" { \"name\" \"\" }").is_none());
        assert!(parse_appmanifest("not a manifest").is_none());
    }

    #[test]
    fn epic_item_parses_display_name_and_location() {
        let game = parse_epic_item(EPIC_ITEM).expect("fixture must parse");
        assert_eq!(game.title, "Fortnite");
        assert_eq!(game.launcher, GameLauncher::Epic);
        assert!(game.install_dir.contains("Fortnite"));
        assert!(game.launch_url().contains("Fortnite"));
        assert!(parse_epic_item("{not json}").is_none());
        assert!(parse_epic_item(r#"{"displayName":""}"#).is_none());
        assert!(parse_epic_item("").is_none());
    }

    #[test]
    fn gog_registry_and_xbox_manifest_parse() {
        let values = vec![
            ("gameName".to_owned(), "Cyberpunk 2077".to_owned()),
            (
                "gamePath".to_owned(),
                r"C:\Program Files (x86)\GOG Galaxy\Games\Cyberpunk 2077".to_owned(),
            ),
            ("exeFile".to_owned(), "Cyberpunk2077.exe".to_owned()),
            ("productId".to_owned(), "1423053293".to_owned()),
        ];
        let gog = parse_gog_registry(&values).expect("gog must parse");
        assert_eq!(gog.launcher, GameLauncher::Gog);
        assert_eq!(gog.app_id, "1423053293");
        assert!(parse_gog_registry(&[]).is_none());

        let xbox = parse_xbox_manifest(APPX_MANIFEST).expect("xbox must parse");
        assert_eq!(xbox.title, "Starfield");
        assert_eq!(xbox.exe, "Starfield.exe");
        assert_eq!(xbox.launcher, GameLauncher::Xbox);
        assert!(parse_xbox_manifest("<Package/>").is_none());
    }

    #[test]
    fn search_items_tag_the_launcher_and_rank() {
        let games = fixture_games();
        let items = search_items(&games);
        assert_eq!(items.len(), 4);
        for item in &items {
            assert_eq!(item.kind, ItemKind::App, "{}", item.id);
            assert!(!item.subtitle.is_empty(), "{}", item.id);
        }
        let found = search("dota", &games);
        assert_eq!(found[0].item.title, "Dota 2");
        let found = search("fortnite epic", &games);
        assert!(found.iter().any(|s| s.item.title == "Fortnite"));
        let game = &games[0];
        assert_eq!(game.launch_file(), "dota2.exe");
        assert_eq!(
            generic_game(GameLauncher::Xbox, "Starfield", "222025").launch_file(),
            "xbox://games/222025"
        );
    }

    #[test]
    fn launch_records_a_dry_run_shell_call() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        let game = GameEntry::new(
            "steam:570",
            "Dota 2",
            GameLauncher::Steam,
            r"C:\Steam",
            "dota2.exe",
            "570",
        );
        launch_game(&game).expect("dry-run launch");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].api, "ShellExecuteW");
        assert!(entries[0].detail.contains("dota2.exe"), "{:?}", entries[0]);
        assert!(launch_game_url("", "x").is_err());
        assert!(launch_game_url("bad\0file", "x").is_err());
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }

    #[test]
    fn launcher_slugs_are_stable() {
        assert_eq!(GameLauncher::Epic.as_str(), "Epic");
        assert_eq!(GameLauncher::Epic.keyword(), "epic");
        assert_eq!(GameLauncher::GeForceNow.slug(), "geforce_now");
        assert_eq!(
            generic_game(GameLauncher::Xbox, "", "").launch_url(),
            "xbox://games/"
        );
    }
}
