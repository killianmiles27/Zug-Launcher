//! Platform-independent app records and deterministic deduplication.
use std::collections::HashMap;
use zug_search::{ItemKind, SearchItem};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub title: String,
    pub target: Option<String>,
    pub aumid: Option<String>,
    /// Extra command-line arguments appended when launching `target`
    /// (browser-profile entries carry `--profile-directory=…`).
    /// Empty for ordinary apps; also part of the dedup identity, so
    /// same-exe profiles stay separate entries.
    pub launch_args: Vec<String>,
}

fn normalized(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .replace('/', "\\")
        .to_lowercase()
}

/// Internal Windows helper/broker/host binaries that pollute search.
///
/// These are non-user-facing executables surfaced via `FOLDERID_AppsFolder`,
/// PATH scans of `System32`, or `shell:AppsFolder` enumeration: they have no
/// launcher shortcut and no interactive UI. Raycast-style launchers filter
/// them out entirely; see `uploaded_media_0` in `.localwork-tmp/ref/` where
/// typing `sett` showed `ApplySettingsTemplateCatalog`, `CameraSettingsUIHost`,
/// `IESettingSync`, `PresentationSettings`, `SystemSettingsAdminFlows`,
/// `SystemSettingsBroker` as "Applications".
const DENY_EXACT: &[&str] = &[
    "applysettingstemplatecatalog",
    "camerasettingsuihost",
    "iesettingsync",
    "presentationsettings",
    "systemsettingsadminflows",
    "systemsettingsbroker",
    "runtimebroker",
    "shellexperiencehost",
    "applicationframehost",
    "searchhost",
    "searchui",
    "searchapp",
    "startmenuexperiencehost",
    "textinputhost",
    "lockapp",
    "sihost",
    "taskhost",
    "taskhostw",
    "conhost",
    "dllhost",
    "consent",
    "audiodg",
    "dwm",
    "csrss",
    "winlogon",
    "wininit",
    "lsass",
    "services",
    "spoolsv",
    "svchost",
    "smartscreen",
    "searchprotocolhost",
    "searchfilterhost",
    "trustedinstaller",
    "tiworker",
    "vssvc",
    "msmpeng",
    "nissrv",
    "fontdrvhost",
    "ctfmon",
    "wmiprvse",
    "backgroundtaskhost",
    "backgroundtransferhost",
    "appvclient",
    "appvshnotify",
    "credentialuibroker",
    "pickerhost",
    "shellhost",
    "widgetservice",
    "widgetboard",
    "crossdevservice",
    "crossdevice",
    "assignedaccesslockapp",
    "lockappbroker",
];

/// Suffixes that mark an internal helper regardless of prefix.
const DENY_SUFFIXES: &[&str] = &[
    "broker",
    "uihost",
    "adminflows",
    "templatecatalog",
    "experiencehost",
    "framehost",
    "searchhost",
    "inputhost",
    "settingsuihost",
    "backgroundtaskhost",
];

/// Substrings that mark an AUMID as internal (checked against the whole AUMID).
const DENY_AUMID_SUBSTR: &[&str] = &[
    "runtimebroker",
    "shellexperiencehost",
    "applicationframehost",
    "searchhost",
    "startmenuexperiencehost",
    "textinputhost",
    "lockapp",
    "systemsettingsbroker",
    "systemsettingsadminflows",
    "applysettingstemplatecatalog",
    "camerasettingsuihost",
    "iesettingsync",
    "presentationsettings",
    "searchui",
    "searchapp",
];

/// Allowlist of real System32/SysWOW64 tools that remain launchable.
/// Everything else under `System32` without a Start Menu shortcut is hidden.
const SYSTEM32_ALLOWLIST: &[&str] = &[
    "notepad",
    "write",
    "calc",
    "calculator",
    "cmd",
    "powershell",
    "pwsh",
    "wt",
    "mspaint",
    "paint",
    "paintstudio",
    "snippingtool",
    "screenclipping",
    "taskmgr",
    "regedit",
    "regedt32",
    "control",
    "explorer",
];

fn normalized_bare(value: &str) -> String {
    value
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn is_internal_helper_name(raw: &str) -> bool {
    let stem = raw.trim();
    if stem.is_empty() {
        return false;
    }
    // Strip extension if present (e.g. `RuntimeBroker.exe`).
    let without_ext = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
    let bare = normalized_bare(without_ext);
    if DENY_EXACT.contains(&bare.as_str()) {
        return true;
    }
    if DENY_SUFFIXES.iter().any(|suf| bare.ends_with(suf)) {
        return true;
    }
    false
}

fn exe_stem_bare(target: &str) -> Option<String> {
    let name = target.rsplit(['\\', '/']).next()?;
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    let stem = stem.trim();
    (!stem.is_empty()).then(|| normalized_bare(stem))
}

fn is_system32_target(target: &str) -> bool {
    let lower = target.to_ascii_lowercase().replace('/', "\\");
    lower.contains("\\system32\\")
        || lower.contains("\\syswow64\\")
        || lower.starts_with("system32\\")
        || lower.starts_with("syswow64\\")
        || lower.contains("\\windows\\system32\\")
}

fn is_allowed_system32_exe(stem_bare: &str) -> bool {
    SYSTEM32_ALLOWLIST.contains(&stem_bare)
}

/// Returns `true` if `app` is an internal helper / junk binary that must
/// never surface in search results.
///
/// Checks (in order): the display title, the exe stem of `target`, and the
/// AUMID. System32 targets are additionally gated by an allowlist.
pub fn is_junk_app(app: &App) -> bool {
    // Title check — AppsFolder / Start Menu entries carry the junk name here.
    if is_internal_helper_name(&app.title) {
        return true;
    }
    if let Some(target) = app.target.as_deref() {
        if let Some(stem) = exe_stem_bare(target) {
            if DENY_EXACT.contains(&stem.as_str())
                || DENY_SUFFIXES.iter().any(|s| stem.ends_with(s))
            {
                return true;
            }
            if is_system32_target(target) && !is_allowed_system32_exe(&stem) {
                return true;
            }
        } else if is_system32_target(target) {
            return true;
        }
    }
    if let Some(aumid) = app.aumid.as_deref() {
        let lower = aumid.to_ascii_lowercase().replace(['_', '!', '-', '.'], "");
        if DENY_AUMID_SUBSTR.iter().any(|s| lower.contains(s)) {
            return true;
        }
        // AUMID first segment before '!' / '_' often carries the helper name.
        let head = aumid.split(['!', '.']).next().unwrap_or(aumid);
        if is_internal_helper_name(head) {
            return true;
        }
    }
    false
}

/// Filter junk apps out of a list, preserving order.
pub fn filter_junk_apps(apps: Vec<App>) -> Vec<App> {
    apps.into_iter().filter(|a| !is_junk_app(a)).collect()
}

/// Deduplicate records if either their app identity or executable target matches.
/// Input order determines which record is retained.
pub fn deduplicate(apps: impl IntoIterator<Item = App>) -> Vec<App> {
    let apps: Vec<_> = apps.into_iter().collect();
    let mut parents: Vec<usize> = (0..apps.len()).collect();
    let mut identities = HashMap::new();
    fn root(parents: &[usize], mut i: usize) -> usize {
        while parents[i] != i {
            i = parents[i];
        }
        i
    }
    for (i, app) in apps.iter().enumerate() {
        // Launch arguments distinguish same-exe entries (browser
        // profiles share one exe), so they are part of the identity
        // key, not just the title/target.
        let args_key = app.launch_args.join(" ").to_ascii_lowercase();
        for (kind, value) in [(0, app.aumid.as_deref()), (1, app.target.as_deref())] {
            let Some(value) = value.map(normalized).filter(|v| !v.is_empty()) else {
                continue;
            };
            if let Some(&other) = identities.get(&(kind, value.clone(), args_key.clone())) {
                let a = root(&parents, i);
                let b = root(&parents, other);
                if a != b {
                    let low = a.min(b);
                    let high = a.max(b);
                    parents[high] = low;
                }
            } else {
                identities.insert((kind, value, args_key.clone()), i);
            }
        }
    }
    let mut merged: Vec<Option<App>> = vec![None; apps.len()];
    for (i, app) in apps.into_iter().enumerate() {
        let slot = &mut merged[root(&parents, i)];
        if let Some(existing) = slot {
            if existing.target.is_none() {
                existing.target = app.target;
            }
            if existing.aumid.is_none() {
                existing.aumid = app.aumid;
            }
        } else {
            *slot = Some(app);
        }
    }
    merged.into_iter().flatten().collect()
}

impl App {
    pub fn search_item(&self) -> SearchItem {
        let base = self
            .aumid
            .as_ref()
            .or(self.target.as_ref())
            .unwrap_or(&self.title);
        // Same-exe entries (browser profiles) need distinct ids;
        // the launch args make each id unique per entry.
        let id = if self.launch_args.is_empty() {
            base.as_str().to_owned()
        } else {
            format!("{base} {}", self.launch_args.join(" "))
        };
        // Smart names (APP-09): exe stem, acronym, AUMID tokens and
        // the synonym table all become aliases, so `vsc`, `wt`,
        // `winword`, `calc`… find the app by the name users type.
        let aliases = crate::synonyms::search_terms(self);
        let mut item = SearchItem::new(id, &self.title, ItemKind::App)
            .subtitle("Application")
            .aliases(aliases);
        if let Some(target) = &self.target {
            item.path = Some(target.clone());
            item.exe = target.rsplit(['\\', '/']).next().map(str::to_owned);
        }
        item
    }
}

/// Scan user/common Start Menu and Desktop shortcuts, and optionally PATH.
/// Dry-run returns the supplied fixtures without reading the host environment.
pub fn discover(fixtures: &[App], include_path: bool) -> Vec<App> {
    if zug_platform::skip_if_dry_run("app discovery", "enumerate installed applications") {
        return deduplicate(filter_junk_apps(fixtures.to_vec()));
    }
    let mut apps = filter_junk_apps(crate::windows_enum::apps_folder());
    for (var, suffix) in [
        ("APPDATA", "Microsoft\\Windows\\Start Menu\\Programs"),
        ("PROGRAMDATA", "Microsoft\\Windows\\Start Menu\\Programs"),
        ("USERPROFILE", "Desktop"),
        ("PUBLIC", "Desktop"),
    ] {
        if let Some(root) = std::env::var_os(var) {
            scan_links(&std::path::PathBuf::from(root).join(suffix), &mut apps);
        }
    }
    if include_path {
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                            && path.is_file()
                        {
                            if let Some(title) = path.file_stem().and_then(|s| s.to_str()) {
                                apps.push(App {
                                    title: title.to_owned(),
                                    target: Some(path.to_string_lossy().into_owned()),
                                    aumid: None,
                                    launch_args: Vec::new(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    // Browser profiles hang off the discovered browser exes; each
    // gets its own `<Browser> — <Profile>` entry (APP-10).
    apps.extend(crate::profiles::discover_profiles());
    deduplicate(filter_junk_apps(apps))
}
fn scan_links(root: &std::path::Path, apps: &mut Vec<App>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            scan_links(&path, apps);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            let target = std::fs::read(&path)
                .ok()
                .and_then(|b| crate::lnk::parse_target(&b))
                .or_else(|| crate::lnk::resolve(&path));
            if let (Some(target), Some(title)) = (target, path.file_stem().and_then(|s| s.to_str()))
            {
                apps.push(App {
                    title: title.to_owned(),
                    target: Some(target),
                    aumid: None,
                    launch_args: Vec::new(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deduplicates_case_and_slashes_and_exports_app() {
        let app = App {
            title: "Editor".into(),
            target: Some("C:/Apps/Edit.exe".into()),
            aumid: None,
            launch_args: Vec::new(),
        };
        let duplicate = App {
            title: "Editor link".into(),
            target: Some("c:\\apps\\EDIT.exe".into()),
            aumid: Some("vendor.editor!app".into()),
            launch_args: Vec::new(),
        };
        let store = App {
            title: "Store".into(),
            target: None,
            aumid: Some("VENDOR.EDITOR!APP".into()),
            launch_args: Vec::new(),
        };
        let result = deduplicate([app, duplicate, store]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].search_item().kind, ItemKind::App);
    }
    #[test]
    fn search_item_carries_smart_names() {
        let code = App {
            title: "Visual Studio Code".into(),
            target: Some("C:\\VS\\Code.exe".into()),
            aumid: Some("Microsoft.VisualStudioCode_8wekyb3d8bbwe!App".into()),
            launch_args: Vec::new(),
        };
        let item = code.search_item();
        for alias in ["code", "vsc", "vs", "visualstudiocode"] {
            assert!(
                item.aliases.contains(&alias.to_owned()),
                "missing {alias} in {:?}",
                item.aliases
            );
        }
        let word = App {
            title: "WINWORD".into(),
            target: Some("C:\\Office\\WINWORD.EXE".into()),
            aumid: None,
            launch_args: Vec::new(),
        };
        let word_item = word.search_item();
        assert!(
            word_item.aliases.contains(&"word".to_owned()),
            "{:?}",
            word_item.aliases
        );
    }
    #[test]
    fn deduplicate_keeps_same_target_profiles_separate() {
        let exe = r"C:\Chrome\chrome.exe";
        let work = crate::profiles::app_for_profile("Chrome", exe, "Profile 1", "Work");
        let personal = crate::profiles::app_for_profile("Chrome", exe, "Profile 2", "Personal");
        let work_again = crate::profiles::app_for_profile("Chrome", exe, "Profile 1", "Work");
        let plain = App {
            title: "Chrome".into(),
            target: Some(exe.into()),
            aumid: None,
            launch_args: Vec::new(),
        };
        let result = deduplicate([work, personal, work_again, plain]);
        assert_eq!(result.len(), 3, "{result:?}");
    }
    #[test]
    fn junk_filter_blocks_system_helpers_but_keeps_real_apps() {
        fn app(title: &str) -> App {
            App {
                title: title.to_owned(),
                target: None,
                aumid: None,
                launch_args: Vec::new(),
            }
        }
        // Junk from uploaded_media_0 / internal helpers must be filtered.
        for junk in [
            "ApplySettingsTemplateCatalog",
            "CameraSettingsUIHost",
            "IESettingSync",
            "PresentationSettings",
            "SystemSettingsAdminFlows",
            "SystemSettingsBroker",
            "RuntimeBroker",
            "ShellExperienceHost",
            "ApplicationFrameHost",
            "SearchHost",
            "StartMenuExperienceHost",
            "TextInputHost",
            "LockApp",
            "SearchUI",
            "BackgroundTaskHost",
        ] {
            assert!(is_junk_app(&app(junk)), "{junk} should be junk");
        }
        // Real apps must survive.
        for real in [
            "Settings",
            "Terminal",
            "Camera",
            "Windows HDR Calibration",
            "Visual Studio Code",
            "Firefox",
            "Mozilla Firefox",
            "Control Panel",
        ] {
            assert!(!is_junk_app(&app(real)), "{real} should stay");
        }
    }

    #[test]
    fn junk_filter_blocks_system32_allowlist() {
        fn app(title: &str, target: &str) -> App {
            App {
                title: title.to_owned(),
                target: Some(target.to_owned()),
                aumid: None,
                launch_args: Vec::new(),
            }
        }
        // System32 allowlist real tools stay.
        for (title, target) in [
            ("Notepad", r"C:\Windows\System32\notepad.exe"),
            ("Calculator", r"C:\Windows\System32\calc.exe"),
            ("Command Prompt", r"C:\Windows\System32\cmd.exe"),
            ("PowerShell", r"C:\Windows\System32\powershell.exe"),
            ("Paint", r"C:\Windows\System32\mspaint.exe"),
            ("Task Manager", r"C:\Windows\System32\taskmgr.exe"),
            ("Registry Editor", r"C:\Windows\System32\regedit.exe"),
            ("Control Panel", r"C:\Windows\System32\control.exe"),
            ("Explorer", r"C:\Windows\explorer.exe"),
            ("Windows Terminal", r"C:\Windows\System32\wt.exe"),
            ("Snipping Tool", r"C:\Windows\System32\snippingtool.exe"),
        ] {
            let a = app(title, target);
            assert!(!is_junk_app(&a), "{title} ({target}) should stay");
        }
        // Junk System32 exes are filtered even with innocuous title.
        for (title, target) in [
            ("RuntimeBroker", r"C:\Windows\System32\RuntimeBroker.exe"),
            ("Dwm", r"C:\Windows\System32\dwm.exe"),
            ("SomeHelper", r"C:\Windows\System32\SomeHelper.exe"),
            ("Host", r"C:\Windows\System32\svchost.exe"),
            ("BrokerTool", r"C:\Windows\System32\BrokerTool.exe"),
        ] {
            let a = app(title, target);
            assert!(is_junk_app(&a), "{title} ({target}) should be junk");
        }
    }

    #[test]
    fn junk_filter_checks_aumid_and_exe_stem() {
        let broker_aumid = App {
            title: "Generic Host".into(),
            target: None,
            aumid: Some("Microsoft.RuntimeBroker_12345!App".into()),
            launch_args: Vec::new(),
        };
        assert!(is_junk_app(&broker_aumid));
        let shell_exp = App {
            title: "Generic Host 2".into(),
            target: None,
            aumid: Some("Microsoft.ShellExperienceHost_12345!App".into()),
            launch_args: Vec::new(),
        };
        assert!(is_junk_app(&shell_exp));
        let terminal = App {
            title: "Windows Terminal".into(),
            target: Some(r"C:\WindowsApps\WindowsTerminal.exe".into()),
            aumid: Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into()),
            launch_args: Vec::new(),
        };
        assert!(!is_junk_app(&terminal));
        let filtered = filter_junk_apps(vec![
            broker_aumid,
            terminal.clone(),
            App {
                title: "Settings".into(),
                target: None,
                aumid: None,
                launch_args: Vec::new(),
            },
        ]);
        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().any(|a| a.title == "Windows Terminal"));
        assert!(filtered.iter().any(|a| a.title == "Settings"));
    }

    #[test]
    fn profile_search_item_has_unique_id_and_profile_aliases() {
        let exe = r"C:\Chrome\chrome.exe";
        let work = crate::profiles::app_for_profile("Chrome", exe, "Profile 1", "Work");
        let personal = crate::profiles::app_for_profile("Chrome", exe, "Profile 2", "Personal");
        let work_item = work.search_item();
        let personal_item = personal.search_item();
        assert_ne!(work_item.id, personal_item.id);
        assert!(work_item.id.contains("--profile-directory=Profile 1"));
        assert_eq!(work_item.title, "Chrome — Work");
        assert_eq!(work_item.kind, ItemKind::App);
        for alias in ["chrome", "work"] {
            assert!(
                work_item.aliases.contains(&alias.to_owned()),
                "missing {alias} in {:?}",
                work_item.aliases
            );
        }
        assert_eq!(work_item.exe.as_deref(), Some("chrome.exe"));
    }
}
