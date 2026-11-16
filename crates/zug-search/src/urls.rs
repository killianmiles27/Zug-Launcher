//! SRCH-13 — URL detection.
//!
//! Raycast parity (`docs/spec/features/SRCH-13.md`): a typed URL or domain
//! surfaces open actions; `https://` is inferred. Same + "open in browser
//! profile X".
//!
//! * [`detect_url`] — classifies the raw query as [`DetectedUrl`] or
//!   `None` using the [`url`] crate: explicit schemes (`https://…`) parse
//!   directly, bare domains (`github.com`, `github.com/issues`,
//!   `localhost:8080`, `192.168.1.1`) are inferred as `https://…`.
//!   Plain words, anything with whitespace, and non-URLs are `None`.
//! * [`url_actions`] — [`SearchItem`]s for the detected URL: `Open …`
//!   plus one `Open in <profile> …` per [`BrowserProfile`], each carrying
//!   the url crate's canonical form (trailing slash normalized).
//! * [`prepend_url_actions`] — the shell glue: URL actions jump to the
//!   top of a ranked list (they are *the* intent for a URL query).
//! * [`open_url`] / [`open_url_in_profile`] — dry-run `ShellExecuteExW`
//!   via [`skip_if_dry_run`]: in lab the intent is recorded in the dry-run
//!   log and nothing launches (AGENTS.md §2.4); on Windows the URL is
//!   opened with the default browser (or the profile's executable).
//!
//! [`skip_if_dry_run`]: zug_platform::skip_if_dry_run

use std::io;

use url::Url;

use crate::item::{ItemKind, SearchItem};
use crate::rank::ScoredItem;
use crate::score::{FieldKind, ScoreBreakdown, Sensitivity};

/// A classified URL query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedUrl {
    /// The verbatim trimmed query (`github.com/issues`).
    pub original: String,
    /// The canonical URL with scheme (`https://github.com/issues`).
    pub resolved: String,
    /// The host (`github.com`, `localhost`, `192.168.1.1`).
    pub host: String,
    /// `true` when the query carried an explicit `scheme://`.
    pub is_explicit_scheme: bool,
}

impl DetectedUrl {
    /// The [`Url`] parsed from [`DetectedUrl::resolved`].
    pub fn url(&self) -> Option<Url> {
        Url::parse(&self.resolved).ok()
    }
}

/// One browser profile for the "open in browser profile X" action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserProfile {
    /// Profile name shown in the action title (`"Work"`, `"Personal"`).
    pub name: String,
    /// Browser executable path (e.g. `chrome.exe`); `None` = default browser.
    pub executable: Option<String>,
    /// Extra args selecting the profile (`--profile-directory=Work`).
    pub profile_arg: String,
}

impl BrowserProfile {
    /// A profile without an explicit executable (default browser +
    /// `profile_arg`).
    pub fn new(name: impl Into<String>, profile_arg: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            executable: None,
            profile_arg: profile_arg.into(),
        }
    }

    /// Builder: browser executable.
    pub fn executable(mut self, executable: impl Into<String>) -> Self {
        self.executable = Some(executable.into());
        self
    }
}

/// Classifies `query` as a URL/domain, inferring `https://` when no scheme
/// was typed. Returns `None` for plain words, queries with whitespace,
/// and anything the [`url`] crate rejects.
///
/// Rules: a single whitespace-free token; an explicit `scheme://` parses
/// via [`Url::parse`] and needs a host; a bare token parses as
/// `https://<token>` and needs a dot in the host (or `localhost`, or an
/// IP, or a `:port`) so `arc` and `hdr` never surface open actions.
pub fn detect_url(query: &str) -> Option<DetectedUrl> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().any(|ch| ch.is_whitespace()) {
        return None;
    }
    if trimmed.contains("://") {
        let url = Url::parse(trimmed).ok()?;
        let host = url.host_str()?.to_owned();
        if host.is_empty() {
            return None;
        }
        return Some(DetectedUrl {
            original: trimmed.to_owned(),
            resolved: url.to_string(),
            host,
            is_explicit_scheme: true,
        });
    }
    // Bare domain: reject characters that cannot appear in a host/path
    // before paying for a parse (spaces already excluded above).
    if trimmed.contains(['<', '>', '"', '\'', '|', '^', '`', '{', '}']) {
        return None;
    }
    let url = Url::parse(&format!("https://{trimmed}")).ok()?;
    let host = url.host_str()?.to_owned();
    if !is_domain_host(&host, &url) {
        return None;
    }
    Some(DetectedUrl {
        original: trimmed.to_owned(),
        resolved: url.to_string(),
        host,
        is_explicit_scheme: false,
    })
}

/// `true` when `query` would surface URL open actions.
pub fn is_url_query(query: &str) -> bool {
    detect_url(query).is_some()
}

/// Whether `host` looks like a domain worth opening: it contains a dot,
/// is `localhost`, is an IPv4/IPv6 literal, or carries a port.
fn is_domain_host(host: &str, url: &Url) -> bool {
    if host == "localhost" {
        return true;
    }
    if url.port().is_some() {
        return true;
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    // A dot with a non-empty, non-numeric-only TLD (`github.com` yes,
    // `a.b` yes, `.com` no, `192.168` no — already an IP check above).
    let Some(dot) = host.rfind('.') else {
        return false;
    };
    if dot == 0 || dot + 1 >= host.len() {
        return false;
    }
    let tld = &host[dot + 1..];
    tld.chars().all(|ch| ch.is_ascii_alphabetic()) && tld.len() >= 2
}

/// Stable id for the plain open action.
pub const URL_OPEN_ID: &str = "url-open";
/// Prefix for per-profile open ids (`url-open-in-<slug>`).
pub const URL_OPEN_IN_PREFIX: &str = "url-open-in-";

/// One [`SearchItem`] per action for `detected`: `Open …` plus one per
/// profile. `profiles` empty yields just the plain open.
pub fn url_actions(detected: &DetectedUrl, profiles: &[BrowserProfile]) -> Vec<SearchItem> {
    let mut items = vec![SearchItem::new(
        URL_OPEN_ID,
        format!("Open {}", detected.resolved),
        ItemKind::Command,
    )
    .subtitle("Open in the default browser")
    .keywords([detected.resolved.clone(), detected.host.clone()])];
    for profile in profiles {
        let slug = profile.name.to_ascii_lowercase().replace(' ', "-");
        items.push(
            SearchItem::new(
                format!("{URL_OPEN_IN_PREFIX}{slug}"),
                format!("Open in {} — {}", profile.name, detected.resolved),
                ItemKind::Command,
            )
            .subtitle(format!("Open in the {} browser profile", profile.name))
            .keywords([
                detected.resolved.clone(),
                detected.host.clone(),
                profile.name.clone(),
            ]),
        );
    }
    items
}

/// URL-action rows with pinned-low scores for prepending (see
/// [`prepend_url_actions`]).
fn url_scored(item: SearchItem) -> ScoredItem {
    ScoredItem {
        item,
        breakdown: ScoreBreakdown {
            total: 1.40,
            tier: 0,
            match_score: 0.90,
            field: FieldKind::Title,
            field_weight: FieldKind::Title.weight(),
            position_bonus: 0.25,
            typo_penalty: 0.0,
            gap_penalty: 0.0,
            length_penalty: 0.0,
            frecency: 0.0,
            query_learning: 0.0,
            type_prior: ItemKind::Command.type_prior(),
            popularity_prior: 0.0,
            vendor_penalty: 0.0,
            sensitivity_min: Sensitivity::Medium.min_score(),
        },
    }
}

/// Prepends URL open actions for `query` to `ranked` (URL queries only;
/// otherwise `ranked` is returned unchanged).
///
/// On URL queries the open actions are the intent, so they lead the list
/// (in [`url_actions`] order) ahead of any fuzzy hits.
pub fn prepend_url_actions(
    ranked: Vec<ScoredItem>,
    query: &str,
    profiles: &[BrowserProfile],
) -> Vec<ScoredItem> {
    let Some(detected) = detect_url(query) else {
        return ranked;
    };
    let mut out: Vec<ScoredItem> = url_actions(&detected, profiles)
        .into_iter()
        .map(url_scored)
        .collect();
    out.extend(ranked);
    out
}

/// Opens `url` in the default browser (`ShellExecuteExW`, dry-run in lab).
///
/// Dry-run records `ShellExecuteExW url="<url>"` and returns `Ok`; the
/// real run forwards to [`zug_platform::run_system_command`] (which is
/// itself dry-run aware — outside dry-run it executes `ShellExecuteW`
/// once, with no double logging).
pub fn open_url(url: &str) -> io::Result<()> {
    open_url_impl(url, None)
}

/// Opens `detected` in `profile`'s browser executable with its profile arg.
pub fn open_url_in_profile(detected: &DetectedUrl, profile: &BrowserProfile) -> io::Result<()> {
    let exe = profile.executable.as_deref();
    let params = profile.profile_arg.clone();
    open_url_impl(&detected.resolved, Some((exe, params)))
}

fn open_url_impl(url: &str, profile: Option<(Option<&str>, String)>) -> io::Result<()> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty url"));
    }
    if trimmed.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "NUL in url"));
    }
    let detail = match &profile {
        Some((exe, params)) => format!("url={trimmed:?} executable={exe:?} params={params:?}"),
        None => format!("url={trimmed:?}"),
    };
    if zug_platform::skip_if_dry_run("ShellExecuteExW", detail.clone()) {
        return Ok(());
    }
    // Real run: the platform wrapper re-checks dry-run (already false
    // here) and calls ShellExecuteW exactly once.
    match profile {
        Some((Some(exe), params)) => {
            zug_platform::run_system_command(exe, &format!("{params} {trimmed}"))
        }
        Some((None, _)) => zug_platform::run_system_command(trimmed, ""),
        None => zug_platform::run_system_command(trimmed, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_domains_infer_https_and_explicit_schemes_round_trip() {
        let detected = detect_url("github.com").expect("bare domain");
        assert_eq!(detected.resolved, "https://github.com/");
        assert_eq!(detected.host, "github.com");
        assert!(!detected.is_explicit_scheme);
        assert_eq!(detected.original, "github.com");

        let detected = detect_url("github.com/issues").expect("path");
        assert_eq!(detected.resolved, "https://github.com/issues");
        assert!(!detected.is_explicit_scheme);

        let detected = detect_url("http://example.com").expect("explicit");
        assert_eq!(detected.resolved, "http://example.com/");
        assert!(detected.is_explicit_scheme);
        assert_eq!(detected.host, "example.com");

        assert!(is_url_query("localhost:8080"));
        assert!(is_url_query("192.168.1.1"));
        assert!(is_url_query("https://rust-lang.org"));
    }

    #[test]
    fn plain_words_and_spaced_queries_are_not_urls() {
        for query in [
            "arc",
            "hdr",
            "github",
            "hello world",
            "open github.com",
            "",
            "   ",
            "a.b",
            ".com",
            "foo|bar.com",
        ] {
            assert!(!is_url_query(query), "{query:?} must not be a URL");
            assert!(detect_url(query).is_none(), "{query:?}");
        }
    }

    #[test]
    fn url_actions_include_open_and_each_profile() {
        let detected = detect_url("github.com").unwrap();
        let profiles = vec![
            BrowserProfile::new("Work", "--profile-directory=Work").executable("chrome.exe"),
            BrowserProfile::new("Personal", "--profile-directory=Personal"),
        ];
        let items = url_actions(&detected, &profiles);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, URL_OPEN_ID);
        assert!(items[0].title.contains("https://github.com"));
        assert_eq!(items[1].id, "url-open-in-work");
        assert!(items[1].title.contains("Work"));
        assert_eq!(items[2].id, "url-open-in-personal");
        // No profiles: just the plain open.
        assert_eq!(url_actions(&detected, &[]).len(), 1);
    }

    #[test]
    fn url_actions_lead_a_url_query_but_not_a_plain_query() {
        let profiles = vec![BrowserProfile::new("Work", "--profile-directory=Work")];
        let ranked = vec![ScoredItem {
            item: SearchItem::new("arc", "Arc", ItemKind::App),
            breakdown: ScoreBreakdown {
                total: 0.50,
                tier: 2,
                match_score: 0.50,
                field: FieldKind::Title,
                field_weight: 0.90,
                position_bonus: 0.0,
                typo_penalty: 0.0,
                gap_penalty: 0.0,
                length_penalty: 0.0,
                frecency: 0.0,
                query_learning: 0.0,
                type_prior: 0.10,
                popularity_prior: 0.0,
                vendor_penalty: 0.0,
                sensitivity_min: 0.40,
            },
        }];
        let prepended = prepend_url_actions(ranked.clone(), "github.com", &profiles);
        assert_eq!(prepended.len(), 3);
        assert_eq!(prepended[0].item.id, URL_OPEN_ID);
        assert_eq!(prepended[1].item.id, "url-open-in-work");
        assert_eq!(prepended[2].title(), "Arc");
        let unchanged = prepend_url_actions(ranked, "arc", &profiles);
        assert_eq!(unchanged.len(), 1);
        assert_eq!(unchanged[0].title(), "Arc");
    }

    #[test]
    fn open_url_is_dry_run_only_in_lab() {
        let _guard = crate::SEARCH_LAB_SWITCH.lock().expect("lab switch mutex");
        zug_platform::set_lab_mode(true);
        assert!(zug_platform::dry_run_enabled());
        zug_platform::log().clear();
        open_url("https://github.com/").expect("dry-run open");
        let detected = detect_url("github.com").unwrap();
        let profile = BrowserProfile::new("Work", "--profile-directory=Work");
        open_url_in_profile(&detected, &profile).expect("dry-run profile open");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(
            entries[0],
            zug_platform::SideEffect::new(
                "ShellExecuteExW",
                "url=\"https://github.com/\"".to_owned()
            )
        );
        assert!(entries[1].api == "ShellExecuteExW");
        assert!(entries[1].detail.contains("url=\"https://github.com/\""));
        assert!(entries[1].detail.contains("Work"));
        zug_platform::log().clear();
        assert!(open_url("").is_err());
        zug_platform::set_lab_mode(false);
    }
}
