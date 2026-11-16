//! Prefer an existing browser tab (QL-03).
//!
//! Raycast's "prefer existing tab" needs its browser extension to answer
//! "is this URL already open?". This module builds the launcher side of
//! that contract, with no extension required to compile or test:
//!
//! * [`normalize_url`] canonicalizes URLs (lowercase scheme/host, default
//!   ports, fragments, trailing slashes) so `https://example.test/a/`,
//!   `https://example.test/a` and `HTTPS://EXAMPLE.TEST:443/a#top` all
//!   match the same tab. [`urls_match`] is exact match on the canonical
//!   form.
//! * [`ExistingTabMatcher`] finds the tab to activate, with
//!   [`ExistingTabMatcher::find_best`] trying an exact match before glob
//!   patterns (`*` wildcards, see [`glob_match`]) for "any page on this
//!   host" style rules.
//! * [`BrowserTabBridge`] is the extension seam: list tabs and activate
//!   one. [`InMemoryBridge`] is the test/lab fake; [`StubTabBridge`]
//!   models "extension not installed" and always errors, so callers fall
//!   back to launching a new tab. A production bridge would implement the
//!   trait over the Chromium extension's local message port; pinning that
//!   protocol here keeps the launcher testable without it.
//!
//! Activation is a side effect: [`record_tab_activation`] gates it behind
//! `skip_if_dry_run` (recording `BrowserTabActivate` in lab/tests), and
//! the in-memory fake additionally remembers what it activated.
//!
//! Typical caller flow: `prefer_existing_tab`; on `Ok(Some(tab))` stop,
//! on `Ok(None)` or `Err(_)` proceed to [`crate::launch::launch_url`].

use crate::error::LinksError;
use std::sync::Mutex;

/// One open browser tab as the extension would report it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserTab {
    /// Extension-assigned tab id (unique per window/profile session).
    pub id: String,
    /// The tab's full URL.
    pub url: String,
    /// The tab's title (may be empty).
    pub title: String,
}

impl BrowserTab {
    /// A tab with just an id, URL and title.
    #[must_use]
    pub fn new(id: impl Into<String>, url: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            url: url.into(),
            title: title.into(),
        }
    }
}

/// Canonicalizes a URL for comparison, or `None` when unparseable.
///
/// Lowercases scheme and host, drops the default port (`80`/`443`),
/// strips the fragment, and drops a trailing `/` on longer paths.
/// The query is preserved byte-for-byte, order included.
#[must_use]
pub fn normalize_url(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "file") {
        return None;
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => 0,
    };
    let port = parsed.port().filter(|port| *port != default_port);
    let mut path = parsed.path().to_owned();
    if path.is_empty() {
        path.push('/');
    }
    if path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    let mut normalized = format!("{scheme}://{host}");
    if let Some(port) = port {
        normalized.push(':');
        normalized.push_str(&port.to_string());
    }
    normalized.push_str(&path);
    if let Some(query) = parsed.query() {
        normalized.push('?');
        normalized.push_str(query);
    }
    Some(normalized)
}

/// `true` when two URLs are the same page modulo the normalization rules.
#[must_use]
pub fn urls_match(left: &str, right: &str) -> bool {
    match (normalize_url(left), normalize_url(right)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Matches a glob `pattern` against `text`, where `*` matches any
/// (possibly empty) run of characters. Everything else matches literally.
/// Case-sensitive; [`ExistingTabMatcher::find_pattern`] normalizes tabs
/// but not the pattern, so patterns should already be normalized.
#[must_use]
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    glob_match_here(&pattern, &text)
}

fn glob_match_here(pattern: &[char], text: &[char]) -> bool {
    let mut p = 0;
    let mut t = 0;
    let mut star = None;
    let mut retry = 0usize;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            retry = t;
        } else if let Some(star) = star {
            p = star + 1;
            retry += 1;
            t = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

/// Matches open tabs against a target URL.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExistingTabMatcher;

impl ExistingTabMatcher {
    /// The first tab whose URL exactly matches `target_url` (normalized).
    #[must_use]
    pub fn find_exact<'a>(
        &self,
        target_url: &str,
        tabs: &'a [BrowserTab],
    ) -> Option<&'a BrowserTab> {
        tabs.iter().find(|tab| urls_match(&tab.url, target_url))
    }

    /// The first tab matching the glob `pattern` (see [`glob_match`]).
    ///
    /// Tab URLs are normalized before matching; the pattern should be
    /// normalized too (or use [`normalize_url`] on it first — patterns
    /// with `*` do not parse as URLs, so callers lowercase scheme/host
    /// themselves when the pattern mixes case).
    #[must_use]
    pub fn find_pattern<'a>(
        &self,
        pattern: &str,
        tabs: &'a [BrowserTab],
    ) -> Option<&'a BrowserTab> {
        tabs.iter().find(|tab| match normalize_url(&tab.url) {
            Some(normalized) => glob_match(pattern, &normalized),
            None => false,
        })
    }

    /// Exact match first, then the glob `pattern` when given.
    #[must_use]
    pub fn find_best<'a>(
        &self,
        target_url: &str,
        pattern: Option<&str>,
        tabs: &'a [BrowserTab],
    ) -> Option<&'a BrowserTab> {
        self.find_exact(target_url, tabs)
            .or_else(|| pattern.and_then(|pattern| self.find_pattern(pattern, tabs)))
    }

    /// Every tab that exactly matches `target_url`, in list order.
    #[must_use]
    pub fn ranked_exact<'a>(
        &self,
        target_url: &str,
        tabs: &'a [BrowserTab],
    ) -> Vec<&'a BrowserTab> {
        tabs.iter()
            .filter(|tab| urls_match(&tab.url, target_url))
            .collect()
    }
}

/// Records a tab activation the way every other side effect records:
/// under dry-run/lab it appends `BrowserTabActivate` to the platform
/// dry-run log and reports `true`; otherwise it reports `false` and the
/// bridge performs the real IPC.
pub fn record_tab_activation(tab_id: &str, url: &str) -> bool {
    zug_platform::skip_if_dry_run(
        "BrowserTabActivate",
        format!("tabId={tab_id:?} url={url:?}"),
    )
}

/// The browser-extension seam.
pub trait BrowserTabBridge {
    /// Lists the tabs the extension currently reports.
    fn list_tabs(&self) -> Result<Vec<BrowserTab>, LinksError>;

    /// Activates (focuses) one tab by id.
    fn activate_tab(&self, tab_id: &str) -> Result<(), LinksError>;

    /// Activates an already-open match for `target_url` and returns it.
    ///
    /// `Ok(Some(tab))` means the tab is now active (caller stops);
    /// `Ok(None)` means no tab matched (caller launches a new one);
    /// `Err(_)` means the bridge is unavailable (caller launches a new
    /// one). `pattern` is an optional glob tried after an exact match.
    fn prefer_existing_tab(
        &self,
        target_url: &str,
        pattern: Option<&str>,
    ) -> Result<Option<BrowserTab>, LinksError> {
        let tabs = self.list_tabs()?;
        let matcher = ExistingTabMatcher;
        let Some(tab) = matcher.find_best(target_url, pattern, &tabs).cloned() else {
            return Ok(None);
        };
        self.activate_tab(&tab.id)?;
        Ok(Some(tab))
    }
}

/// The test/lab fake: a fixed tab list that records activations.
#[derive(Debug, Default)]
pub struct InMemoryBridge {
    tabs: Vec<BrowserTab>,
    activated: Mutex<Vec<String>>,
    /// When `true`, every call fails as "extension not installed".
    unavailable: bool,
}

impl InMemoryBridge {
    /// A bridge holding `tabs` (no activations yet).
    #[must_use]
    pub fn new(tabs: Vec<BrowserTab>) -> Self {
        Self {
            tabs,
            activated: Mutex::new(Vec::new()),
            unavailable: false,
        }
    }

    /// A bridge that always reports the extension as missing.
    #[must_use]
    pub fn unavailable() -> Self {
        Self {
            tabs: Vec::new(),
            activated: Mutex::new(Vec::new()),
            unavailable: true,
        }
    }

    /// Tab ids activated so far, in order.
    pub fn activated(&self) -> Vec<String> {
        self.activated
            .lock()
            .expect("bridge mutex poisoned")
            .clone()
    }
}

impl BrowserTabBridge for InMemoryBridge {
    fn list_tabs(&self) -> Result<Vec<BrowserTab>, LinksError> {
        if self.unavailable {
            return Err(LinksError::Bridge(
                "chromium extension not installed".to_owned(),
            ));
        }
        Ok(self.tabs.clone())
    }

    fn activate_tab(&self, tab_id: &str) -> Result<(), LinksError> {
        if self.unavailable {
            return Err(LinksError::Bridge(
                "chromium extension not installed".to_owned(),
            ));
        }
        let tab = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .ok_or_else(|| LinksError::Bridge(format!("tab {tab_id:?} is not open")))?;
        // The dry-run log is the assertion surface; the fake remembers
        // the activation either way since it never touches a browser.
        let _ = record_tab_activation(tab_id, &tab.url);
        self.activated
            .lock()
            .expect("bridge mutex poisoned")
            .push(tab_id.to_owned());
        Ok(())
    }
}

/// Models "Chromium extension not installed": every call fails, so the
/// caller-visible behaviour is "always launch a new tab".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StubTabBridge;

impl BrowserTabBridge for StubTabBridge {
    fn list_tabs(&self) -> Result<Vec<BrowserTab>, LinksError> {
        Err(LinksError::Bridge(
            "chromium extension not installed; install the Zug browser extension to prefer existing tabs"
                .to_owned(),
        ))
    }

    fn activate_tab(&self, _tab_id: &str) -> Result<(), LinksError> {
        self.list_tabs()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::PLATFORM_TEST_LOCK;
    use std::sync::Mutex;

    fn tabs() -> Vec<BrowserTab> {
        vec![
            BrowserTab::new("t1", "https://example.test/a", "A"),
            BrowserTab::new("t2", "https://example.test/a/", "A slash"),
            BrowserTab::new("t3", "http://example.test/a", "HTTP"),
        ]
    }

    #[test]
    fn normalization_unifies_case_ports_fragments_and_trailing_slashes() {
        let expected = "https://example.test/a";
        for variant in [
            "https://example.test/a",
            "https://example.test/a/",
            "HTTPS://EXAMPLE.TEST/a",
            "https://example.test:443/a",
            "https://example.test/a#section",
            "  https://example.test/a  ",
        ] {
            assert_eq!(
                normalize_url(variant).as_deref(),
                Some(expected),
                "{variant:?}"
            );
        }
        assert_eq!(
            normalize_url("http://example.test:8080/a").unwrap(),
            "http://example.test:8080/a"
        );
        assert_eq!(
            normalize_url("https://example.test/a?x=1&y=2").unwrap(),
            "https://example.test/a?x=1&y=2",
            "query preserved in order"
        );
        assert!(normalize_url("not a url").is_none());
        assert!(normalize_url("ftp://example.test/a").is_none());
    }

    #[test]
    fn exact_matching_uses_the_normalized_form() {
        assert!(urls_match(
            "https://example.test/a/",
            "https://example.test/a#x"
        ));
        assert!(!urls_match(
            "https://example.test/a",
            "http://example.test/a"
        ));
        assert!(!urls_match(
            "https://example.test/a",
            "https://other.test/a"
        ));
        assert!(!urls_match(
            "https://example.test/a?x=1",
            "https://example.test/a?x=2"
        ));

        let matcher = ExistingTabMatcher;
        let tabs = tabs();
        let found = matcher.find_exact("https://example.test/a", &tabs).unwrap();
        assert_eq!(found.id, "t1", "first exact tab wins");
        assert_eq!(
            matcher.ranked_exact("https://example.test/a", &tabs).len(),
            2
        );
    }

    #[test]
    fn glob_patterns_match_host_wide_and_deeply() {
        assert!(glob_match(
            "https://example.test/*",
            "https://example.test/a/b?x=1"
        ));
        assert!(glob_match(
            "https://example.test/*/edit",
            "https://example.test/a/edit"
        ));
        assert!(glob_match(
            "https://example.test/*/edit",
            "https://example.test/a/b/edit"
        ));
        assert!(!glob_match(
            "https://example.test/*",
            "https://other.test/a"
        ));
        assert!(glob_match("*", ""), "a lone star matches the empty string");
        assert!(!glob_match(
            "https://example.test/a",
            "https://example.test/ab"
        ));

        let matcher = ExistingTabMatcher;
        let tabs = vec![
            BrowserTab::new("t1", "https://example.test/a", ""),
            BrowserTab::new("t2", "https://other.test/a", ""),
        ];
        let found = matcher
            .find_pattern("https://example.test/*", &tabs)
            .unwrap();
        assert_eq!(found.id, "t1");
    }

    #[test]
    fn find_best_prefers_exact_over_pattern() {
        let matcher = ExistingTabMatcher;
        let tabs = tabs();
        let exact = matcher
            .find_best("https://example.test/a", Some("https://*"), &tabs)
            .unwrap();
        assert_eq!(exact.id, "t1");
        // No exact match: the pattern catches the first tab.
        let pattern = matcher
            .find_best(
                "https://example.test/missing",
                Some("https://example.test/*"),
                &tabs,
            )
            .unwrap();
        assert_eq!(pattern.id, "t1");
        assert!(matcher
            .find_best(
                "https://example.test/missing",
                Some("https://none.test/*"),
                &tabs
            )
            .is_none());
    }

    #[test]
    fn bridge_activates_the_first_match_and_remembers_it() {
        let bridge = InMemoryBridge::new(tabs());
        let tab = bridge
            .prefer_existing_tab("https://example.test/a/", None)
            .unwrap()
            .expect("a tab must be activated");
        assert_eq!(tab.id, "t1");
        assert_eq!(bridge.activated(), vec!["t1"]);

        // No match: Ok(None), nothing activated.
        assert_eq!(
            bridge
                .prefer_existing_tab("https://example.test/nope", None)
                .unwrap(),
            None
        );
        assert_eq!(bridge.activated(), vec!["t1"]);

        // Activating an unknown tab is an error, not a silent no-op.
        assert!(bridge.activate_tab("ghost").is_err());
    }

    #[test]
    fn bridge_activation_is_recorded_in_the_dry_run_log() {
        let _guard = PLATFORM_TEST_LOCK.lock().expect("platform lock poisoned");
        let prior_lab = zug_platform::lab_mode();
        let prior_env = std::env::var_os("ZUG_LAB").is_some();
        let captured = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&captured);
        zug_platform::register_dry_run_hook(move |entry| {
            if entry.api == "BrowserTabActivate" {
                sink.lock().expect("captured poisoned").push(entry.clone());
            }
        });
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();

        let bridge = InMemoryBridge::new(tabs());
        bridge.activate_tab("t2").unwrap();
        assert_eq!(bridge.activated(), vec!["t2"]);

        let entries = captured.lock().unwrap();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(
            entries[0],
            zug_platform::SideEffect::new(
                "BrowserTabActivate",
                r#"tabId="t2" url="https://example.test/a/""#
            )
        );
        drop(entries);
        zug_platform::clear_dry_run_hooks();
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn unavailable_bridges_tell_the_caller_to_launch_new() {
        let unavailable = InMemoryBridge::unavailable();
        assert!(matches!(
            unavailable.prefer_existing_tab("https://example.test/a", None),
            Err(LinksError::Bridge(_))
        ));

        let stub = StubTabBridge;
        assert!(matches!(
            stub.prefer_existing_tab("https://example.test/a", None),
            Err(LinksError::Bridge(_))
        ));
        assert!(stub.list_tabs().is_err());
    }
}
