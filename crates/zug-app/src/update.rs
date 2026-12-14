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
//! [`check_github_release`] / [`prepare_update`] / [`launch_update_helper`] are
//! the second, dependency-free path (the pattern Kotoba's updater uses): one
//! GET of `releases/latest`, strict version + URL + asset validation, then the
//! asset download with an optional SHA-256 check against the release's
//! `SHA256SUMS.txt` ([`prepare_update`]), and finally a hidden PowerShell
//! helper that makes a `zug.exe.bak` backup, swaps `zug.exe` in place and
//! relaunches it once this process exits ([`launch_update_helper`]). Every
//! entry point is dry-run gated the same way.
//!
//! Two rules keep a self-update from making things worse:
//!
//! * **Install-kind aware.** Only a per-user install (under
//!   `%LOCALAPPDATA%\Programs\Zug`, which `zug-setup` creates) may run
//!   `Zug-Setup-*.exe`; a portable copy takes the portable `.zip` or the bare
//!   `zug.exe`, because the Setup would install a *second* copy under AppData
//!   and leave the portable folder stale ([`InstallKind`],
//!   [`select_windows_asset_for`]). A release with no installable Windows
//!   asset is never staged ([`GithubUpdateInfo::installable`]).
//! * **Never strand the user.** The swap helper is wrapped in `try`/`catch`:
//!   it calls `Unblock-File` (Mark-of-the-Web), keeps a `zug.exe.bak` backup,
//!   and on any failure restores the backup and relaunches whatever binary is
//!   left, so a half-applied update always ends with a running Zug.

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
            format!(
                "RollbackGuard marker={} mode=starting",
                path_file_name(&self.marker_path)
            ),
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
            format!(
                "RollbackGuard marker={} mode=healthy",
                path_file_name(&self.marker_path)
            ),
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
                "RollbackGuard marker={} mode=crash-at-start-check",
                path_file_name(&self.marker_path)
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
            Err(err) => Err(format!("read marker: {err}")),
        }
    }

    fn write_marker_on_disk(&self, mode: &str) -> Result<(), String> {
        if let Some(parent) = self.marker_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("create marker dir: {err}"))?;
        }
        let tmp = self.marker_path.with_extension("marker.tmp");
        std::fs::write(&tmp, mode).map_err(|err| format!("write marker: {err}"))?;
        std::fs::rename(&tmp, &self.marker_path).map_err(|err| format!("rename marker: {err}"))?;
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
            // Host only: Debug output must not carry a credentialed or
            // private-repository source URL either.
            .field("repo_host", &url_host_for_log(&self.repo_url))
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
        // https only: the feed carries the install payload, and a plain-http
        // source can be rewritten in transit (the GitHub path validates with
        // [`valid_download_url`] for the same reason).
        if url.is_empty() || !url.starts_with("https://") {
            return Err(format!(
                "invalid update source URL (host={})",
                url_host_for_log(url)
            ));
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
                "source_host={} channel={} (no live network in dry-run)",
                url_host_for_log(&self.repo_url),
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
            format!(
                "source_host={} (no live download in dry-run)",
                url_host_for_log(&self.repo_url)
            ),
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

/// Checksum manifest a release may publish next to its assets.
///
/// `scripts/build-release.ps1` writes it as `sha256sum` output
/// (`<64 hex>  <asset name>`); [`prepare_update`] verifies the download
/// against it whenever the release ships one.
pub const SHA256SUMS_ASSET: &str = "SHA256SUMS.txt";

/// Suffix of the in-place swap's undo file (`zug.exe` → `zug.exe.bak`).
const UPDATE_BACKUP_SUFFIX: &str = ".bak";

/// Log the hidden swap helper appends its failure reason to, next to the
/// downloaded asset (`%TEMP%\zug-updates\update.log`).
const UPDATE_LOG_NAME: &str = "update.log";

/// Directory name `zug-setup` installs into under `%LOCALAPPDATA%`.
const PER_USER_INSTALL_DIRS: [&str; 2] = ["Programs", "Zug"];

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
    /// Allow-listed URL of the release's `SHA256SUMS.txt`, when it publishes
    /// one. [`prepare_update`] verifies the download against it.
    pub checksums_url: Option<String>,
    /// RFC-3339 publish timestamp, when the release has one.
    pub published_at: Option<String>,
}

impl GithubUpdateInfo {
    /// Whether this release can actually be installed in place: a newer stable
    /// version **and** a Windows asset the updater knows how to apply.
    ///
    /// Callers must never stage a release that fails this, or the next press
    /// can only fail in [`prepare_update`] ("invalid update download URL").
    pub fn installable(&self) -> bool {
        self.update_available
            && self
                .asset_name
                .as_deref()
                .is_some_and(|name| WindowsAssetKind::of(name).is_some())
            && self.download_url.as_deref().is_some_and(valid_download_url)
    }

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

/// How the running copy of Zug was installed, which decides what a
/// self-update may run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InstallKind {
    /// Installed per-user by `zug-setup` under `%LOCALAPPDATA%\Programs\Zug`:
    /// the silent installer (`/S`) is the right payload and it relaunches Zug
    /// itself.
    #[default]
    PerUser,
    /// A portable copy (an extracted `Zug-*-portable.zip`, a `cargo build`
    /// output, a dev tree): only the portable archive or a bare `zug.exe` may
    /// replace it. Running `Zug-Setup-*.exe` would install a second copy under
    /// AppData and leave this folder running the old build forever.
    Portable,
}

impl InstallKind {
    /// Detects the install kind of the running executable.
    pub fn detect() -> Self {
        Self::classify(
            &std::env::current_exe().unwrap_or_default(),
            local_appdata().as_deref(),
        )
    }

    /// Classifies `exe` against the per-user install directory derived from
    /// `local_appdata` (`%LOCALAPPDATA%`), case-insensitively (Windows paths).
    ///
    /// Pure, so the rule is unit-testable: without `%LOCALAPPDATA%`, or when
    /// `exe` lives anywhere else, the copy counts as portable.
    pub fn classify(exe: &Path, local_appdata: Option<&Path>) -> Self {
        let Some(base) = local_appdata else {
            return Self::Portable;
        };
        let install_dir = PER_USER_INSTALL_DIRS
            .iter()
            .fold(base.to_path_buf(), |path, part| path.join(part));
        if path_starts_with_ignore_case(exe, &install_dir) {
            Self::PerUser
        } else {
            Self::Portable
        }
    }

    /// Asset preference for this install kind, most preferred first.
    fn asset_preference(&self) -> &'static [WindowsAssetKind] {
        match self {
            // The silent installer owns the install, the shortcut and the
            // relaunch, so it wins for a real install.
            Self::PerUser => &[
                WindowsAssetKind::Installer,
                WindowsAssetKind::PortableZip,
                WindowsAssetKind::RawExe,
            ],
            // A portable copy must stay portable: never the Setup.exe.
            Self::Portable => &[WindowsAssetKind::PortableZip, WindowsAssetKind::RawExe],
        }
    }
}

/// `%LOCALAPPDATA%`, when the environment provides one.
fn local_appdata() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Whether `path` starts with `prefix`, comparing each component
/// ASCII-case-insensitively (the way NTFS resolves `C:\Users` vs `c:\users`).
///
/// `path` must be **strictly inside** `prefix`: the install directory itself is
/// not a binary of that install.
fn path_starts_with_ignore_case(path: &Path, prefix: &Path) -> bool {
    let mut path_parts = path.components();
    for prefix_part in prefix.components() {
        match path_parts.next() {
            Some(path_part)
                if path_part
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&prefix_part.as_os_str().to_string_lossy()) => {}
            _ => return false,
        }
    }
    path_parts.next().is_some()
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

/// Picks the Windows asset for a per-user install, preferring an installer
/// `.exe` (`Zug-Setup*.exe`), then the portable `.zip`, then a bare `zug.exe`.
pub fn select_windows_asset(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    select_windows_asset_for(assets, InstallKind::PerUser)
}

/// Picks the Windows asset to install for `kind`.
///
/// A portable copy never gets the installer: `Select-Object` order comes from
/// [`InstallKind::asset_preference`], so the portable `.zip` (which keeps the
/// whole payload in one folder) wins over a bare `zug.exe`.
pub fn select_windows_asset_for(assets: &[GithubAsset], kind: InstallKind) -> Option<&GithubAsset> {
    kind.asset_preference().iter().find_map(|wanted| {
        assets
            .iter()
            .find(|asset| WindowsAssetKind::of(&asset.name) == Some(*wanted))
    })
}

/// The release asset that carries `SHA256SUMS.txt`, if the release has one.
fn select_checksums_asset(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    assets
        .iter()
        .find(|asset| asset.name.trim().eq_ignore_ascii_case(SHA256SUMS_ASSET))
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
        return Err("invalid update repository (expected owner/name)".to_owned());
    }
    Ok(repo)
}

/// `https://github.com/<owner>/<name>` for the repository the updater reads.
///
/// Single source of truth for the slug: honours [`GITHUB_REPO_ENV`] so a fork
/// (or a test) can point the whole updater — GitHub Releases check *and* the
/// velopack installer feed — at another repository.
pub fn repo_url() -> String {
    let repo = update_repo().unwrap_or_else(|_| GITHUB_REPO.to_owned());
    format!("https://github.com/{repo}")
}

/// Absolute path to the system `curl.exe` (`%SystemRoot%\System32\curl.exe`).
///
/// CreateProcess resolves a bare `curl` against the launching executable's own
/// directory and the current working directory *before* System32, so a
/// `curl.exe` planted next to a portable Zug (or in the install folder) would
/// win the lookup and run with the updater's URL. Resolving the absolute
/// System32 path removes that search order entirely.
fn system_curl_path() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    system32_curl_in(&root)
}

/// `curl.exe` under `<windows dir>\System32` (pure, so the shape is testable).
fn system32_curl_in(windows_dir: &Path) -> PathBuf {
    windows_dir.join("System32").join("curl.exe")
}

/// A `curl` invocation that never shows a console window and refuses any
/// non-TLS hop (a redirect cannot downgrade the download to plain http).
fn curl_command(timeout_secs: u64) -> std::process::Command {
    let mut command = std::process::Command::new(system_curl_path());
    command
        .arg("--silent")
        .arg("--show-error")
        .arg("--fail")
        .arg("--location")
        .arg("--max-redirs")
        .arg("10")
        .arg("--proto")
        .arg("=https")
        // `--proto` only constrains the first hop; redirects need their own
        // pin or an attacker-controlled https host could answer `Location:
        // http://…` and the asset would arrive in the clear.
        .arg("--proto-redir")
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

/// The log-safe subject for a path in an evidence detail or error:
/// just the final component (`zug.exe`, `crash-at-start.marker`). A
/// full path names the Windows account and the install folder in every
/// transcript/report the string lands in.
fn path_file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "[path]".to_owned())
}

/// The log-safe form of a URL: its host only. Path and query can carry
/// a repository name, a token, or signed parameters, and userinfo
/// (`user:pass@host`) must never survive into a log or error string.
fn url_host_for_log(url: &str) -> String {
    let trimmed = url.trim();
    let rest = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host.is_empty() {
        "[invalid-url]".to_owned()
    } else {
        host.to_owned()
    }
}

/// The operator-facing reason a `curl` call failed (never echoes the body).
fn curl_failure(what: &str, url: &str, output: &std::process::Output, timeout_secs: u64) -> String {
    let host = url_host_for_log(url);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // curl's own first line can echo the full URL back; mask it too.
    let detail = stderr
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .unwrap_or("no diagnostic output")
        .replace(url, &host);
    match output.status.code() {
        Some(6) => format!("{what} {host} failed: the host could not be resolved"),
        Some(22) => {
            format!("{what} {host} failed: HTTP error status (no release published yet?)")
        }
        Some(28) => format!("{what} {host} failed: timed out after {timeout_secs}s"),
        Some(code) => format!("{what} {host} failed (curl exit {code}): {detail}"),
        None => format!("{what} {host} failed: curl was terminated"),
    }
}

/// GETs `url` and returns the body as UTF-8 text (non-dry-run only).
fn http_get_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    let output = curl_command(timeout_secs)
        .arg("--header")
        .arg("Accept: application/vnd.github+json")
        .arg(url)
        .output()
        .map_err(|err| {
            format!(
                "GET {} failed: curl is unavailable ({err})",
                url_host_for_log(url)
            )
        })?;
    if !output.status.success() {
        return Err(curl_failure("GET", url, &output, timeout_secs));
    }
    String::from_utf8(output.stdout).map_err(|_| {
        format!(
            "GET {} returned a body that is not UTF-8",
            url_host_for_log(url)
        )
    })
}

/// Streams `url` into `dest` (non-dry-run only).
fn http_download_file(url: &str, dest: &Path, timeout_secs: u64) -> Result<(), String> {
    let output = curl_command(timeout_secs)
        .arg("--output")
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|err| {
            format!(
                "download {} failed: curl is unavailable ({err})",
                url_host_for_log(url)
            )
        })?;
    if !output.status.success() {
        return Err(curl_failure("download", url, &output, timeout_secs));
    }
    let size = std::fs::metadata(dest)
        .map_err(|err| {
            format!(
                "downloaded asset {} is missing: {err}",
                path_file_name(dest)
            )
        })?
        .len();
    if size == 0 {
        return Err(format!(
            "downloaded asset {} is empty",
            path_file_name(dest)
        ));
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
        format!(
            "host={} (GitHub latest release, dry-run: no request sent)",
            url_host_for_log(&api_url)
        ),
    ) {
        return Ok(GithubUpdateInfo::dry_run_current());
    }
    let body = http_get_text(&api_url, UPDATE_MANIFEST_TIMEOUT_SECS)
        .map_err(|err| format!("GitHub latest release request failed: {err}"))?;
    parse_release_for(&body, env!("CARGO_PKG_VERSION"), InstallKind::detect())
}

/// Turns a `releases/latest` document into [`GithubUpdateInfo`] for a
/// **per-user** install (the historic preference order).
#[cfg(test)]
fn parse_release(body: &str, current_version: &str) -> Result<GithubUpdateInfo, String> {
    parse_release_for(body, current_version, InstallKind::PerUser)
}

/// Turns a `releases/latest` document into [`GithubUpdateInfo`] for `kind`.
///
/// Asset selection is install-kind aware (see [`select_windows_asset_for`]),
/// and the release's `SHA256SUMS.txt` is remembered so the download can be
/// verified before anything executes.
fn parse_release_for(
    body: &str,
    current_version: &str,
    kind: InstallKind,
) -> Result<GithubUpdateInfo, String> {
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
    let selected = select_windows_asset_for(&assets, kind);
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
        checksums_url: select_checksums_asset(&assets).map(|asset| asset.download_url.clone()),
        published_at: release
            .get("published_at")
            .and_then(Json::as_str)
            .map(str::to_owned),
    })
}

/// A release asset that was downloaded (and, when the release publishes
/// `SHA256SUMS.txt`, checksum-verified) and is ready for the swap helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedUpdate {
    /// `<temp>/zug-updates/<asset name>`.
    pub path: PathBuf,
    /// What the swap helper has to run for this asset.
    pub kind: WindowsAssetKind,
    /// Hex SHA-256 of the downloaded asset, when it was computed.
    pub sha256: Option<String>,
    /// `true` when `sha256` matched the release's `SHA256SUMS.txt`. A release
    /// that publishes no checksum manifest leaves this `false` (and the
    /// download is explicitly reported as unverified).
    pub checksum_verified: bool,
    /// `true` when nothing was downloaded because the run is dry-run.
    pub dry_run: bool,
}

/// Downloads the release asset and verifies it before anything may execute.
///
/// `SHA256SUMS.txt` from the same release is fetched when the release
/// publishes one, and the asset's digest must match the line for its file
/// name; a mismatch (or an asset missing from the manifest) is an error and
/// deletes the download, so a corrupt or swapped asset can never be run.
///
/// Strictly dry-run gated: lab/tests record the `HttpDownload` intent and touch
/// neither the network nor `%TEMP%`. The URL and the asset name are
/// re-validated here, so a caller cannot reach the helper with anything the
/// release did not already prove safe.
pub fn prepare_update(info: &GithubUpdateInfo) -> Result<PreparedUpdate, String> {
    let download_url = info.download_url.as_deref().unwrap_or_default();
    let asset_name = info.asset_name.as_deref().unwrap_or_default();
    if !valid_download_url(download_url) {
        return Err("invalid update download URL".to_owned());
    }
    if !valid_asset_name(asset_name) {
        return Err("invalid update asset name".to_owned());
    }
    let kind = WindowsAssetKind::of(asset_name)
        .ok_or_else(|| format!("update asset {asset_name:?} is not a Windows package"))?;
    let dir = std::env::temp_dir().join(UPDATE_TEMP_DIR);
    let path = dir.join(asset_name);
    // No URL or destination path in the evidence: the asset name says
    // what would be fetched without carrying a signed/hosted URL or
    // the `%TEMP%` profile path into transcripts and reports.
    if zug_platform::skip_if_dry_run(
        "HttpDownload",
        format!("asset={asset_name} (dry-run: nothing downloaded)"),
    ) {
        return Ok(PreparedUpdate {
            path,
            kind,
            sha256: None,
            checksum_verified: false,
            dry_run: true,
        });
    }
    #[cfg(not(windows))]
    return Err("in-app self-update is Windows-only".to_owned());
    #[cfg(windows)]
    {
        std::fs::create_dir_all(&dir).map_err(|err| format!("create update dir: {err}"))?;
        // Leave no half-written asset behind if a retry overlaps the last one.
        std::fs::remove_file(&path).ok();
        http_download_file(download_url, &path, UPDATE_ASSET_TIMEOUT_SECS)?;
        let verified = match verify_release_checksums(info, asset_name, &path, &dir) {
            Ok(verified) => verified,
            Err(err) => {
                // A download that failed verification must not be executable
                // later: drop it and make the next press download again.
                std::fs::remove_file(&path).ok();
                return Err(err);
            }
        };
        let sha256 = sha256_file(&path).ok();
        Ok(PreparedUpdate {
            path,
            kind,
            sha256,
            checksum_verified: verified,
            dry_run: false,
        })
    }
}

/// Checks `downloaded` against the release's `SHA256SUMS.txt`.
///
/// Returns whether the download was verified. A release without a checksum
/// manifest is allowed through (the caller reports it as unverified), but a
/// manifest that exists and does not vouch for this exact asset is an error.
fn verify_release_checksums(
    info: &GithubUpdateInfo,
    asset_name: &str,
    downloaded: &Path,
    dir: &Path,
) -> Result<bool, String> {
    let Some(sums_url) = info.checksums_url.as_deref() else {
        tracing::warn!(
            "zug: release {} publishes no {SHA256SUMS_ASSET}; {asset_name} is unverified",
            info.latest_version
        );
        return Ok(false);
    };
    if !valid_download_url(sums_url) {
        return Err(format!("invalid {SHA256SUMS_ASSET} download URL"));
    }
    let sums_path = dir.join(SHA256SUMS_ASSET);
    std::fs::remove_file(&sums_path).ok();
    http_download_file(sums_url, &sums_path, UPDATE_MANIFEST_TIMEOUT_SECS)
        .map_err(|err| format!("download {SHA256SUMS_ASSET} failed: {err}"))?;
    let text = std::fs::read_to_string(&sums_path)
        .map_err(|err| format!("read {SHA256SUMS_ASSET}: {err}"))?;
    let Some(expected) = parse_sha256sums(&text, asset_name) else {
        return Err(format!(
            "{SHA256SUMS_ASSET} does not list {asset_name}; refusing the unverified download"
        ));
    };
    let actual = sha256_file(downloaded)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(format!(
            "SHA-256 mismatch for {asset_name}: {SHA256SUMS_ASSET} says {expected}, the download is {actual}"
        ));
    }
    Ok(true)
}

/// Downloads the release asset and launches the swap helper that replaces
/// `zug.exe` once this process has exited. Returns the downloaded path.
///
/// One-shot convenience over [`prepare_update`] + [`launch_update_helper`],
/// kept for callers that do not need the two steps apart (the inline dry-run
/// path in the shell). Both halves are dry-run gated on their own.
pub fn download_and_launch_update(info: &GithubUpdateInfo) -> Result<String, String> {
    let prepared = prepare_update(info)?;
    launch_update_helper(&prepared)?;
    Ok(prepared.path.display().to_string())
}

/// Starts the hidden swap helper for a [`PreparedUpdate`].
///
/// The helper waits for this process to exit, then installs the verified
/// asset and — for the in-place zip/exe swaps — relaunches Zug. The silent
/// installer relaunches Zug itself, so it is not started twice.
///
/// Strictly dry-run gated: lab/tests record the `UpdateInstall` intent and
/// spawn no helper process.
pub fn launch_update_helper(prepared: &PreparedUpdate) -> Result<(), String> {
    // Fail closed: an asset that no `SHA256SUMS.txt` vouched for is never
    // executed or swapped in. A dry-run intent is still recorded below.
    if !prepared.dry_run && !prepared.checksum_verified {
        return Err(format!(
            "refusing to install the unverified update asset {} (no SHA-256 match)",
            path_file_name(&prepared.path)
        ));
    }
    let current_exe =
        std::env::current_exe().map_err(|err| format!("current executable: {err}"))?;
    let script = update_apply_script(&current_exe, &prepared.path, prepared.kind);
    if zug_platform::skip_if_dry_run(
        "UpdateInstall",
        format!(
            "kind={:?} asset={} exe={} (dry-run: no swap helper spawned)",
            prepared.kind,
            path_file_name(&prepared.path),
            path_file_name(&current_exe)
        ),
    ) {
        return Ok(());
    }
    #[cfg(not(windows))]
    return Err("in-app self-update is Windows-only".to_owned());
    #[cfg(windows)]
    {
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
            .map(|_child| ())
            .map_err(|err| format!("spawn update helper: {err}"))
    }
}

/// `zug.exe.bak` next to the running binary: the swap's undo file.
fn update_backup_path(current_exe: &Path) -> PathBuf {
    sibling_with_suffix(current_exe, UPDATE_BACKUP_SUFFIX)
}

/// `exe`'s path with `suffix` appended to its file name.
fn sibling_with_suffix(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "zug.exe".into());
    name.push(suffix);
    exe.with_file_name(name)
}

/// Restores `zug.exe.bak` over the running binary after a crash-at-start.
///
/// A swap helper replaced `zug.exe`, the new build died before it proved
/// healthy, and this launch is the detector. Windows refuses to overwrite a
/// mapped image in place, but it does allow *renaming* one, so the restore is
/// ordered to never leave the install without a binary:
///
/// 1. copy the backup to a staging file (proves a complete copy exists),
/// 2. rename the running image aside,
/// 3. copy the staging file into place; on failure move the original back.
///
/// Best-effort by design: the caller keeps running either way, and the
/// restored build is what the next launch starts. Dry-run gated, so lab and
/// tests never touch `zug.exe`.
pub fn restore_backup_after_crash_at_start() -> Result<String, String> {
    let current_exe =
        std::env::current_exe().map_err(|err| format!("current executable: {err}"))?;
    restore_backup_for_exe(&current_exe)
}

/// [`restore_backup_after_crash_at_start`] for an explicit binary (tests use a
/// temp dir, so the helpers below are exercised without touching a real one).
fn restore_backup_for_exe(current_exe: &Path) -> Result<String, String> {
    let backup = update_backup_path(current_exe);
    if !backup.is_file() {
        return Err(format!(
            "no rollback backup {} (nothing was ever swapped)",
            path_file_name(&backup)
        ));
    }
    if zug_platform::skip_if_dry_run(
        "RollbackRestore",
        format!(
            "backup={} exe={} (dry-run: no file swapped)",
            path_file_name(&backup),
            path_file_name(current_exe)
        ),
    ) {
        return Ok(format!(
            "dry-run: would restore {} over {}",
            path_file_name(&backup),
            path_file_name(current_exe)
        ));
    }
    let stamp = std::process::id();
    sweep_crash_copies(current_exe);
    let crashed = sibling_with_suffix(current_exe, &format!(".crashed-{stamp}"));
    let staging = sibling_with_suffix(current_exe, &format!(".restore-{stamp}"));
    std::fs::copy(&backup, &staging).map_err(|err| format!("stage the backup: {err}"))?;
    if let Err(err) = std::fs::rename(current_exe, &crashed) {
        std::fs::remove_file(&staging).ok();
        return Err(format!("move the running binary aside: {err}"));
    }
    match std::fs::copy(&staging, current_exe) {
        Ok(_) => {
            std::fs::remove_file(&staging).ok();
            // Fails while this process still maps the crashed image; the next
            // launch's sweep removes it.
            std::fs::remove_file(&crashed).ok();
            Ok(format!(
                "restored {} over {}",
                path_file_name(&backup),
                path_file_name(current_exe)
            ))
        }
        Err(err) => {
            // Never strand the install: put the original image back.
            std::fs::remove_file(current_exe).ok();
            std::fs::rename(&crashed, current_exe).ok();
            std::fs::remove_file(&staging).ok();
            Err(format!("copy the backup into place: {err}"))
        }
    }
}

/// Removes `<exe>.crashed-<pid>` copies an earlier rollback could not delete.
fn sweep_crash_copies(current_exe: &Path) {
    let Some(dir) = current_exe.parent() else {
        return;
    };
    let Some(prefix) = current_exe
        .file_name()
        .map(|name| format!("{}.crashed-", name.to_string_lossy()))
    else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if name.starts_with(&prefix) {
                std::fs::remove_file(entry.path()).ok();
            }
        }
    }
}

/// The PowerShell the hidden swap helper runs.
///
/// Structure: wait for this process to exit → `Unblock-File` the download
/// (Mark-of-the-Web would otherwise get the installer or the new binary
/// blocked) → back up the current binary → install → relaunch when the payload
/// does not relaunch itself.
///
/// All of it sits in `try`/`catch`, and every kind (installer included) takes
/// the `zug.exe.bak` backup first. The catch restores the backup over `$exe`
/// *unconditionally* — not only when the binary is missing — because
/// `Copy-Item -Force` truncates the destination in place: a mid-copy failure
/// (disk full, AV lock, killed helper) leaves a corrupt `zug.exe` that exists,
/// and the old `-not (Test-Path $exe)` guard would happily relaunch it.
fn update_apply_script(current_exe: &Path, downloaded: &Path, kind: WindowsAssetKind) -> String {
    let exe = ps_quote(&current_exe.display().to_string());
    let asset = ps_quote(&downloaded.display().to_string());
    let backup = ps_quote(&update_backup_path(current_exe).display().to_string());
    let log = ps_quote(
        &downloaded
            .with_file_name(UPDATE_LOG_NAME)
            .display()
            .to_string(),
    );
    // Every kind copies the binary that is about to be replaced, so the catch
    // below always has a build to go back to.
    let backup_step = format!(
        "if (Test-Path -LiteralPath $exe) {{ Copy-Item -LiteralPath $exe -Destination {backup} -Force }}; "
    );
    let install = match kind {
        WindowsAssetKind::Installer => format!(
            "{backup_step}\
             $proc = Start-Process -FilePath {asset} -ArgumentList '/S' -Wait -PassThru; \
             if ($null -eq $proc -or $proc.ExitCode -ne 0) {{ \
                 $code = if ($null -eq $proc) {{ 'unknown' }} else {{ $proc.ExitCode }}; \
                 throw \"installer exited with code $code\" \
             }}"
        ),
        // A fresh random directory per run: a predictable `%TEMP%` path could
        // be pre-created (or replaced by a junction) by another process, and
        // `Remove-Item -Recurse -Force` on it would then delete their target.
        // The binary that gets swapped in is the archive-root `zug.exe` only —
        // never "first recursive match in filesystem order".
        WindowsAssetKind::PortableZip => format!(
            "$extract = Join-Path $env:TEMP ('zug-update-' + [guid]::NewGuid().ToString('N')); \
             Expand-Archive -LiteralPath {asset} -DestinationPath $extract -Force; \
             $new = Join-Path $extract 'zug.exe'; \
             if (-not (Test-Path -LiteralPath $new -PathType Leaf)) {{ throw 'zug.exe missing from the portable archive root' }}; \
             {backup_step}Copy-Item -LiteralPath $new -Destination $exe -Force; \
             Remove-Item -LiteralPath $extract -Recurse -Force -ErrorAction SilentlyContinue"
        ),
        WindowsAssetKind::RawExe => format!(
            "{backup_step}Copy-Item -LiteralPath {asset} -Destination $exe -Force"
        ),
    };
    // `zug-setup.exe /S` already relaunches Zug after installing, so only the
    // in-place zip/exe swaps relaunch here; a second start would race the
    // installer's own launch on the single-instance lock.
    let relaunch = match kind {
        WindowsAssetKind::Installer => String::new(),
        WindowsAssetKind::PortableZip | WindowsAssetKind::RawExe => {
            "Unblock-File -LiteralPath $exe -ErrorAction SilentlyContinue; \
             if (Test-Path -LiteralPath $exe) { Start-Process -FilePath $exe }"
                .to_string()
        }
    };
    let pid = std::process::id();
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $exe = {exe}; \
         try {{ \
           Wait-Process -Id {pid} -Timeout 10 -ErrorAction SilentlyContinue; \
           Start-Sleep -Milliseconds {grace}; \
           Unblock-File -LiteralPath {asset} -ErrorAction SilentlyContinue; \
           {install}; \
           {relaunch} \
         }} catch {{ \
           Add-Content -LiteralPath {log} -Value ('zug update failed: ' + $_.Exception.Message) -ErrorAction SilentlyContinue; \
           if (Test-Path -LiteralPath {backup}) {{ Copy-Item -LiteralPath {backup} -Destination $exe -Force -ErrorAction SilentlyContinue }}; \
           if (Test-Path -LiteralPath $exe) {{ Start-Process -FilePath $exe }}; \
           exit 1 \
         }}",
        grace = UPDATE_EXIT_GRACE_MS
    )
}

// --- SHA-256 (FIPS 180-4) --------------------------------------------------
//
// The updater has to prove a download before running it and must not add a
// dependency for that (`sha2` is only a transitive dependency today), so the
// digest is computed here: ~80 lines, exercised by the published test vectors.

/// Round constants: the first 32 bits of the fractional parts of the cube
/// roots of the first 64 primes.
const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// The SHA-256 initial hash value (fractional parts of the square roots of
/// the first 8 primes).
const SHA256_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// Streaming SHA-256 state.
struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    buffered: usize,
    len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: SHA256_IV,
            block: [0u8; 64],
            buffered: 0,
            len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.block[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered == 64 {
                sha256_compress(&mut self.state, &self.block);
                self.buffered = 0;
            }
        }
        let (blocks, rest) = data.as_chunks::<64>();
        for block in blocks {
            sha256_compress(&mut self.state, block);
        }
        self.block[..rest.len()].copy_from_slice(rest);
        self.buffered = rest.len();
    }

    fn finish(mut self) -> [u8; 32] {
        let bits = self.len.wrapping_mul(8);
        let mut tail = [0u8; 72];
        tail[0] = 0x80;
        // Pad to 56 bytes modulo 64, then append the 64-bit big-endian length.
        let pad = if self.buffered < 56 {
            56 - self.buffered
        } else {
            120 - self.buffered
        };
        tail[pad..pad + 8].copy_from_slice(&bits.to_be_bytes());
        // `update` must not count the padding as message bytes.
        self.update(&tail[..pad + 8]);
        debug_assert_eq!(self.buffered, 0);
        let mut out = [0u8; 32];
        for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *chunk = word.to_be_bytes();
        }
        out
    }
}

/// One SHA-256 compression round over a 64-byte block.
fn sha256_compress(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for (word, chunk) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*chunk);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (round, word) in w.iter().enumerate() {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[round])
            .wrapping_add(*word);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(value);
    }
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finish()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Lowercase hex SHA-256 of the file at `path` (streamed, 64 KiB at a time).
pub fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read as _;

    let mut file = std::fs::File::open(path).map_err(|err| format!("open for SHA-256: {err}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|err| format!("read for SHA-256: {err}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finish()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Finds the SHA-256 `SHA256SUMS.txt` records for `asset_name`.
///
/// Accepts the `sha256sum` format (`<64 hex>  <name>`, `*<name>` for binary
/// mode, `#` comments, CRLF or LF) and returns the lowercase digest. A line
/// with a digest that is not 64 hex characters never matches.
pub fn parse_sha256sums(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(digest), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name.trim_start_matches('*') != asset_name {
            continue;
        }
        if digest.len() == 64 && digest.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

/// Quotes `value` as a PowerShell single-quoted literal (the only escaping a
/// single-quoted string needs is `'` → `''`).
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
    fn log_safe_subjects_strip_paths_and_url_secrets() {
        assert_eq!(
            path_file_name(Path::new(r"C:\Users\alice\Zug\zug.exe")),
            "zug.exe"
        );
        assert_eq!(
            url_host_for_log("https://github.com/owner/repo"),
            "github.com"
        );
        assert_eq!(
            url_host_for_log("https://user:hunter2@github.com/owner/repo?token=x#frag"),
            "github.com"
        );
        assert_eq!(url_host_for_log(""), "[invalid-url]");
        assert_eq!(url_host_for_log("not a url"), "not a url");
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
        // The evidence log names the marker file, never its full path
        // (which would leak the account/profile directory).
        let marker_text = marker.to_string_lossy();
        assert!(
            zug_platform::log()
                .entries()
                .iter()
                .all(|entry| !entry.detail.contains(marker_text.as_ref())),
            "marker path leaked into the evidence log"
        );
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
        assert!(
            info.installable(),
            "a Setup.exe release must be installable"
        );
        assert!(
            info.checksums_url.is_none(),
            "no SHA256SUMS.txt in the fixture"
        );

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
        assert!(
            !info.installable(),
            "a release with no Windows payload must never be staged"
        );
    }

    #[test]
    fn github_release_remembers_its_checksum_manifest() {
        let body = r#"{
          "tag_name": "v0.2.0",
          "html_url": "https://github.com/a/b",
          "assets": [
            {"name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/SHA256SUMS.txt"},
            {"name": "Zug-v0.2.0-win64-portable.zip", "browser_download_url": "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/portable.zip"}
          ]
        }"#;
        let info = parse_release(body, "0.1.0").expect("manifest");
        assert_eq!(
            info.checksums_url.as_deref(),
            Some(
                "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/SHA256SUMS.txt"
            )
        );
        // The manifest is never mistaken for an installable payload.
        assert_eq!(
            info.asset_name.as_deref(),
            Some("Zug-v0.2.0-win64-portable.zip")
        );
        assert!(WindowsAssetKind::of("SHA256SUMS.txt").is_none());
    }

    #[test]
    fn install_kind_detection_keeps_portable_copies_portable() {
        let local = Path::new(r"C:\Users\me\AppData\Local");
        let per_user = local.join("Programs").join("Zug").join("zug.exe");
        assert_eq!(
            InstallKind::classify(&per_user, Some(local)),
            InstallKind::PerUser
        );
        // NTFS is case-insensitive, so a differently cased path is the same
        // install and must still get the silent installer.
        assert_eq!(
            InstallKind::classify(
                Path::new(r"c:\users\ME\appdata\local\programs\zug\ZUG.EXE"),
                Some(local)
            ),
            InstallKind::PerUser
        );
        for portable in [
            Path::new(r"C:\Users\me\Downloads\Zug\zug.exe"),
            Path::new(r"C:\Users\me\AppData\Local\Programs\Zugger\zug.exe"),
            Path::new(r"C:\DEV\Zug-Launcher\target\release\zug.exe"),
            // The install directory itself is not a binary inside it.
            Path::new(r"C:\Users\me\AppData\Local\Programs\Zug"),
        ] {
            assert_eq!(
                InstallKind::classify(portable, Some(local)),
                InstallKind::Portable,
                "{portable:?}"
            );
        }
        // No `%LOCALAPPDATA%`: nothing can be a per-user install.
        assert_eq!(
            InstallKind::classify(&per_user, None),
            InstallKind::Portable
        );
        assert!(InstallKind::default() == InstallKind::PerUser);
    }

    #[test]
    fn portable_installs_never_pick_the_setup_exe() {
        let asset = |name: &str| GithubAsset {
            name: name.to_owned(),
            download_url: "https://github.com/a/b".to_owned(),
        };
        let full = vec![
            asset("zug.exe"),
            asset("Zug-v0.2.0-win64-portable.zip"),
            asset("Zug-Setup-v0.2.0-win64.exe"),
        ];
        assert_eq!(
            select_windows_asset_for(&full, InstallKind::PerUser).map(|a| a.name.as_str()),
            Some("Zug-Setup-v0.2.0-win64.exe")
        );
        assert_eq!(
            select_windows_asset_for(&full, InstallKind::Portable).map(|a| a.name.as_str()),
            Some("Zug-v0.2.0-win64-portable.zip")
        );
        assert_eq!(
            select_windows_asset_for(&full[..1], InstallKind::Portable).map(|a| a.name.as_str()),
            Some("zug.exe")
        );
        // An installer-only release is not installable from a portable copy.
        assert!(select_windows_asset_for(&full[2..], InstallKind::Portable).is_none());
        let info = parse_release_for(&release_json("v0.2.0"), "0.1.0", InstallKind::Portable)
            .expect("manifest");
        assert_eq!(
            info.asset_name.as_deref(),
            Some("Zug-v0.2.0-win64-portable.zip")
        );
        assert!(info.installable());
    }

    #[test]
    fn sha256_matches_the_published_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"The quick brown fox jumps over the lazy dog"),
            "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592"
        );
        // Multi-block input: one million 'a' bytes.
        let ones = vec![b'a'; 1_000_000];
        assert_eq!(
            sha256_hex(&ones),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha256_file_matches_the_in_memory_digest() {
        let path = std::env::temp_dir().join(format!(
            "zug-sha256-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        // Not block-aligned, so the streaming buffer is exercised.
        let bytes: Vec<u8> = (0..200_000u32).map(|value| (value % 251) as u8).collect();
        std::fs::write(&path, &bytes).expect("write fixture");
        assert_eq!(
            sha256_file(&path).expect("digest"),
            sha256_hex(&bytes),
            "streamed digest must equal the one-shot one"
        );
        std::fs::remove_file(&path).ok();
        assert!(sha256_file(&path).is_err(), "missing file must be an error");
    }

    #[test]
    fn sha256sums_lines_are_parsed_strictly() {
        let sums = "# released 2026-02-01\r\n\n\
            e432d20f3ae175ad66d449c08abf896b04ceaeba281186ed545f1ad4833e8df0  Zug-v0.2.0-win64-portable.zip\r\n\
            E432D20F3AE175AD66D449C08ABF896B04CEAEBA281186ED545F1AD4833E8DF0 *zug.exe\r\n\
            not-a-digest  Zug-Setup-v0.2.0-win64.exe\r\n";
        assert_eq!(
            parse_sha256sums(sums, "Zug-v0.2.0-win64-portable.zip").as_deref(),
            Some("e432d20f3ae175ad66d449c08abf896b04ceaeba281186ed545f1ad4833e8df0")
        );
        // Binary-mode `*` marker, uppercase digest, normalised to lowercase.
        assert_eq!(
            parse_sha256sums(sums, "zug.exe").as_deref(),
            Some("e432d20f3ae175ad66d449c08abf896b04ceaeba281186ed545f1ad4833e8df0")
        );
        // A line whose digest is not 64 hex characters never matches.
        assert!(parse_sha256sums(sums, "Zug-Setup-v0.2.0-win64.exe").is_none());
        assert!(parse_sha256sums(sums, "evil.exe").is_none());
        assert!(parse_sha256sums("", "zug.exe").is_none());
    }

    #[test]
    fn prepare_update_is_dry_run_gated_and_returns_a_typed_asset() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        zug_platform::set_lab_mode(true);
        let info = GithubUpdateInfo {
            download_url: Some(
                "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/Zug-v0.2.0-win64-portable.zip"
                    .to_owned(),
            ),
            asset_name: Some("Zug-v0.2.0-win64-portable.zip".to_owned()),
            checksums_url: Some(
                "https://github.com/killianmiles27/Zug-Launcher/releases/download/v0.2.0/SHA256SUMS.txt"
                    .to_owned(),
            ),
            ..GithubUpdateInfo::dry_run_current()
        };
        let prepared = prepare_update(&info).expect("dry-run prepare");
        assert!(prepared.dry_run);
        assert_eq!(prepared.kind, WindowsAssetKind::PortableZip);
        assert!(prepared.sha256.is_none());
        assert!(!prepared.checksum_verified);
        assert!(prepared.path.ends_with("Zug-v0.2.0-win64-portable.zip"));
        assert!(!prepared.path.exists(), "dry-run wrote a file");
        // An unsafe asset is rejected before any download gate.
        let traversal = GithubUpdateInfo {
            asset_name: Some("../../evil.exe".to_owned()),
            ..info.clone()
        };
        assert!(prepare_update(&traversal).is_err());
        zug_platform::set_lab_mode(prior_flag);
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
            if entry.api.starts_with("Http") || entry.api == "UpdateInstall" {
                sink.lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .push(entry.clone());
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

        let entries = captured.lock().unwrap_or_else(|err| err.into_inner());
        let kinds: Vec<&str> = entries.iter().map(|entry| entry.api.as_str()).collect();
        assert_eq!(
            kinds,
            vec!["HttpGet", "HttpDownload", "UpdateInstall"],
            "{entries:?}"
        );
        // Evidence details carry hosts and basenames only: no repo URL
        // path, no download URL, no absolute asset/exe path.
        assert!(entries[0].detail.contains("api.github.com"), "{entries:?}");
        assert!(
            entries[0]
                .detail
                .ends_with("(GitHub latest release, dry-run: no request sent)"),
            "{entries:?}"
        );
        assert!(!entries[0].detail.contains("killianmiles27"), "{entries:?}");
        assert!(
            entries[1].detail.contains("dry-run: nothing downloaded"),
            "{entries:?}"
        );
        assert!(
            !entries[1].detail.contains("github.com"),
            "download URL leaked: {entries:?}"
        );
        // Nothing may execute, but the swap helper's intent is recorded.
        assert!(
            entries[2].detail.contains("no swap helper spawned"),
            "{entries:?}"
        );
        assert!(
            entries
                .iter()
                .all(|entry| !entry.detail.contains(":\\") && !entry.detail.contains(":/")),
            "absolute path leaked: {entries:?}"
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
        // `zug-setup /S` relaunches Zug itself: the helper must not start a
        // second instance (only the catch's recovery relaunch may appear).
        assert_eq!(
            installer.matches("Start-Process -FilePath $exe").count(),
            1,
            "{installer}"
        );
        assert!(
            installer.contains(r"'C:\Users\me\AppData\Local\Programs\Zug\zug.exe'"),
            "{installer}"
        );
        // The installer takes the undo copy *before* it runs too, so its catch
        // never has to relaunch whatever partial binary the installer left.
        assert!(
            installer.contains(r"Copy-Item -LiteralPath $exe -Destination 'C:\Users\me\AppData\Local\Programs\Zug\zug.exe.bak' -Force }; $proc = Start-Process"),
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
        // The extract dir is unique per run and the swapped binary is the
        // archive-root `zug.exe`, never "first recursive match".
        assert!(
            portable.contains("[guid]::NewGuid().ToString('N')"),
            "{portable}"
        );
        assert!(!portable.contains("'zug-update-extract'"), "{portable}");
        assert!(
            portable.contains("Join-Path $extract 'zug.exe'"),
            "{portable}"
        );
        assert!(!portable.contains("Get-ChildItem"), "{portable}");
        assert!(!portable.contains("-Recurse -Filter"), "{portable}");
        assert!(
            portable.contains("Copy-Item -LiteralPath $new -Destination $exe -Force"),
            "{portable}"
        );
        // The in-place swap backs the binary up first and relaunches after.
        assert!(
            portable.contains(r"Copy-Item -LiteralPath $exe -Destination 'C:\Users\me\AppData\Local\Programs\Zug\zug.exe.bak' -Force"),
            "{portable}"
        );
        // One relaunch in `try` (after swap) and one in `catch` (after rollback).
        assert_eq!(
            portable.matches("Start-Process -FilePath $exe").count(),
            2,
            "{portable}"
        );

        let raw = update_apply_script(exe, &downloads.join("zug.exe"), WindowsAssetKind::RawExe);
        assert!(
            raw.contains(r"Copy-Item -LiteralPath 'C:\Temp\zug-updates\zug.exe' -Destination"),
            "{raw}"
        );
        assert!(!raw.contains("Expand-Archive"), "{raw}");
    }

    /// A failed update must never strand the user: every helper is wrapped in
    /// `try`/`catch`, clears Mark-of-the-Web, keeps `zug.exe.bak`, and the
    /// catch restores the backup and relaunches whatever binary is left.
    #[test]
    fn update_apply_script_recovers_from_a_failed_swap() {
        let exe = Path::new(r"C:\Users\me\AppData\Local\Programs\Zug\zug.exe");
        let downloads = Path::new(r"C:\Temp\zug-updates");
        for (kind, name) in [
            (WindowsAssetKind::Installer, "Zug-Setup-v0.2.0-win64.exe"),
            (
                WindowsAssetKind::PortableZip,
                "Zug-v0.2.0-win64-portable.zip",
            ),
            (WindowsAssetKind::RawExe, "zug.exe"),
        ] {
            let script = update_apply_script(exe, &downloads.join(name), kind);
            assert!(
                script.starts_with("$ErrorActionPreference = 'Stop'"),
                "{script}"
            );
            assert!(script.contains("try {"), "{kind:?}: {script}");
            assert!(script.contains("} catch {"), "{kind:?}: {script}");
            assert!(script.contains("exit 1"), "{kind:?}: {script}");
            // Mark-of-the-Web on the download (and on the new binary).
            assert!(
                script.contains(&format!(
                    "Unblock-File -LiteralPath '{}",
                    downloads.join(name).display()
                )),
                "{kind:?}: {script}"
            );
            // The undo file, the log and the backup restore.
            assert!(
                script.contains(r"'C:\Users\me\AppData\Local\Programs\Zug\zug.exe.bak'"),
                "{kind:?}: {script}"
            );
            assert!(
                script.contains(r"Add-Content -LiteralPath 'C:\Temp\zug-updates\update.log'"),
                "{kind:?}: {script}"
            );
            // The catch restores the backup *over* the binary, whatever state
            // a truncated `Copy-Item -Force` left it in (the old guard also
            // required the binary to be missing, so a corrupt one was
            // relaunched instead of rolled back).
            let restore = r"if (Test-Path -LiteralPath 'C:\Users\me\AppData\Local\Programs\Zug\zug.exe.bak') { Copy-Item -LiteralPath 'C:\Users\me\AppData\Local\Programs\Zug\zug.exe.bak' -Destination $exe -Force";
            assert!(script.contains(restore), "{kind:?}: {script}");
            assert!(
                !script.contains("-and -not (Test-Path -LiteralPath $exe)"),
                "{kind:?}: {script}"
            );
            // It waits for this exact process before touching the binary.
            assert!(
                script.contains(&format!(
                    "Wait-Process -Id {} -Timeout 10",
                    std::process::id()
                )),
                "{kind:?}: {script}"
            );
        }
    }

    #[test]
    fn backup_path_sits_next_to_the_binary() {
        assert_eq!(
            update_backup_path(Path::new(r"C:\Apps\Zug\zug.exe")),
            PathBuf::from(r"C:\Apps\Zug\zug.exe.bak")
        );
        assert_eq!(
            sibling_with_suffix(Path::new(r"C:\Apps\Zug\zug.exe"), ".crashed-7"),
            PathBuf::from(r"C:\Apps\Zug\zug.exe.crashed-7")
        );
        assert_eq!(
            update_backup_path(Path::new(r"C:\Apps\Zug\Zug-0.3.0.exe")),
            PathBuf::from(r"C:\Apps\Zug\Zug-0.3.0.exe.bak")
        );
        assert_eq!(
            ps_quote(r"C:\it's here\zug.exe"),
            r"'C:\it''s here\zug.exe'"
        );
    }

    /// The download cannot be hijacked by a planted `curl.exe`, and a redirect
    /// cannot downgrade the asset to plain http.
    #[test]
    fn curl_is_the_system32_binary_and_refuses_non_tls_redirects() {
        assert_eq!(
            system32_curl_in(Path::new(r"C:\Windows")),
            PathBuf::from(r"C:\Windows\System32\curl.exe")
        );
        let resolved = system_curl_path();
        assert!(resolved.is_absolute(), "{}", resolved.display());
        assert_eq!(
            resolved.file_name().and_then(|name| name.to_str()),
            Some("curl.exe")
        );
        assert_eq!(
            resolved
                .parent()
                .and_then(|dir| dir.file_name())
                .and_then(|name| name.to_str()),
            Some("System32"),
            "a bare `curl` would search the exe/install dir before System32"
        );
        let command = curl_command(30);
        assert_eq!(command.get_program(), resolved.as_os_str());
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let index = args
            .iter()
            .position(|arg| arg == "--proto-redir")
            .expect("--proto-redir must pin redirect hops");
        assert_eq!(args.get(index + 1).map(String::as_str), Some("=https"));
        assert!(args.contains(&"--proto".to_string()), "{args:?}");
        // `--proto` only covers the first hop; both pins must be present.
        assert_eq!(args.iter().filter(|arg| *arg == "=https").count(), 2);
    }

    /// A plain-http feed can carry the install payload, so it is refused.
    #[test]
    fn velopack_feed_rejects_plain_http() {
        for bad in [
            "http://github.com/killianmiles27/Zug-Launcher",
            "ftp://example.invalid/zug",
            "",
            "   ",
        ] {
            let transport = VelopackTransport::new(bad, UpdatePolicy::default());
            assert!(
                transport.build_manager(UpdateChannel::Stable).is_err(),
                "{bad:?} must not become an update source"
            );
        }
    }

    /// No `SHA256SUMS.txt` match means no install: the helper is not launched.
    #[test]
    fn unverified_downloads_are_never_launched() {
        let prepared = PreparedUpdate {
            path: std::env::temp_dir().join("zug-unverified-update.exe"),
            kind: WindowsAssetKind::RawExe,
            sha256: None,
            checksum_verified: false,
            dry_run: false,
        };
        let err = launch_update_helper(&prepared).expect_err("an unverified asset must be refused");
        assert!(err.contains("unverified"), "{err}");
        assert!(err.contains("zug-unverified-update.exe"), "{err}");
    }

    /// A detected crash-at-start only ever rolls back to a real backup, and it
    /// never swaps files in dry-run/lab.
    #[test]
    fn startup_rollback_needs_a_backup_and_is_dry_run_gated() {
        let _guard = crate::lab::lab_test_guard();
        let prior_env = std::env::var_os(zug_platform::LAB_ENV).is_some();
        let prior_flag = zug_platform::lab_mode() && !prior_env;
        let dir = std::env::temp_dir().join(format!(
            "zug-rollback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let exe = dir.join("zug.exe");
        std::fs::write(&exe, b"crashed build").expect("write exe");

        // No `zug.exe.bak`: nothing is swapped and the caller just logs it.
        let err = restore_backup_for_exe(&exe).expect_err("no backup means no rollback");
        assert!(err.contains("no rollback backup"), "{err}");
        assert_eq!(std::fs::read(&exe).expect("exe"), b"crashed build");

        std::fs::write(dir.join("zug.exe.bak"), b"good build").expect("write backup");
        zug_platform::set_lab_mode(true);
        let detail = restore_backup_for_exe(&exe).expect("dry-run restore");
        assert!(detail.contains("dry-run"), "{detail}");
        assert_eq!(
            std::fs::read(&exe).expect("exe"),
            b"crashed build",
            "dry-run must not swap the binary"
        );
        assert!(
            !dir.read_dir()
                .expect("listing")
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().contains(".crashed-")),
            "dry-run must not rename the binary"
        );
        zug_platform::set_lab_mode(prior_flag);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
