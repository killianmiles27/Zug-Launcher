//! Update state, transport boundary, the Velopack adapter and the Kotoba-style
//! GitHub Releases self-updater.
//!
//! The pure core ([`UpdateManager`]) is what lab scenarios and unit tests
//! reason about: it walks Idle → Checking → Available → Downloading →
//! ReadyToRestart (banner "Restart to update"), UpToDate or Error, and it
//! never performs network I/O itself — it delegates to an
//! [`UpdateTransport`]. The Velopack adapter ([`VelopackTransport`]) is that
//! transport for production: velopack 1.2 over a GitHub Releases source,
//! gated on channel, manifest SHA-256 / signature policy and the
//! crash-at-start [`RollbackGuard`]. Every real velopack call sits behind
//! [`zug_platform::skip_if_dry_run`], so lab mode (always dry-run) records
//! the intended calls and performs zero live network or restart work.
//!
//! [`check_github_release`] / [`download_and_launch_update`] are the second,
//! dependency-free path (the pattern Kotoba's updater uses): one GET of
//! `releases/latest`, strict version + URL + asset validation, then a hidden
//! PowerShell helper that swaps `zug.exe` in place and relaunches it once this
//! process has exited. Both entry points are dry-run gated the same way.

use std::path::{Path, PathBuf};

/// Update channel: the velopack channel name the feed is queried on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

impl UpdateChannel {
    /// Velopack channel name for this channel.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    /// Parses a channel name (`stable` / `beta`, case-insensitive).
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            _ => None,
        }
    }

    /// Whether this channel subscribes to pre-releases on the source.
    pub fn includes_prereleases(&self) -> bool {
        matches!(self, Self::Beta)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Available,
    Downloading,
    ReadyToRestart,
    UpToDate,
    Error(String),
}

pub trait UpdateTransport {
    fn check(&mut self, channel: UpdateChannel) -> Result<bool, String>;
    fn download(&mut self) -> Result<(), String>;
    fn apply_and_restart(&mut self) -> Result<(), String>;
}

#[derive(Default)]
pub struct UpdateManager {
    pub channel: UpdateChannel,
    pub state: UpdateState,
}

impl UpdateManager {
    pub fn check(&mut self, transport: &mut impl UpdateTransport) {
        self.state = UpdateState::Checking;
        self.state = match transport.check(self.channel) {
            Ok(true) => UpdateState::Available,
            Ok(false) => UpdateState::UpToDate,
            Err(error) => UpdateState::Error(error),
        };
    }
    pub fn download(&mut self, transport: &mut impl UpdateTransport) {
        if self.state != UpdateState::Available {
            return;
        }
        self.state = UpdateState::Downloading;
        self.state = match transport.download() {
            Ok(()) => UpdateState::ReadyToRestart,
            Err(error) => UpdateState::Error(error),
        };
    }
    pub fn banner(&self) -> Option<&'static str> {
        (self.state == UpdateState::ReadyToRestart).then_some("Restart to update")
    }
}

/// Evidence about a release manifest checked against [`UpdatePolicy`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestEvidence {
    /// SHA-256 of the update package / manifest, hex (from the velopack asset feed).
    pub sha256: Option<String>,
    /// Detached signature payload (e.g. Base64/hex Ed25519 signature over `sha256`).
    pub signature: Option<String>,
}

/// Cryptographic / external signature verifier callback.
pub type SignatureVerifier =
    std::sync::Arc<dyn Fn(&ManifestEvidence) -> Result<(), String> + Send + Sync>;

/// Release verification policy on top of Velopack's built-in asset checksums.
///
/// When `require_signature` is set, an explicit `signature_verifier` MUST be
/// configured and validate `ManifestEvidence::signature` against a trusted
/// public key (never self-compared against `sha256`). Fails closed otherwise.
#[derive(Clone, Default)]
pub struct UpdatePolicy {
    /// Reject releases without a valid cryptographic signature.
    pub require_signature: bool,
    /// Pinned SHA-256 the manifest must equal when set.
    pub expected_sha256: Option<String>,
    /// Verifier validating `evidence.signature` with the trusted release key.
    pub signature_verifier: Option<SignatureVerifier>,
}

impl std::fmt::Debug for UpdatePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdatePolicy")
            .field("require_signature", &self.require_signature)
            .field("expected_sha256", &self.expected_sha256)
            .field("has_verifier", &self.signature_verifier.is_some())
            .finish()
    }
}

impl UpdatePolicy {
    /// Whether a hex string is a valid SHA-256 (64 hex chars).
    pub fn is_valid_sha256_hex(value: &str) -> bool {
        value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit())
    }

    /// Verifies the manifest evidence against this policy (fails closed when enabled).
    pub fn verify_signature(&self, evidence: &ManifestEvidence) -> Result<(), String> {
        let required = self.require_signature || self.expected_sha256.is_some();
        if !required {
            return Ok(());
        }
        let sha256 = evidence.sha256.as_deref().unwrap_or("");
        if !Self::is_valid_sha256_hex(sha256) {
            return Err("missing or invalid manifest SHA-256".to_owned());
        }
        if let Some(expected) = self.expected_sha256.as_deref() {
            if !sha256.eq_ignore_ascii_case(expected) {
                return Err("manifest SHA-256 does not match the pinned hash".to_owned());
            }
        }
        if self.require_signature {
            let signature = evidence.signature.as_deref().unwrap_or("");
            if signature.is_empty() {
                return Err("missing release signature".to_owned());
            }
            let verifier = self.signature_verifier.as_ref().ok_or_else(|| {
                "signature verification required but no release signature verifier configured"
                    .to_owned()
            })?;
            verifier(evidence)?;
        }
        Ok(())
    }
}

/// Crash-at-start rollback guard.
///
/// On startup the guard writes a "starting" marker; once the app is healthy
/// it replaces the marker with "healthy". If the next start finds a
/// "starting" marker, the previous start crashed before becoming healthy
/// (for example immediately after an update unpacked a bad build), so the
/// caller should roll back. File writes go through
/// [`zug_platform::skip_if_dry_run`] (`marker`, `delete`, `read`), so in
/// lab / dry-run the guard records its intent and never touches the real
/// marker file.
#[derive(Clone, Debug)]
pub struct RollbackGuard {
    marker_path: PathBuf,
}

impl RollbackGuard {
    /// The default marker location: `<config-dir>/update/crash-at-start.marker`.
    /// Lab instances resolve the isolated lab config dir through
    /// [`zug_config::ConfigPaths::from_env`], so lab markers never collide
    /// with the real install's.
    pub fn with_default_path() -> Self {
        let dir = zug_config::ConfigPaths::from_env().dir.join("update");
        Self::new(dir.join("crash-at-start.marker"))
    }

    pub fn new(marker_path: PathBuf) -> Self {
        Self { marker_path }
    }

    pub fn marker_path(&self) -> &Path {
        &self.marker_path
    }

    /// Starts one launch: returns `Ok(true)` when the previous launch looks
    /// like a crash-at-start, then atomically writes a fresh `"starting"` marker.
    pub fn begin_startup_checked(&self) -> Result<bool, String> {
        let crashed = self.detect_crash_on_disk_checked()?;
        if zug_platform::skip_if_dry_run(
            "write",
            format!("RollbackGuard marker={:?} mode=starting", self.marker_path),
        ) {
            return Ok(false);
        }
        self.write_marker_on_disk("starting")?;
        Ok(crashed)
    }

    /// Starts one launch: returns `true` when the previous launch looks
    /// like a crash-at-start (a stale "starting" marker) and a rollback is
    /// warranted, then writes a fresh "starting" marker.
    pub fn begin_startup(&self) -> bool {
        match self.begin_startup_checked() {
            Ok(crashed) => crashed,
            Err(err) => {
                eprintln!("zug: rollback guard startup check failed: {err}");
                false
            }
        }
    }

    /// Marks the launch healthy (atomically replaces the marker with `"healthy"`).
    pub fn mark_healthy(&self) {
        if zug_platform::skip_if_dry_run(
            "write",
            format!("RollbackGuard marker={:?} mode=healthy", self.marker_path),
        ) {
            return;
        }
        if let Err(err) = self.write_marker_on_disk("healthy") {
            eprintln!("zug: rollback guard mark_healthy failed: {err}");
        }
    }

    /// Whether the marker says the previous start crashed at start.
    pub fn detect_crash_at_start(&self) -> bool {
        self.detect_crash_on_disk_checked().unwrap_or(false)
    }

    fn detect_crash_on_disk_checked(&self) -> Result<bool, String> {
        if zug_platform::skip_if_dry_run(
            "read",
            format!(
                "RollbackGuard marker={:?} mode=crash-at-start-check",
                self.marker_path
            ),
        ) {
            return Ok(false);
        }
        self.detect_crash_on_disk()
    }

    fn detect_crash_on_disk(&self) -> Result<bool, String> {
        match std::fs::read_to_string(&self.marker_path) {
            Ok(contents) => Ok(contents.trim() == "starting"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(format!("read marker {:?}: {err}", self.marker_path)),
        }
    }

    fn write_marker_on_disk(&self, mode: &str) -> Result<(), String> {
        if let Some(parent) = self.marker_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("create marker dir {:?}: {err}", parent))?;
        }
        let tmp = self.marker_path.with_extension("marker.tmp");
        std::fs::write(&tmp, mode).map_err(|err| format!("write marker {:?}: {err}", tmp))?;
        std::fs::rename(&tmp, &self.marker_path)
            .map_err(|err| format!("rename marker {:?}: {err}", self.marker_path))?;
        Ok(())
    }
}

/// Velopack-backed [`UpdateTransport`] (velopack 1.2).
///
/// Construction is pure (no I/O, no network): the velopack
/// [`velopack::UpdateManager`] is created lazily on the first non-dry-run
/// `check`. Each stage is behind `skip_if_dry_run`:
/// * `check` records `velopack check` and reports "no update" in dry-run —
///   zero live network in lab/tests;
/// * `download` records `velopack download` and succeeds without downloading;
/// * `apply_and_restart` records `velopack apply` with the
///   "Restart to update" intent and returns without restarting the process.
#[derive(Clone)]
pub struct VelopackTransport {
    repo_url: String,
    policy: UpdatePolicy,
    dry_run_only: bool,
    pending: Option<velopack::UpdateInfo>,
    manager: Option<velopack::UpdateManager>,
}

// `velopack::UpdateManager` is only `Clone`, so Debug is manual and only
// reports the transport's own (non-sendable) state.
impl std::fmt::Debug for VelopackTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VelopackTransport")
            .field("repo_url", &self.repo_url)
            .field("policy", &self.policy)
            .field("dry_run_only", &self.dry_run_only)
            .field("has_pending", &self.has_pending())
            .field("has_manager", &self.manager.is_some())
            .finish()
    }
}

impl VelopackTransport {
    pub fn new(repo_url: impl Into<String>, policy: UpdatePolicy) -> Self {
        Self {
            repo_url: repo_url.into(),
            policy,
            dry_run_only: false,
            pending: None,
            manager: None,
        }
    }

    /// A transport that never touches the network or downloads/restarts even
    /// if global dry-run is off. Useful for lab and tests where the real
    /// velopack manager cannot be constructed.
    pub fn dry_run() -> Self {
        Self {
            repo_url: "https://example.invalid/zug".to_owned(),
            policy: UpdatePolicy::default(),
            dry_run_only: true,
            pending: None,
            manager: None,
        }
    }

    pub fn repo_url(&self) -> &str {
        &self.repo_url
    }

    pub fn policy(&self) -> &UpdatePolicy {
        &self.policy
    }

    /// Whether an update is staged and waiting to be applied.
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Builds the velopack manager for `channel` (non-dry-run only).
    fn build_manager(&self, channel: UpdateChannel) -> Result<velopack::UpdateManager, String> {
        let url = self.repo_url.trim();
        if url.is_empty() || !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(format!("invalid update source URL: {url:?}"));
        }
        let source =
            velopack::sources::GithubSource::new(url, None, channel.includes_prereleases());
        let options = velopack::UpdateOptions {
            ExplicitChannel: Some(channel.as_str().to_owned()),
            ..Default::default()
        };
        velopack::UpdateManager::new(source, Some(options), None)
            .map_err(|err| format!("velopack manager: {err}"))
    }
}

impl UpdateTransport for VelopackTransport {
    fn check(&mut self, channel: UpdateChannel) -> Result<bool, String> {
        // Clear any previously staged update so a failing or up-to-date check
        // can never reuse stale state.
        self.pending = None;
        self.manager = None;
        if zug_platform::skip_if_dry_run(
            "velopack check",
            format!(
                "source={:?} channel={} (no live network in dry-run)",
                self.repo_url,
                channel.as_str()
            ),
        ) || self.dry_run_only
        {
            return Ok(false);
        }
        let manager = self.build_manager(channel)?;
        match manager
            .check_for_updates()
            .map_err(|err| format!("velopack check: {err}"))?
        {
            velopack::UpdateCheck::UpdateAvailable(info) => {
                let asset = info.TargetFullRelease.clone();
                let evidence = ManifestEvidence {
                    sha256: (!asset.SHA256.is_empty()).then_some(asset.SHA256.clone()),
                    signature: None,
                };
                self.policy.verify_signature(&evidence)?;
                self.pending = Some(*info);
                self.manager = Some(manager);
                Ok(true)
            }
            velopack::UpdateCheck::NoUpdateAvailable | velopack::UpdateCheck::RemoteIsEmpty => {
                Ok(false)
            }
        }
    }

    fn download(&mut self) -> Result<(), String> {
        if zug_platform::skip_if_dry_run(
            "velopack download",
            format!("source={:?} (no live download in dry-run)", self.repo_url),
        ) || self.dry_run_only
        {
            return Ok(());
        }
        let (manager, pending) = match (&self.manager, &self.pending) {
            (Some(manager), Some(pending)) => (manager.clone(), pending.clone()),
            _ => return Err("no update staged for download".to_owned()),
        };
        manager
            .download_updates(&pending, None)
            .map_err(|err| format!("velopack download: {err}"))
    }

    fn apply_and_restart(&mut self) -> Result<(), String> {
        if zug_platform::skip_if_dry_run(
            "velopack apply",
            "Restart to update (no live restart in dry-run)".to_owned(),
        ) || self.dry_run_only
        {
            return Ok(());
        }
        let (manager, pending) = match (&self.manager, &self.pending) {
            (Some(manager), Some(pending)) => (manager.clone(), pending.clone()),
            _ => return Err("no update staged for apply".to_owned()),
        };
        manager
            .apply_updates_and_restart(&pending)
            .map_err(|err| format!("velopack apply: {err}"))
    }
}

// ---------------------------------------------------------------------------
// Kotoba-style GitHub Releases self-updater
// ---------------------------------------------------------------------------
//
// Second update path, next to the velopack transport above: query the public
// `releases/latest` document, validate everything the release claims (stable
// semver tag, allow-listed https asset URL, plain asset file name), then — on
// the next `Check for Updates` press — download the asset into
// `%TEMP%\zug-updates` and spawn a hidden PowerShell helper that waits for
// this process to exit, swaps `zug.exe` in place and relaunches it.
//
// No dependency is added for this: the manifest GET and the asset download go
// through the `curl` binary Windows 10 1803+ / Windows 11 ships in System32
// (`--proto =https` pins TLS, `CREATE_NO_WINDOW` keeps it invisible), and the
// manifest is read by the small JSON reader below (`serde_json` is only a
// dev-dependency and velopack's HTTP helpers are behind an unenabled feature).
// Both live calls sit behind [`zug_platform::skip_if_dry_run`], so lab and
// tests never touch the network and never write into `%TEMP%`.

/// GitHub repository (`owner/name`) the in-app updater queries.
pub const GITHUB_REPO: &str = "killianmiles27/Zug-Launcher";

/// Overrides [`GITHUB_REPO`] (forks, and the unit tests).
pub const GITHUB_REPO_ENV: &str = "ZUG_UPDATE_REPO";

/// Hosts a release asset may be served from: `browser_download_url` points at
/// `github.com`, which redirects to one of the GitHub CDN hosts.
const UPDATE_DOWNLOAD_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// Subdirectory of `%TEMP%` the downloaded asset lands in.
const UPDATE_TEMP_DIR: &str = "zug-updates";

/// Milliseconds the swap helper waits for `zug.exe` to release its image
/// before it replaces the binary.
#[cfg(any(windows, test))]
const UPDATE_EXIT_GRACE_MS: u64 = 900;

/// Timeout for the `releases/latest` request.
const UPDATE_MANIFEST_TIMEOUT_SECS: u64 = 20;

/// Longest asset download Zug will wait for.
const UPDATE_ASSET_TIMEOUT_SECS: u64 = 600;

/// What the GitHub Releases API says about the newest Zug release.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GithubUpdateInfo {
    /// Version of the running binary (`CARGO_PKG_VERSION`).
    pub current_version: String,
    /// Tag of the newest published release (`v1.2.3`).
    pub latest_version: String,
    /// Whether `latest_version` is a newer stable version than `current_version`.
    pub update_available: bool,
    /// Release body, shown in the Settings → About update row.
    pub release_notes: String,
    /// `html_url` of the release.
    pub release_url: String,
    /// Allow-listed download URL of the selected Windows asset.
    pub download_url: Option<String>,
    /// File name of the selected Windows asset.
    pub asset_name: Option<String>,
    /// RFC-3339 publish timestamp, when the release has one.
    pub published_at: Option<String>,
}

impl GithubUpdateInfo {
    /// The "nothing to install" answer a dry-run check returns: current
    /// version only, no download URL, no network.
    pub fn dry_run_current() -> Self {
        let version = env!("CARGO_PKG_VERSION");
        Self {
            current_version: version.to_owned(),
            latest_version: version.to_owned(),
            update_available: false,
            ..Self::default()
        }
    }
}

/// One release asset, as the manifest describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GithubAsset {
    pub name: String,
    pub download_url: String,
}

/// The three Windows payloads the self-updater can install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsAssetKind {
    /// `Zug-Setup-<version>.exe` — silent NSIS/Inno install (`/S`).
    Installer,
    /// `Zug-<version>-win64-portable.zip` — extract `zug.exe` over the current binary.
    PortableZip,
    /// A bare `zug.exe` — copy over the current binary.
    RawExe,
}

impl WindowsAssetKind {
    /// Classifies a release asset name; `None` when it is not a Windows
    /// payload Zug knows how to install.
    pub fn of(name: &str) -> Option<Self> {
        let lower = name.trim().to_ascii_lowercase();
        if lower.ends_with(".exe") && lower.contains("setup") {
            return Some(Self::Installer);
        }
        if lower.ends_with(".zip") {
            return Some(Self::PortableZip);
        }
        if lower == "zug.exe" {
            return Some(Self::RawExe);
        }
        None
    }
}

/// Parses `v1.2.3` / `1.2.3` (build metadata dropped).
///
/// Pre-releases (`1.2.3-beta.1`) and partial versions (`1.2`) return `None`,
/// so a pre-release can never be offered as a stable update.
pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let (version, _build) = v.split_once('+').unwrap_or((v, ""));
    if version.contains('-') {
        return None;
    }
    let mut parts = version.split('.');
    let parsed = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    if parts.next().is_some() {
        return None;
    }
    Some(parsed)
}

/// Whether `candidate` is a strictly newer stable version than `current`.
pub fn is_newer_stable(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(current), Some(candidate)) => candidate > current,
        _ => false,
    }
}

/// Whether `raw` is a release-asset URL Zug is willing to download.
///
/// https only, no userinfo (`user@host`), no port and no IPv6 literal, host
/// exactly one of `UPDATE_DOWNLOAD_HOSTS`, and no whitespace, control or
/// backslash characters (the URL is never passed through a shell).
pub fn valid_download_url(raw: &str) -> bool {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 2048 {
        return false;
    }
    if raw
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\')
    {
        return false;
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    // `user@host` (userinfo), `host:8443` (port) and `[::1]` all fail here.
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return false;
    }
    if !path.is_empty() && !path.starts_with('/') {
        return false;
    }
    UPDATE_DOWNLOAD_HOSTS
        .iter()
        .any(|host| authority.eq_ignore_ascii_case(host))
}

/// Whether `name` is a plain release-asset file name.
///
/// Rejects anything that could become a path (`/`, `\`, `..`), a flag
/// (leading `-`) or shell syntax; only ASCII alphanumerics, `.`, `-`, `_` and
/// spaces are allowed.
pub fn valid_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b' '))
}

/// Picks the Windows asset to install, preferring an installer `.exe`
/// (`Zug-Setup*.exe`), then the portable `.zip`, then a bare `zug.exe`.
pub fn select_windows_asset(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    [
        WindowsAssetKind::Installer,
        WindowsAssetKind::PortableZip,
        WindowsAssetKind::RawExe,
    ]
    .into_iter()
    .find_map(|wanted| {
        assets
            .iter()
            .find(|asset| WindowsAssetKind::of(&asset.name) == Some(wanted))
    })
}

/// Validated `owner/name` of the repository to query.
fn update_repo() -> Result<String, String> {
    fn valid_part(part: &str) -> bool {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    }

    let repo = std::env::var(GITHUB_REPO_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| GITHUB_REPO.to_owned());
    let mut parts = repo.split('/');
    let valid = matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(owner), Some(name), None) if valid_part(owner) && valid_part(name)
    );
    if !valid {
        return Err(format!(
            "invalid update repository {repo:?} (expected owner/name)"
        ));
    }
    Ok(repo)
}

/// A `curl` invocation that never shows a console window and refuses any
/// non-TLS hop (a redirect cannot downgrade the download to plain http).
fn curl_command(timeout_secs: u64) -> std::process::Command {
    let mut command = std::process::Command::new("curl");
    command
        .arg("--silent")
        .arg("--show-error")
        .arg("--fail")
        .arg("--location")
        .arg("--max-redirs")
        .arg("10")
        .arg("--proto")
        .arg("=https")
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("--user-agent")
        .arg("Zug-Updater/1.0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The operator-facing reason a `curl` call failed (never echoes the body).
fn curl_failure(what: &str, url: &str, output: &std::process::Output, timeout_secs: u64) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .unwrap_or("no diagnostic output");
    match output.status.code() {
        Some(6) => format!("{what} {url} failed: the host could not be resolved"),
        Some(22) => format!("{what} {url} failed: HTTP error status (no release published yet?)"),
        Some(28) => format!("{what} {url} failed: timed out after {timeout_secs}s"),
        Some(code) => format!("{what} {url} failed (curl exit {code}): {detail}"),
        None => format!("{what} {url} failed: curl was terminated"),
    }
}

/// GETs `url` and returns the body as UTF-8 text (non-dry-run only).
fn http_get_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    let output = curl_command(timeout_secs)
        .arg("--header")
        .arg("Accept: application/vnd.github+json")
        .arg(url)
        .output()
        .map_err(|err| format!("GET {url} failed: curl is unavailable ({err})"))?;
    if !output.status.success() {
        return Err(curl_failure("GET", url, &output, timeout_secs));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| format!("GET {url} returned a body that is not UTF-8"))
}

/// Streams `url` into `dest` (non-dry-run only).
fn http_download_file(url: &str, dest: &Path, timeout_secs: u64) -> Result<(), String> {
    let output = curl_command(timeout_secs)
        .arg("--output")
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|err| format!("download {url} failed: curl is unavailable ({err})"))?;
    if !output.status.success() {
        return Err(curl_failure("download", url, &output, timeout_secs));
    }
    let size = std::fs::metadata(dest)
        .map_err(|err| format!("downloaded asset {:?} is missing: {err}", dest))?
        .len();
    if size == 0 {
        return Err(format!("downloaded asset {:?} is empty", dest));
    }
    Ok(())
}

/// Reads `https://api.github.com/repos/{repo}/releases/latest`.
///
/// Strictly dry-run gated: in lab/tests the `HttpGet` intent is recorded and
/// [`GithubUpdateInfo::dry_run_current`] (no update) is returned, so no request
/// is sent. A draft, a pre-release or a tag that is not stable semver is an
/// error, never an offered update.
pub fn check_github_release() -> Result<GithubUpdateInfo, String> {
    let repo = update_repo()?;
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    if zug_platform::skip_if_dry_run(
        "HttpGet",
        format!("url={api_url} (GitHub latest release, dry-run: no request sent)"),
    ) {
        return Ok(GithubUpdateInfo::dry_run_current());
    }
    let body = http_get_text(&api_url, UPDATE_MANIFEST_TIMEOUT_SECS)
        .map_err(|err| format!("GitHub latest release request failed: {err}"))?;
    parse_release(&body, env!("CARGO_PKG_VERSION"))
}

/// Turns a `releases/latest` document into [`GithubUpdateInfo`].
fn parse_release(body: &str, current_version: &str) -> Result<GithubUpdateInfo, String> {
    let release = parse_json(body)?;
    if release.bool_or_false("draft") {
        return Err("the latest release is still a draft".to_owned());
    }
    if release.bool_or_false("prerelease") {
        return Err("the latest release is a pre-release".to_owned());
    }
    let tag = release
        .get("tag_name")
        .and_then(Json::as_str)
        .ok_or_else(|| "the latest release has no tag".to_owned())?;
    if parse_semver(tag).is_none() {
        return Err(format!(
            "release tag {tag:?} is not a stable semantic version"
        ));
    }
    // Only assets that pass both checks are candidates: a release can never
    // hand the updater a path or a non-GitHub URL to download.
    let assets: Vec<GithubAsset> = release
        .get("assets")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|asset| {
            let name = asset.get("name").and_then(Json::as_str)?;
            let url = asset.get("browser_download_url").and_then(Json::as_str)?;
            (valid_asset_name(name) && valid_download_url(url)).then(|| GithubAsset {
                name: name.to_owned(),
                download_url: url.to_owned(),
            })
        })
        .collect();
    let selected = select_windows_asset(&assets);
    let release_url = release.str_or_empty("html_url");
    Ok(GithubUpdateInfo {
        current_version: current_version.to_owned(),
        latest_version: tag.to_owned(),
        update_available: is_newer_stable(current_version, tag),
        release_notes: release.str_or_empty("body"),
        release_url: if valid_download_url(&release_url) {
            release_url
        } else {
            String::new()
        },
        download_url: selected.map(|asset| asset.download_url.clone()),
        asset_name: selected.map(|asset| asset.name.clone()),
        published_at: release
            .get("published_at")
            .and_then(Json::as_str)
            .map(str::to_owned),
    })
}

/// Downloads the release asset and launches the swap helper that replaces
/// `zug.exe` once this process has exited.
///
/// The helper is a hidden PowerShell script: it waits
/// [`UPDATE_EXIT_GRACE_MS`] for `zug.exe` to release its image, then runs an
/// installer silently (`/S`), extracts the `zug.exe` inside a portable `.zip`
/// over the current binary, or copies a bare `zug.exe` over it — and finally
/// relaunches the current executable. Returns the downloaded path.
///
/// Strictly dry-run gated: lab/tests record the `HttpDownload` intent and touch
/// neither the network nor `%TEMP%`. The URL and the asset name are re-validated
/// here, so a caller cannot reach the helper with anything the release did not
/// already prove safe.
pub fn download_and_launch_update(info: &GithubUpdateInfo) -> Result<String, String> {
    let download_url = info.download_url.as_deref().unwrap_or_default();
    let asset_name = info.asset_name.as_deref().unwrap_or_default();
    if !valid_download_url(download_url) {
        return Err("invalid update download URL".to_owned());
    }
    if !valid_asset_name(asset_name) {
        return Err("invalid update asset name".to_owned());
    }
    if WindowsAssetKind::of(asset_name).is_none() {
        return Err(format!(
            "update asset {asset_name:?} is not a Windows package"
        ));
    }
    let dir = std::env::temp_dir().join(UPDATE_TEMP_DIR);
    let path = dir.join(asset_name);
    if zug_platform::skip_if_dry_run(
        "HttpDownload",
        format!(
            "url={download_url} dest={} (dry-run: nothing downloaded)",
            path.display()
        ),
    ) {
        return Ok(path.display().to_string());
    }
    #[cfg(not(windows))]
    return Err("in-app self-update is Windows-only".to_owned());
    #[cfg(windows)]
    {
        let kind = WindowsAssetKind::of(asset_name)
            .ok_or_else(|| format!("update asset {asset_name:?} is not a Windows package"))?;
        std::fs::create_dir_all(&dir)
            .map_err(|err| format!("create update dir {:?}: {err}", dir))?;
        // Leave no half-written asset behind if a retry overlaps the last one.
        std::fs::remove_file(&path).ok();
        http_download_file(download_url, &path, UPDATE_ASSET_TIMEOUT_SECS)?;
        let current_exe =
            std::env::current_exe().map_err(|err| format!("current executable: {err}"))?;
        let script = update_apply_script(&current_exe, &path, kind);
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| format!("spawn update helper: {err}"))?;
        Ok(path.display().to_string())
    }
}

/// The PowerShell the hidden swap helper runs: wait for `zug.exe` to exit,
/// install, relaunch.
#[cfg(any(windows, test))]
fn update_apply_script(current_exe: &Path, downloaded: &Path, kind: WindowsAssetKind) -> String {
    let exe = ps_quote(&current_exe.display().to_string());
    let asset = ps_quote(&downloaded.display().to_string());
    let install = match kind {
        WindowsAssetKind::Installer => {
            format!("Start-Process -FilePath {asset} -ArgumentList '/S' -Wait")
        }
        WindowsAssetKind::PortableZip => format!(
            "$extract = Join-Path $env:TEMP 'zug-update-extract'; \
             if (Test-Path -LiteralPath $extract) {{ Remove-Item -LiteralPath $extract -Recurse -Force }}; \
             Expand-Archive -LiteralPath {asset} -DestinationPath $extract -Force; \
             $new = Get-ChildItem -LiteralPath $extract -Recurse -Filter 'zug.exe' | Select-Object -First 1; \
             if ($null -eq $new) {{ throw 'zug.exe missing from the portable archive' }}; \
             Copy-Item -LiteralPath $new.FullName -Destination {exe} -Force"
        ),
        WindowsAssetKind::RawExe => format!("Copy-Item -LiteralPath {asset} -Destination {exe} -Force"),
    };
    let pid = std::process::id();
    format!(
        "$ErrorActionPreference = 'Stop'; \
         Wait-Process -Id {pid} -Timeout 10 -ErrorAction SilentlyContinue; \
         Start-Sleep -Milliseconds {}; {install}; \
         if (Test-Path -LiteralPath {exe}) {{ Start-Process -FilePath {exe} }}",
        UPDATE_EXIT_GRACE_MS
    )
}

/// Quotes `value` as a PowerShell single-quoted literal (the only escaping a
/// single-quoted string needs is `'` → `''`).
#[cfg(any(windows, test))]
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

// --- minimal JSON reader ---------------------------------------------------
//
// The updater has to read one manifest and must not pull a JSON stack into the
// hot path: `serde_json` is a dev-dependency of zug-app only. Everything below
// is a strict RFC 8259 reader, exercised by the unit tests.

/// A parsed JSON value.
#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Self::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    fn str_or_empty(&self, key: &str) -> String {
        self.get(key)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    fn bool_or_false(&self, key: &str) -> bool {
        self.get(key).and_then(Json::as_bool).unwrap_or(false)
    }
}

/// Parses one complete JSON document.
fn parse_json(text: &str) -> Result<Json, String> {
    let mut parser = JsonParser {
        bytes: text.as_bytes(),
        pos: 0,
    };
    parser.skip_ws();
    let value = parser.value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(format!(
            "trailing data after the JSON document at byte {}",
            parser.pos
        ));
    }
    Ok(value)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl JsonParser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.bump() == Some(byte) {
            Ok(())
        } else {
            Err(format!(
                "expected {:?} at byte {}",
                char::from(byte),
                self.pos
            ))
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string().map(Json::String),
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(format!("unexpected JSON token at byte {}", self.pos)),
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(format!("invalid JSON literal at byte {}", self.pos))
        }
    }

    fn object(&mut self) -> Result<Json, String> {
        self.expect(b'{')?;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            self.expect(b':')?;
            let value = self.value()?;
            entries.push((key, value));
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b'}') => return Ok(Json::Object(entries)),
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }

    fn array(&mut self) -> Result<Json, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b']') => return Ok(Json::Array(items)),
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        while matches!(
            self.peek(),
            Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        ) {
            self.pos += 1;
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in a JSON number".to_owned())?;
        raw.parse::<f64>()
            .map(Json::Number)
            .map_err(|err| format!("invalid JSON number {raw:?}: {err}"))
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.bump() {
                None => return Err("unterminated JSON string".to_owned()),
                Some(b'"') => break,
                Some(b'\\') => self.escape(&mut out)?,
                Some(byte) if byte < 0x20 => {
                    return Err(format!(
                        "raw control character in a JSON string at byte {}",
                        self.pos
                    ));
                }
                Some(byte) => out.push(byte),
            }
        }
        String::from_utf8(out).map_err(|_| "invalid UTF-8 in a JSON string".to_owned())
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
        let Some(byte) = self.bump() else {
            return Err("unterminated JSON escape".to_owned());
        };
        match byte {
            b'"' => out.push(b'"'),
            b'\\' => out.push(b'\\'),
            b'/' => out.push(b'/'),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'u' => {
                let ch = self.unicode_escape()?;
                let mut buffer = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            }
            other => {
                return Err(format!("invalid JSON escape \\{}", char::from(other)));
            }
        }
        Ok(())
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..4 {
            let Some(byte) = self.bump() else {
                return Err("truncated \\u escape".to_owned());
            };
            let digit = char::from(byte)
                .to_digit(16)
                .ok_or_else(|| "invalid \\u escape".to_owned())?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn unicode_escape(&mut self) -> Result<char, String> {
        let first = self.hex4()?;
        // Surrogate pair: a high surrogate must be followed by `\uXXXX` low.
        if (0xD800..0xDC00).contains(&first) {
            if self.bump() != Some(b'\\') || self.bump() != Some(b'u') {
                return Err("lone high surrogate in a JSON string".to_owned());
            }
            let second = self.hex4()?;
            if !(0xDC00..0xE000).contains(&second) {
                return Err("invalid low surrogate in a JSON string".to_owned());
            }
            let combined = 0x1_0000 + ((first - 0xD800) << 10) + (second - 0xDC00);
            return char::from_u32(combined)
                .ok_or_else(|| "invalid surrogate pair in a JSON string".to_owned());
        }
        char::from_u32(first).ok_or_else(|| "invalid unicode escape in a JSON string".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        seen: Option<UpdateChannel>,
        fail: bool,
    }
    impl UpdateTransport for Fake {
        fn check(&mut self, channel: UpdateChannel) -> Result<bool, String> {
            self.seen = Some(channel);
            if self.fail {
                Err("unavailable".into())
            } else {
                Ok(true)
            }
        }
        fn download(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn apply_and_restart(&mut self) -> Result<(), String> {
            Ok(())
        }
    }
    #[test]
    fn channels_ready_and_failure() {
        let mut manager = UpdateManager::default();
        let mut fake = Fake::default();
        manager.check(&mut fake);
        assert_eq!(fake.seen, Some(UpdateChannel::Stable));
        assert_eq!(UpdateChannel::Stable.as_str(), "stable");
        assert_eq!(UpdateChannel::Beta.as_str(), "beta");
        assert_eq!(UpdateChannel::parse("beta"), Some(UpdateChannel::Beta));
        assert_eq!(UpdateChannel::parse("nope"), None);
        assert!(UpdateChannel::Beta.includes_prereleases());
        assert!(!UpdateChannel::Stable.includes_prereleases());
        manager.channel = UpdateChannel::Beta;
        manager.check(&mut fake);
        assert_eq!(fake.seen, Some(UpdateChannel::Beta));
        manager.download(&mut fake);
        assert_eq!(manager.banner(), Some("Restart to update"));
        fake.fail = true;
        manager.check(&mut fake);
        assert!(matches!(manager.state, UpdateState::Error(_)));
    }

    #[test]
    fn signature_policy_rejects_missing_and_invalid_when_enabled() {
        let hash = "a".repeat(64);
        let other = "b".repeat(64);
        let trusted_verifier: SignatureVerifier = std::sync::Arc::new(|evidence| {
            if evidence.signature.as_deref() == Some("valid-ed25519-sig") {
                Ok(())
            } else {
                Err("invalid release signature".to_owned())
            }
        });
        let policy = UpdatePolicy {
            require_signature: true,
            expected_sha256: None,
            signature_verifier: Some(trusted_verifier),
        };
        assert!(policy
            .verify_signature(&ManifestEvidence::default())
            .is_err());
        assert!(policy
            .verify_signature(&ManifestEvidence {
                sha256: Some("short".to_owned()),
                signature: Some("valid-ed25519-sig".to_owned()),
            })
            .is_err());
        assert!(policy
            .verify_signature(&ManifestEvidence {
                sha256: Some(hash.clone()),
                signature: None,
            })
            .is_err());
        // Fail closed if verifier is missing even when signature string equals sha256!
        let missing_verifier = UpdatePolicy {
            require_signature: true,
            expected_sha256: None,
            signature_verifier: None,
        };
        assert!(missing_verifier
            .verify_signature(&ManifestEvidence {
                sha256: Some(hash.clone()),
                signature: Some(hash.clone()),
            })
            .is_err());
        assert!(policy
            .verify_signature(&ManifestEvidence {
                sha256: Some(hash.clone()),
                signature: Some(other.clone()),
            })
            .is_err());
        assert!(policy
            .verify_signature(&ManifestEvidence {
                sha256: Some(hash.clone()),
                signature: Some("valid-ed25519-sig".to_owned()),
            })
            .is_ok());
        let open = UpdatePolicy::default();
        assert!(open.verify_signature(&ManifestEvidence::default()).is_ok());
        let pinned = UpdatePolicy {
            require_signature: false,
            expected_sha256: Some(hash.clone()),
            signature_verifier: None,
        };
        assert!(pinned
            .verify_signature(&ManifestEvidence {
                sha256: Some(other),
                signature: None,
            })
            .is_err());
        assert!(pinned
            .verify_signature(&ManifestEvidence {
                sha256: Some(hash),
                signature: None,
            })
            .is_ok());
        assert!(UpdatePolicy::is_valid_sha256_hex(&"ab".repeat(32)));
        assert!(!UpdatePolicy::is_valid_sha256_hex("zz"));
        assert!(!UpdatePolicy::is_valid_sha256_hex("ab"));
    }

    #[test]
    fn velopack_transport_is_dry_run_gated_with_no_network_or_restart() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = captured.clone();
        zug_platform::register_dry_run_hook(move |entry| {
            if entry.api.starts_with("velopack") {
                sink.lock().unwrap().push(entry.clone());
            }
        });
        let mut transport = VelopackTransport::dry_run();
        assert!(!transport.has_pending());
        assert!(captured.lock().unwrap().is_empty());
        assert_eq!(transport.check(UpdateChannel::Stable), Ok(false));
        assert_eq!(transport.check(UpdateChannel::Beta), Ok(false));
        assert_eq!(transport.download(), Ok(()));
        assert_eq!(transport.apply_and_restart(), Ok(()));
        let mut manager = UpdateManager::default();
        let mut fake = Fake::default();
        manager.check(&mut fake);
        manager.download(&mut fake);
        assert_eq!(manager.banner(), Some("Restart to update"));
        let entries = captured.lock().unwrap();
        let kinds: Vec<&str> = entries.iter().map(|e| e.api.as_str()).collect();
        assert_eq!(
            kinds,
            vec![
                "velopack check",
                "velopack check",
                "velopack download",
                "velopack apply"
            ],
            "{entries:?}"
        );
        assert!(entries
            .iter()
            .last()
            .is_some_and(|entry| entry.detail.contains("Restart to update")));
        drop(entries);
        zug_platform::clear_dry_run_hooks();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn rollback_guard_marks_crash_at_start_and_healthy() {
        let marker = std::env::temp_dir().join(format!(
            "zug-update-guard-{}-{}.marker",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let guard = RollbackGuard::new(marker.clone());
        assert!(!guard.detect_crash_on_disk().unwrap());
        guard.write_marker_on_disk("starting").unwrap();
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "starting");
        assert!(guard.detect_crash_on_disk().unwrap());
        let guard2 = RollbackGuard::new(marker.clone());
        assert!(guard2.detect_crash_on_disk().unwrap());
        guard2.write_marker_on_disk("healthy").unwrap();
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "healthy");
        assert!(!guard2.detect_crash_on_disk().unwrap());
        std::fs::remove_file(&marker).ok();
    }

    #[test]
    fn rollback_guard_is_dry_run_gated() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let marker = std::env::temp_dir().join(format!(
            "zug-update-guard-dry-{}-{}.marker",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let guard = RollbackGuard::new(marker.clone());
        assert!(!guard.begin_startup());
        guard.mark_healthy();
        assert!(!marker.exists());
        assert!(!guard.detect_crash_at_start());
        zug_platform::set_lab_mode(prior_flag);
    }

    // --- GitHub Releases self-updater -------------------------------------

    fn release_json(tag: &str) -> String {
        format!(
            r#"{{
              "tag_name": "{tag}",
              "draft": false,
              "prerelease": false,
              "body": "Fixes Alt+Space\n- faster warm start",
              "html_url": "https://github.com/killianmiles27/Zug-Launcher/releases/tag/{tag}",
              "published_at": "2026-02-01T10:00:00Z",
              "assets": [
                {{"name": "zug.exe", "browser_download_url": "https://github.com/killianmiles27/Zug-Launcher/releases/download/{tag}/zug.exe"}},
                {{"name": "Zug-{tag}-win64-portable.zip", "browser_download_url": "https://github.com/killianmiles27/Zug-Launcher/releases/download/{tag}/portable.zip"}},
                {{"name": "Zug-Setup-{tag}-win64.exe", "browser_download_url": "https://github.com/killianmiles27/Zug-Launcher/releases/download/{tag}/setup.exe"}},
                {{"name": "../../evil.exe", "browser_download_url": "https://github.com/killianmiles27/Zug-Launcher/releases/download/{tag}/evil.exe"}},
                {{"name": "Zug-Setup-evil.exe", "browser_download_url": "http://evil.test/zug.exe"}}
              ]
            }}"#
        )
    }

    #[test]
    fn github_semver_parsing_and_stability() {
        assert_eq!(parse_semver("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("1.10.3"), Some((1, 10, 3)));
        assert_eq!(parse_semver("2.0.0+build.5"), Some((2, 0, 0)));
        assert_eq!(parse_semver("1.2.0-beta.1"), None);
        assert_eq!(parse_semver("1.2.0-rc.1"), None);
        assert_eq!(parse_semver("1.2"), None);
        assert_eq!(parse_semver("nightly"), None);
        assert_eq!(parse_semver(""), None);
        assert!(is_newer_stable("0.1.0", "v0.2.0"));
        assert!(is_newer_stable("1.9.9", "1.10.0"));
        assert!(!is_newer_stable("0.1.0", "0.1.0"));
        assert!(!is_newer_stable("0.2.0", "v0.2.0-beta.1"));
        assert!(!is_newer_stable("0.2.0", "nightly"));
    }

    #[test]
    fn github_download_url_allowlist() {
        assert!(valid_download_url(
            "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/zug.exe"
        ));
        assert!(valid_download_url(
            "https://objects.githubusercontent.com/a/b"
        ));
        assert!(valid_download_url(
            "https://release-assets.githubusercontent.com/github-production/a"
        ));
        assert!(!valid_download_url("http://github.com/a"));
        assert!(!valid_download_url("file:///c:/zug.exe"));
        assert!(!valid_download_url("https://github.com.evil.test/a"));
        assert!(!valid_download_url("https://github.com@evil.test/a"));
        assert!(!valid_download_url("https://evil.test/github.com/a"));
        assert!(!valid_download_url("https://github.com:8443/a"));
        assert!(!valid_download_url("https://user:pass@github.com/a"));
        assert!(!valid_download_url("https://github.com\\a"));
        assert!(!valid_download_url("https://github.com/a b"));
        assert!(!valid_download_url(""));
        assert!(!valid_download_url("github.com/a"));
    }

    #[test]
    fn github_asset_name_validation() {
        for good in [
            "zug.exe",
            "Zug-Setup-v0.2.0-win64.exe",
            "Zug-v0.2.0-win64-portable.zip",
            "SHA256SUMS.txt",
        ] {
            assert!(valid_asset_name(good), "{good}");
        }
        for bad in [
            "",
            ".",
            "..",
            "../zug.exe",
            "..\\zug.exe",
            "dir/zug.exe",
            "dir\\zug.exe",
            "-rf.exe",
            ".hidden.exe",
            "zug.exe; rm -rf /",
            "zug$(calc).exe",
            "zug`.exe",
            "zug&.exe",
            "zug|.exe",
            "zug.exe\n",
        ] {
            assert!(!valid_asset_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn github_windows_asset_prefers_setup_then_zip_then_raw_exe() {
        let asset = |name: &str| GithubAsset {
            name: name.to_owned(),
            download_url: "https://github.com/a/b".to_owned(),
        };
        let full = vec![
            asset("zug.exe"),
            asset("Zug-v0.2.0-win64-portable.zip"),
            asset("Zug-Setup-v0.2.0-win64.exe"),
            asset("notes.md"),
        ];
        assert_eq!(
            select_windows_asset(&full).map(|asset| asset.name.as_str()),
            Some("Zug-Setup-v0.2.0-win64.exe")
        );
        assert_eq!(
            select_windows_asset(&full[..2]).map(|asset| asset.name.as_str()),
            Some("Zug-v0.2.0-win64-portable.zip")
        );
        assert_eq!(
            select_windows_asset(&full[..1]).map(|asset| asset.name.as_str()),
            Some("zug.exe")
        );
        assert!(select_windows_asset(&full[3..]).is_none());
        assert!(select_windows_asset(&[]).is_none());
        assert_eq!(
            WindowsAssetKind::of("ZUG-SETUP-0.2.0.EXE"),
            Some(WindowsAssetKind::Installer)
        );
        assert_eq!(
            WindowsAssetKind::of("zug.zip"),
            Some(WindowsAssetKind::PortableZip)
        );
        assert_eq!(
            WindowsAssetKind::of("zug-setup.exe"),
            Some(WindowsAssetKind::Installer)
        );
        assert_eq!(WindowsAssetKind::of("notes.md"), None);
        assert_eq!(
            WindowsAssetKind::of("Zug.Portable.ZIP"),
            Some(WindowsAssetKind::PortableZip)
        );
    }

    #[test]
    fn github_release_manifest_selects_the_installer_and_drops_unsafe_assets() {
        let info = parse_release(&release_json("v0.2.0"), "0.1.0").expect("manifest");
        assert_eq!(info.current_version, "0.1.0");
        assert_eq!(info.latest_version, "v0.2.0");
        assert!(info.update_available);
        assert_eq!(
            info.asset_name.as_deref(),
            Some("Zug-Setup-v0.2.0-win64.exe")
        );
        assert_eq!(
            info.download_url.as_deref(),
            Some(
                "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/setup.exe"
            )
        );
        assert!(info.release_notes.contains("Alt+Space"));
        assert!(info.release_notes.contains("\n- faster warm start"));
        assert_eq!(
            info.release_url,
            "https://github.com/killianmiles27/Zug-Launcher/releases/tag/v0.2.0"
        );
        assert_eq!(info.published_at.as_deref(), Some("2026-02-01T10:00:00Z"));

        // Same tag as the running build: nothing to install.
        let same = parse_release(&release_json("v0.1.0"), "0.1.0").expect("manifest");
        assert!(!same.update_available);

        // Drafts, pre-releases and non-semver tags are errors, not updates.
        let prerelease =
            release_json("v0.2.0").replace("\"prerelease\": false", "\"prerelease\": true");
        assert!(parse_release(&prerelease, "0.1.0")
            .expect_err("prerelease")
            .contains("pre-release"));
        let draft = release_json("v0.2.0").replace("\"draft\": false", "\"draft\": true");
        assert!(parse_release(&draft, "0.1.0")
            .expect_err("draft")
            .contains("draft"));
        assert!(parse_release(&release_json("nightly"), "0.1.0")
            .expect_err("nightly")
            .contains("stable semantic version"));
        assert!(parse_release("not json", "0.1.0").is_err());

        // A release with no Windows payload is still a valid check result.
        let no_windows = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/a/b","assets":[{"name":"notes.md","browser_download_url":"https://github.com/a/b/notes.md"}]}"#;
        let info = parse_release(no_windows, "0.1.0").expect("manifest");
        assert!(info.update_available);
        assert!(info.asset_name.is_none());
        assert!(info.download_url.is_none());
    }

    #[test]
    fn github_json_reader_handles_escapes_and_rejects_garbage() {
        let value =
            parse_json(r#"{"a":"beat\u00e9 \u0041 \"q\"\n","b":[1,2,{"c":null}],"d":true}"#)
                .expect("json");
        assert_eq!(value.str_or_empty("a"), "beaté A \"q\"\n");
        assert_eq!(
            value
                .get("b")
                .and_then(Json::as_array)
                .map(|items| items.len()),
            Some(3)
        );
        assert!(value.bool_or_false("d"));
        assert!(!value.bool_or_false("missing"));
        assert_eq!(
            parse_json(r#"{"a":"\ud83d\ude00"}"#)
                .expect("surrogate")
                .str_or_empty("a"),
            "😀"
        );
        for bad in [
            "",
            "{",
            r#"{"a":}"#,
            r#"{"a":"unterminated}"#,
            r#"{"a":1}}trailing"#,
            r#"{"a":"\ud800"}"#,
            r#"{'a':1}"#,
        ] {
            assert!(parse_json(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn github_check_and_apply_are_dry_run_gated() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = captured.clone();
        zug_platform::register_dry_run_hook(move |entry| {
            if entry.api.starts_with("Http") {
                sink.lock().unwrap().push(entry.clone());
            }
        });

        // `check_github_release` records the intent and reports no update
        // instead of sending a request.
        let info = check_github_release().expect("dry-run check");
        assert!(!info.update_available);
        assert_eq!(info.current_version, info.latest_version);
        assert!(info.download_url.is_none());
        assert!(info.asset_name.is_none());

        // A staged release applies through the dry-run gate: no download file
        // is created and no helper process is spawned.
        let staged = GithubUpdateInfo {
            download_url: Some(
                "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/Zug-Setup-v0.2.0-win64.exe"
                    .to_owned(),
            ),
            asset_name: Some("Zug-Setup-v0.2.0-win64.exe".to_owned()),
            ..GithubUpdateInfo::dry_run_current()
        };
        let path = download_and_launch_update(&staged).expect("dry-run apply");
        assert!(path.contains("zug-updates"), "{path}");
        assert!(path.ends_with("Zug-Setup-v0.2.0-win64.exe"), "{path}");
        assert!(!Path::new(&path).exists(), "dry-run wrote {path}");

        // Unsafe or missing asset names/URLs fail before the gate.
        assert!(download_and_launch_update(&GithubUpdateInfo::default()).is_err());
        let traversal = GithubUpdateInfo {
            download_url: staged.download_url.clone(),
            asset_name: Some("../../evil.exe".to_owned()),
            ..GithubUpdateInfo::dry_run_current()
        };
        assert!(download_and_launch_update(&traversal).is_err());
        let plain_http = GithubUpdateInfo {
            download_url: Some("http://evil.test/zug.exe".to_owned()),
            asset_name: Some("zug.exe".to_owned()),
            ..GithubUpdateInfo::dry_run_current()
        };
        assert!(download_and_launch_update(&plain_http).is_err());

        let entries = captured.lock().unwrap();
        let kinds: Vec<&str> = entries.iter().map(|entry| entry.api.as_str()).collect();
        assert_eq!(kinds, vec!["HttpGet", "HttpDownload"], "{entries:?}");
        assert!(
            entries[0].detail.contains("api.github.com/repos/"),
            "{entries:?}"
        );
        assert!(
            entries[0]
                .detail
                .ends_with("/releases/latest (GitHub latest release, dry-run: no request sent)"),
            "{entries:?}"
        );
        assert!(
            entries[1].detail.contains("dry-run: nothing downloaded"),
            "{entries:?}"
        );
        drop(entries);
        zug_platform::clear_dry_run_hooks();
        zug_platform::set_lab_mode(prior_flag);
    }

    #[test]
    fn update_apply_script_installs_swaps_and_relaunches() {
        let exe = Path::new(r"C:\Users\me\AppData\Local\Programs\Zug\zug.exe");
        let downloads = Path::new(r"C:\Temp\zug-updates");

        let installer = update_apply_script(
            exe,
            &downloads.join("Zug-Setup-v0.2.0-win64.exe"),
            WindowsAssetKind::Installer,
        );
        assert!(
            installer.contains("Start-Sleep -Milliseconds 900"),
            "{installer}"
        );
        assert!(
            installer.contains("-ArgumentList '/S' -Wait"),
            "{installer}"
        );
        assert!(!installer.contains("Expand-Archive"), "{installer}");
        // Silent install, then the relaunch of the replaced binary.
        assert_eq!(
            installer.matches("Start-Process -FilePath").count(),
            2,
            "{installer}"
        );
        assert!(
            installer.contains(r"'C:\Users\me\AppData\Local\Programs\Zug\zug.exe'"),
            "{installer}"
        );

        let portable = update_apply_script(
            exe,
            &downloads.join("Zug-v0.2.0-win64-portable.zip"),
            WindowsAssetKind::PortableZip,
        );
        assert!(
            portable.contains("Expand-Archive -LiteralPath"),
            "{portable}"
        );
        assert!(portable.contains("-Filter 'zug.exe'"), "{portable}");
        assert!(
            portable.contains("Copy-Item -LiteralPath $new.FullName -Destination"),
            "{portable}"
        );

        let raw = update_apply_script(exe, &downloads.join("zug.exe"), WindowsAssetKind::RawExe);
        assert!(
            raw.contains(r"Copy-Item -LiteralPath 'C:\Temp\zug-updates\zug.exe' -Destination"),
            "{raw}"
        );
        assert!(!raw.contains("Expand-Archive"), "{raw}");

        // A quote in a path cannot break out of the single-quoted literal.
        assert_eq!(
            ps_quote(r"C:\it's here\zug.exe"),
            r"'C:\it''s here\zug.exe'"
        );
    }
}
