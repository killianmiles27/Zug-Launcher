//! Update state, transport boundary and the Velopack adapter.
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
}
