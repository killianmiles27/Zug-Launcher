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
        return deduplicate(fixtures.iter().cloned());
    }
    let mut apps = crate::windows_enum::apps_folder();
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
    deduplicate(apps)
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
