//! Chromium browser-profile entries (APP-10).
//!
//! Chrome, Edge and Brave keep every profile's display name in
//! `%LOCALAPPDATA%\<vendor>\<browser>\User Data\Local State`, under
//! `profile.info_cache`: keys are profile directories (`Default`,
//! `Profile 1`, …), values carry `name`. Each profile becomes its own
//! [`App`] titled `<Browser> — <ProfileName>` (e.g. `Chrome — Work`)
//! with `--profile-directory=<dir>` in [`App::launch_args`], so
//! searching `work` finds the profile and Enter opens that profile,
//! not the browser default.
//!
//! Parsing is pure ([`parse_local_state`], [`apps_from_local_state`])
//! over injected JSON: unit tests (and lab) never read the real user
//! `%LOCALAPPDATA%`. The only filesystem read ([`discover_profiles`])
//! is gated through [`zug_platform::skip_if_dry_run`] like every other
//! side effect, and a missing or malformed `Local State` file yields
//! no entries, never an error.

use crate::index::App;

/// One browser family that exposes profiles through `Local State`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowserSpec {
    /// Short label used in entry titles (`Chrome`, `Edge`, `Brave`).
    pub name: &'static str,
    /// `Local State` path relative to `%LOCALAPPDATA%`.
    pub local_state_rel: &'static str,
    /// Executable path relative to the install root (joined onto
    /// `exe_root_var` in [`discover_profiles`]).
    pub exe_rel: &'static str,
    /// Environment variable holding the install root
    /// (`ProgramFiles` or `ProgramFiles(x86)`).
    pub exe_root_var: &'static str,
}

/// Chrome: `%LOCALAPPDATA%\Google\Chrome\User Data\Local State`.
pub const CHROME: BrowserSpec = BrowserSpec {
    name: "Chrome",
    local_state_rel: r"Google\Chrome\User Data\Local State",
    exe_rel: r"Google\Chrome\Application\chrome.exe",
    exe_root_var: "ProgramFiles",
};

/// Edge: `%LOCALAPPDATA%\Microsoft\Edge\User Data\Local State`.
pub const EDGE: BrowserSpec = BrowserSpec {
    name: "Edge",
    local_state_rel: r"Microsoft\Edge\User Data\Local State",
    exe_rel: r"Microsoft\Edge\Application\msedge.exe",
    exe_root_var: "ProgramFiles(x86)",
};

/// Brave: `%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data\Local State`.
pub const BRAVE: BrowserSpec = BrowserSpec {
    name: "Brave",
    local_state_rel: r"BraveSoftware\Brave-Browser\User Data\Local State",
    exe_rel: r"BraveSoftware\Brave-Browser\Application\brave.exe",
    exe_root_var: "ProgramFiles",
};

/// The browser families with profile entries, in discovery order.
pub const BROWSERS: [BrowserSpec; 3] = [CHROME, EDGE, BRAVE];

/// Parse a `Local State` document into `(profile directory, display
/// name)` pairs, sorted by directory (`Default` first).
///
/// Missing or malformed JSON — invalid text, a non-object
/// `profile.info_cache`, or non-object per-profile entries — yields
/// no pairs rather than an error. A profile with no usable `name`
/// (missing, empty or blank) falls back to its directory name, so
/// `"Default"` stays `"Default"` and an unnamed `"Profile 2"` stays
/// `"Profile 2"`.
pub fn parse_local_state(json: &str) -> Vec<(String, String)> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let Some(cache) = value
        .get("profile")
        .and_then(|profile| profile.get("info_cache"))
        .and_then(|cache| cache.as_object())
    else {
        return Vec::new();
    };
    let mut profiles: Vec<(String, String)> = cache
        .iter()
        .filter_map(|(dir, info)| {
            let dir = dir.trim();
            if dir.is_empty() || !info.is_object() {
                return None;
            }
            let name = info
                .get("name")
                .and_then(|name| name.as_str())
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(dir)
                .to_owned();
            Some((dir.to_owned(), name))
        })
        .collect();
    profiles.sort_by(|a, b| a.0.cmp(&b.0));
    profiles
}

/// The launch arguments that open `dir` in `exe`: exactly one
/// `--profile-directory=<dir>`.
pub fn profile_launch_args(dir: &str) -> Vec<String> {
    vec![format!("--profile-directory={dir}")]
}

/// One [`App`] for a single browser profile: titled
/// `<Browser> — <ProfileName>`, targeting the browser exe with the
/// profile-directory launch argument.
pub fn app_for_profile(browser: &str, exe: &str, dir: &str, name: &str) -> App {
    App {
        title: format!("{browser} — {name}"),
        target: Some(exe.to_owned()),
        aumid: None,
        launch_args: profile_launch_args(dir),
    }
}

/// Every profile entry parsed from a `Local State` document for
/// `browser`, targeting `exe`. Malformed documents yield none.
pub fn apps_from_local_state(browser: &str, exe: &str, json: &str) -> Vec<App> {
    parse_local_state(json)
        .into_iter()
        .map(|(dir, name)| app_for_profile(browser, exe, &dir, &name))
        .collect()
}

/// Discover profile entries for Chrome, Edge and Brave from the real
/// `%LOCALAPPDATA%` `Local State` files.
///
/// Dry-run/lab records a `ReadFile` intent per browser through
/// [`zug_platform::skip_if_dry_run`] and returns no entries, so the
/// real user directory is never read in tests or lab. A browser whose
/// `Local State` file is missing, unreadable or malformed is skipped
/// silently; the others still contribute their profiles.
pub fn discover_profiles() -> Vec<App> {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for spec in BROWSERS {
        let path = std::path::PathBuf::from(&local_app_data).join(spec.local_state_rel);
        if zug_platform::skip_if_dry_run("ReadFile", path.display().to_string()) {
            continue;
        }
        let Some(exe) = browser_exe(&spec) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        out.extend(apps_from_local_state(spec.name, &exe, &text));
    }
    out
}

fn browser_exe(spec: &BrowserSpec) -> Option<String> {
    let root = std::env::var_os(spec.exe_root_var)?;
    Some(
        std::path::PathBuf::from(root)
            .join(spec.exe_rel)
            .display()
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME_EXE: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";

    #[test]
    fn parses_chrome_local_state_into_profile_apps() {
        let json = r#"{"profile":{"info_cache":{"Default":{"name":"Person 1"},"Profile 1":{"name":"Work"},"Profile 2":{"name":"Personal"}}}}"#;
        let apps = apps_from_local_state("Chrome", CHROME_EXE, json);
        assert_eq!(apps.len(), 3);
        assert_eq!(
            apps[0],
            App {
                title: "Chrome — Person 1".to_owned(),
                target: Some(CHROME_EXE.to_owned()),
                aumid: None,
                launch_args: vec!["--profile-directory=Default".to_owned()],
            }
        );
        assert_eq!(apps[1].title, "Chrome — Work");
        assert_eq!(
            apps[1].launch_args,
            vec!["--profile-directory=Profile 1".to_owned()]
        );
        assert_eq!(apps[2].title, "Chrome — Personal");
        assert_eq!(
            apps[2].launch_args,
            vec!["--profile-directory=Profile 2".to_owned()]
        );
    }

    #[test]
    fn parses_edge_and_brave_forms() {
        let edge = apps_from_local_state(
            "Edge",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r#"{"profile":{"info_cache":{"Default":{"name":"Default"},"Profile 3":{"name":"Clients"}}}}"#,
        );
        assert_eq!(edge.len(), 2);
        assert_eq!(edge[0].title, "Edge — Default");
        assert_eq!(edge[1].title, "Edge — Clients");
        assert_eq!(
            edge[1].launch_args,
            vec!["--profile-directory=Profile 3".to_owned()]
        );
        let brave = apps_from_local_state(
            "Brave",
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
            r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}"#,
        );
        assert_eq!(brave.len(), 1);
        assert_eq!(brave[0].title, "Brave — Work");
        assert_eq!(
            brave[0].launch_args,
            vec!["--profile-directory=Profile 1".to_owned()]
        );
    }

    #[test]
    fn empty_names_fall_back_to_the_directory() {
        let json = r#"{"profile":{"info_cache":{"Default":{"name":""},"Profile 2":{"is_using_default_name":true},"Profile 9":{"name":"  "}}}}"#;
        let pairs = parse_local_state(json);
        assert_eq!(
            pairs,
            [
                ("Default".to_owned(), "Default".to_owned()),
                ("Profile 2".to_owned(), "Profile 2".to_owned()),
                ("Profile 9".to_owned(), "Profile 9".to_owned()),
            ]
        );
    }

    #[test]
    fn missing_or_malformed_json_yields_no_entries() {
        for json in [
            "",
            "not json",
            "{}",
            r#"{"profile":{}}"#,
            r#"{"profile":{"info_cache":[]}}"#,
            r#"{"profile":{"info_cache":"nope"}}"#,
            r#"{"profile":{"info_cache":{"Profile 1":"Work"}}}"#,
            r#"{"profile":{"info_cache":{"":{"name":"Work"}}}}"#,
        ] {
            assert!(
                parse_local_state(json).is_empty(),
                "expected no profiles for {json:?}"
            );
            assert!(
                apps_from_local_state("Chrome", CHROME_EXE, json).is_empty(),
                "expected no apps for {json:?}"
            );
        }
    }

    #[test]
    fn discover_profiles_records_dry_run_and_reads_nothing() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("env lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe {
            std::env::set_var("ZUG_DRY_RUN", "1");
        }
        zug_platform::log().clear();
        assert!(discover_profiles().is_empty());
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "ReadFile" && e.detail.contains("Local State")));
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe {
                std::env::set_var("ZUG_DRY_RUN", v);
            },
            None => unsafe {
                std::env::remove_var("ZUG_DRY_RUN");
            },
        }
    }
}
