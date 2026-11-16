//! Favicon fetching for quicklinks (QL-01).
//!
//! The cache is process-local and keyed by URL origin
//! (`https://example.test`), so every quicklink on one host shares a
//! fetch. All HTTP goes through the [`HttpFetcher`] seam:
//!
//! * [`FakeFetcher`] answers from an in-memory map and records every
//!   request — the only fetcher the unit tests and lab runs use.
//! * [`ReqwestFetcher`] is the production fetcher (blocking `reqwest`,
//!   rustls, 5 s timeout, 512 KiB cap). It checks
//!   `zug_platform::dry_run_enabled()` before issuing any request and
//!   returns [`LinksError::NetworkGated`] instead, so lab runs and tests
//!   never touch the live network even if a production fetcher is wired.
//!
//! Cache eviction is insertion-ordered: when the cache is full the oldest
//! entry is dropped, bounding memory without an LRU dependency.

use crate::error::LinksError;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

/// Largest favicon body the production fetcher accepts (512 KiB).
pub const MAX_ICON_BYTES: usize = 512 * 1024;

/// Default favicon cache entries (cert: 256 hosts fits easily).
pub const DEFAULT_CACHE_ENTRIES: usize = 256;

/// One fetched favicon payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedIcon {
    /// The raw icon bytes (usually PNG/ICO/SVG).
    pub bytes: Vec<u8>,
    /// The `Content-Type` the server returned (may be empty when unknown).
    pub content_type: String,
}

/// Injectable HTTP seam for favicon bytes.
pub trait HttpFetcher {
    /// Fetches `url`; implementations must honour their dry-run gate.
    fn fetch(&self, url: &str) -> Result<FetchedIcon, LinksError>;
}

/// In-memory fetcher for tests and lab runs: answers from the map it was
/// given (missing keys are [`LinksError::Favicon`] "not found") and
/// records every requested URL, so tests prove no other fetch happened.
#[derive(Debug, Default)]
pub struct FakeFetcher {
    responses: HashMap<String, FetchedIcon>,
    /// Every URL passed to `fetch`, in order.
    pub calls: Mutex<Vec<String>>,
}

/// Proof the host never went to the network for the gated fetch.
#[derive(Debug)]
pub struct GateProbe {
    /// Number of times the dry-run gate fired.
    pub gated: Mutex<u32>,
}

impl FakeFetcher {
    /// A fake fetcher seeded with `responses` (URL → icon).
    #[must_use]
    pub fn new(responses: HashMap<String, FetchedIcon>) -> Self {
        Self {
            responses,
            calls: Mutex::new(Vec::new()),
        }
    }

    /// Every URL passed to `fetch`, in order.
    pub fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .expect("fake fetcher mutex poisoned")
            .clone()
    }
}

impl HttpFetcher for FakeFetcher {
    fn fetch(&self, url: &str) -> Result<FetchedIcon, LinksError> {
        self.calls
            .lock()
            .expect("fake fetcher mutex poisoned")
            .push(url.to_owned());
        self.responses
            .get(url)
            .cloned()
            .ok_or_else(|| LinksError::Favicon(format!("no fake icon for {url:?}")))
    }
}

/// The production blocking-reqwest fetcher.
#[derive(Debug)]
pub struct ReqwestFetcher {
    client: reqwest::blocking::Client,
    gate: GateProbe,
}

impl ReqwestFetcher {
    /// Builds the client (5 s timeout). Never performs a request.
    pub fn new() -> Result<Self, LinksError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|err| LinksError::Favicon(format!("cannot build HTTP client: {err}")))?;
        Ok(Self {
            client,
            gate: GateProbe {
                gated: Mutex::new(0),
            },
        })
    }

    /// How many fetches the dry-run gate has refused so far.
    pub fn gated_count(&self) -> u32 {
        *self.gate.gated.lock().expect("gate mutex poisoned")
    }
}

impl HttpFetcher for ReqwestFetcher {
    fn fetch(&self, url: &str) -> Result<FetchedIcon, LinksError> {
        if zug_platform::dry_run_enabled() {
            *self.gate.gated.lock().expect("gate mutex poisoned") += 1;
            return Err(LinksError::NetworkGated(format!(
                "favicon fetch for {url:?} skipped"
            )));
        }
        let response = self
            .client
            .get(url)
            .send()
            .map_err(|err| LinksError::Favicon(format!("GET {url:?}: {err}")))?;
        if !response.status().is_success() {
            return Err(LinksError::Favicon(format!(
                "GET {url:?} returned {}",
                response.status()
            )));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes: Vec<u8> = response
            .bytes()
            .map_err(|err| LinksError::Favicon(format!("read {url:?}: {err}")))?
            .into();
        if bytes.len() > MAX_ICON_BYTES {
            return Err(LinksError::Favicon(format!(
                "icon at {url:?} exceeds {MAX_ICON_BYTES} bytes"
            )));
        }
        Ok(FetchedIcon {
            bytes,
            content_type,
        })
    }
}

/// A size-bounded favicon cache keyed by origin; oldest entries evict first.
#[derive(Debug)]
pub struct FaviconCache {
    max_entries: usize,
    entries: HashMap<String, FetchedIcon>,
    order: VecDeque<String>,
}

impl FaviconCache {
    /// An empty cache holding at most `max_entries` origins.
    #[must_use]
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// The cached icon for `origin`, if any.
    #[must_use]
    pub fn get(&self, origin: &str) -> Option<&FetchedIcon> {
        self.entries.get(origin)
    }

    /// Stores `icon` under `origin`, evicting the oldest if full.
    pub fn put(&mut self, origin: String, icon: FetchedIcon) {
        if !self.entries.contains_key(&origin) {
            self.order.push_back(origin.clone());
            while self.order.len() > self.max_entries {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    break;
                }
            }
        }
        self.entries.insert(origin, icon);
    }

    /// How many origins are cached.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Default for FaviconCache {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CACHE_ENTRIES)
    }
}

/// The favicon URL for a page URL, e.g.
/// `https://example.test/a/b?x=1` → `https://example.test/favicon.ico`.
pub fn favicon_url_for(page_url: &str) -> Result<String, LinksError> {
    let parsed = url::Url::parse(page_url)?;
    let origin = parsed.origin();
    let mut icon_url = origin.ascii_serialization();
    if !icon_url.ends_with('/') {
        icon_url.push('/');
    }
    icon_url.push_str("favicon.ico");
    Ok(icon_url)
}

/// The cache key (origin) for a page URL.
pub fn origin_for(page_url: &str) -> Result<String, LinksError> {
    let parsed = url::Url::parse(page_url)?;
    Ok(parsed.origin().ascii_serialization())
}

/// Fetches the favicon for `page_url` through `fetcher`, caching by origin.
///
/// A cache hit returns without calling `fetcher` at all; only misses
/// fetch. Failures are not cached, so a transient error retries next time.
pub fn fetch_favicon(
    page_url: &str,
    cache: &mut FaviconCache,
    fetcher: &dyn HttpFetcher,
) -> Result<FetchedIcon, LinksError> {
    let origin = origin_for(page_url)?;
    if let Some(cached) = cache.get(&origin) {
        return Ok(cached.clone());
    }
    let icon_url = favicon_url_for(page_url)?;
    let icon = fetcher.fetch(&icon_url)?;
    cache.put(origin, icon.clone());
    Ok(icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon() -> FetchedIcon {
        FetchedIcon {
            bytes: b"fake-icon".to_vec(),
            content_type: "image/x-icon".to_owned(),
        }
    }

    fn fetcher_with_icon() -> FakeFetcher {
        let mut responses = HashMap::new();
        responses.insert("https://example.test/favicon.ico".to_owned(), icon());
        FakeFetcher::new(responses)
    }

    #[test]
    fn favicon_url_is_origin_plus_favicon_ico() {
        assert_eq!(
            favicon_url_for("https://example.test/a/b?x=1#frag").unwrap(),
            "https://example.test/favicon.ico"
        );
        assert_eq!(
            favicon_url_for("https://example.test").unwrap(),
            "https://example.test/favicon.ico"
        );
        assert!(favicon_url_for("not a url").is_err());
    }

    #[test]
    fn fake_fetch_serves_and_caches_by_origin() {
        let fetcher = fetcher_with_icon();
        let mut cache = FaviconCache::default();
        let first = fetch_favicon("https://example.test/a", &mut cache, &fetcher).unwrap();
        let second = fetch_favicon("https://example.test/b?x=1", &mut cache, &fetcher).unwrap();
        assert_eq!(first, icon());
        assert_eq!(second, icon());
        assert_eq!(
            fetcher.calls(),
            vec!["https://example.test/favicon.ico"],
            "one fetch serves the whole origin"
        );
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn missing_icons_are_not_cached_and_unknown_hosts_error() {
        let fetcher = FakeFetcher::new(HashMap::new());
        let mut cache = FaviconCache::default();
        assert!(fetch_favicon("https://example.test/a", &mut cache, &fetcher).is_err());
        assert!(cache.is_empty(), "failures are not cached");
        assert_eq!(
            fetcher.calls(),
            vec!["https://example.test/favicon.ico"],
            "the miss still attempted exactly one fetch"
        );
    }

    #[test]
    fn cache_evicts_oldest_first_when_full() {
        let mut cache = FaviconCache::with_capacity(2);
        cache.put("https://a.test".to_owned(), icon());
        cache.put("https://b.test".to_owned(), icon());
        assert_eq!(cache.len(), 2);
        cache.put("https://c.test".to_owned(), icon());
        assert_eq!(cache.len(), 2);
        assert!(cache.get("https://a.test").is_none(), "oldest evicted");
        assert!(cache.get("https://b.test").is_some());
        assert!(cache.get("https://c.test").is_some());
        // Re-putting an existing origin does not evict.
        cache.put("https://c.test".to_owned(), icon());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn reqwest_fetcher_is_dry_run_gated_and_never_fetches_in_lab() {
        // Platform dry-run state is process-wide; serialize.
        let _guard = crate::launch::PLATFORM_TEST_LOCK
            .lock()
            .expect("lock poisoned");
        let prior_lab = zug_platform::lab_mode();
        let prior_env = std::env::var_os("ZUG_LAB").is_some();
        zug_platform::set_lab_mode(true);

        let fetcher = ReqwestFetcher::new().expect("client builds offline");
        let err = fetcher
            .fetch("https://example.test/favicon.ico")
            .unwrap_err();
        assert!(
            matches!(err, LinksError::NetworkGated(_)),
            "gated fetch: {err:?}"
        );
        assert_eq!(fetcher.gated_count(), 1);

        zug_platform::set_lab_mode(prior_lab && !prior_env);
    }
}
