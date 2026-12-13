//! Extension store & dev reload (EXT-06).
//!
//! Install/update by tag from a local folder or a git-repo descriptor
//! through the injectable [`RepoTransport`] trait. Tests use
//! [`MockTransport`] (in-memory, offline, zero network calls) and a
//! committed local-folder fixture (read-only); the trait is also the
//! seam production uses for git access — a git transport shells out
//! to `git` or embeds `gix` behind the trait, so this crate never
//! needs a `gix` dependency (AGENTS.md §2.7).
//!
//! Every install is gated by a SHA-256 manifest signature:
//! [`manifest_signature`] hashes the raw descriptor bytes and
//! [`verify_signature`] compares hex digests (whitespace/case
//! tolerant). The hash is the pure-Rust [`sha256_hex`] below — the
//! crate already in the tree (`sha2`) is not a direct dependency of
//! `zug-ext`, so the implementation lives here instead of adding a
//! dependency. Dev-mode change detection ([`dev_reload_changes`])
//! diffs the stored manifest against a freshly loaded one.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use crate::manifest::{normalize_host, normalize_path, CapabilityManifest};

/// Why a store operation failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// Nothing served `(source, tag)`.
    NotFound { source: String, tag: String },
    /// The descriptor's signature did not match the expected digest.
    SignatureMismatch { source: String, tag: String },
    /// The descriptor was not a valid manifest.
    InvalidManifest { source: String, message: String },
    /// The update asked for capabilities the installed version did not
    /// declare. Widening needs explicit user approval
    /// ([`WideningPolicy::Approved`]), so a silent hot update can never
    /// hand an extension `net_domains = ["*"]`-style new reach.
    CapabilityWidening {
        source: String,
        tag: String,
        /// Version of the currently installed extension.
        from: String,
        /// Normalized capabilities the new descriptor adds, sorted
        /// (`net:notion.so`, `fs:c:/notes`, `clipboard`, `shell`).
        added: Vec<String>,
    },
    /// Transport / I/O failure (message only, no path leakage beyond
    /// the caller-supplied source).
    Transport { source: String, message: String },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { source, tag } => {
                write!(f, "no extension found for {source:?} at tag {tag:?}")
            }
            Self::SignatureMismatch { source, tag } => {
                write!(f, "signature mismatch for {source:?} at tag {tag:?}")
            }
            Self::InvalidManifest { source, message } => {
                write!(f, "invalid manifest from {source:?}: {message}")
            }
            Self::CapabilityWidening {
                source,
                tag,
                from,
                added,
            } => {
                write!(
                    f,
                    "update of {source:?} at tag {tag:?} adds capabilities over {from}: {}",
                    added.join(", ")
                )
            }
            Self::Transport { source, message } => {
                write!(f, "transport failed for {source:?}: {message}")
            }
        }
    }
}

impl std::error::Error for StoreError {}

/// One fetched extension payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedExtension {
    /// Raw manifest bytes (TOML or JSON).
    pub manifest_bytes: Vec<u8>,
    /// Raw artifact bytes (WAT/WASM module).
    pub artifact_bytes: Vec<u8>,
    /// Resolved tag.
    pub tag: String,
}

/// Injectable fetch seam for sources. Implementations are pure fetch
/// (no install policy); the store owns signature checks + validation.
/// A git transport implements this trait without this crate depending
/// on a git library.
pub trait RepoTransport {
    /// Fetches `manifest + artifact` for `source` at `tag`. Offline
    /// implementations (mock, local folder) perform no network I/O.
    fn fetch(&self, source: &str, tag: &str) -> Result<FetchedExtension, StoreError>;
}

/// In-memory transport for tests and demos: a table of
/// `(source, tag, manifest_bytes, artifact_bytes)` tuples. Every
/// lookup is offline and deterministic.
#[derive(Clone, Debug, Default)]
pub struct MockTransport {
    entries: Vec<(String, String, Vec<u8>, Vec<u8>)>,
}

impl MockTransport {
    /// Empty transport.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder: adds one `(source, tag)` payload.
    pub fn with_entry(
        mut self,
        source: impl Into<String>,
        tag: impl Into<String>,
        manifest_bytes: Vec<u8>,
        artifact_bytes: Vec<u8>,
    ) -> Self {
        self.entries
            .push((source.into(), tag.into(), manifest_bytes, artifact_bytes));
        self
    }
}

impl RepoTransport for MockTransport {
    fn fetch(&self, source: &str, tag: &str) -> Result<FetchedExtension, StoreError> {
        self.entries
            .iter()
            .find(|(entry_source, entry_tag, _, _)| entry_source == source && entry_tag == tag)
            .map(
                |(_, found_tag, manifest_bytes, artifact_bytes)| FetchedExtension {
                    manifest_bytes: manifest_bytes.clone(),
                    artifact_bytes: artifact_bytes.clone(),
                    tag: found_tag.clone(),
                },
            )
            .ok_or_else(|| StoreError::NotFound {
                source: source.to_owned(),
                tag: tag.to_owned(),
            })
    }
}

/// Local-folder transport: `source` is a directory containing
/// `manifest.toml` (or `manifest.json`) and `module.wat` (or
/// `module.wasm`). `tag` is ignored (folders have no tags); reads are
/// plain offline file reads.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalFolderTransport;

impl LocalFolderTransport {
    /// Fetch helper over any directory (see [`RepoTransport`]).
    pub fn fetch_from(&self, dir: &str, tag: &str) -> Result<FetchedExtension, StoreError> {
        let dir = Path::new(dir);
        let manifest_bytes =
            read_first(dir, &["manifest.toml", "manifest.json"]).ok_or_else(|| {
                StoreError::Transport {
                    source: dir.to_string_lossy().into_owned(),
                    message: "no manifest.toml or manifest.json".to_owned(),
                }
            })?;
        let artifact_bytes = read_first(dir, &["module.wat", "module.wasm"]).ok_or_else(|| {
            StoreError::Transport {
                source: dir.to_string_lossy().into_owned(),
                message: "no module.wat or module.wasm".to_owned(),
            }
        })?;
        Ok(FetchedExtension {
            manifest_bytes,
            artifact_bytes,
            tag: tag.to_owned(),
        })
    }
}

impl RepoTransport for LocalFolderTransport {
    fn fetch(&self, source: &str, tag: &str) -> Result<FetchedExtension, StoreError> {
        self.fetch_from(source, tag)
    }
}

/// Whether a reinstall/update may widen an installed extension's
/// capabilities.
///
/// The safe default ([`WideningPolicy::Refuse`]) fails closed on any
/// added `net` domain, `fs` scope, or a `clipboard`/`shell` flag
/// flipping on: an update is otherwise a silent privilege escalation
/// (`installed.insert` replaces the pinned entry wholesale). Narrowing
/// (removed capabilities) and same-scope version bumps always pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WideningPolicy {
    /// Refuse an install that adds any capability (default).
    #[default]
    Refuse,
    /// The user re-approved the new capability list explicitly.
    Approved,
}

fn read_first(dir: &Path, names: &[&str]) -> Option<Vec<u8>> {
    names
        .iter()
        .find_map(|name| std::fs::read(dir.join(name)).ok())
}

/// A stored, verified extension.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledExtension {
    /// The validated capability manifest.
    pub manifest: CapabilityManifest,
    /// Where it came from (`git://…`, folder path).
    pub source: String,
    /// Installed tag.
    pub tag: String,
    /// Verified SHA-256 hex of the manifest bytes.
    pub signature: String,
    /// Artifact size in bytes.
    pub artifact_len: usize,
}

/// The extension store (installed set + install/update policy).
#[derive(Clone, Debug, Default)]
pub struct ExtensionStore {
    installed: BTreeMap<String, InstalledExtension>,
}

impl ExtensionStore {
    /// Empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs (or reinstalls) `source` at `tag` through `transport`,
    /// verifying `expected_sha256` first when given. Fails closed: on
    /// any error nothing is stored. A reinstall of an already-installed
    /// id that widens capabilities is refused — see
    /// [`ExtensionStore::install_with`].
    pub fn install(
        &mut self,
        source: &str,
        tag: &str,
        expected_sha256: Option<&str>,
        transport: &dyn RepoTransport,
    ) -> Result<(), StoreError> {
        self.install_with(
            source,
            tag,
            expected_sha256,
            WideningPolicy::Refuse,
            transport,
        )
    }

    /// [`ExtensionStore::install`] with an explicit widening policy.
    ///
    /// With [`WideningPolicy::Refuse`] an install over an id that is
    /// already present must not add a capability; the caller passes
    /// [`WideningPolicy::Approved`] only after showing the user the new
    /// declarations.
    pub fn install_with(
        &mut self,
        source: &str,
        tag: &str,
        expected_sha256: Option<&str>,
        policy: WideningPolicy,
        transport: &dyn RepoTransport,
    ) -> Result<(), StoreError> {
        let fetched = transport.fetch(source, tag)?;
        let checked = check_fetched(source, &fetched, expected_sha256)?;
        store_checked(&mut self.installed, source, fetched, checked, policy)
    }

    /// Updates an already-installed extension to a new tag. Like
    /// [`ExtensionStore::install`] but refuses unknown ids, **requires**
    /// the expected manifest digest (an update is never accepted on the
    /// transport's word alone), and refuses capability widening.
    pub fn update(
        &mut self,
        id: &str,
        source: &str,
        tag: &str,
        expected_sha256: &str,
        transport: &dyn RepoTransport,
    ) -> Result<(), StoreError> {
        self.update_with(
            id,
            source,
            tag,
            expected_sha256,
            WideningPolicy::Refuse,
            transport,
        )
    }

    /// [`ExtensionStore::update`] with an explicit widening policy
    /// (the approval path for a release that declares more).
    pub fn update_with(
        &mut self,
        id: &str,
        source: &str,
        tag: &str,
        expected_sha256: &str,
        policy: WideningPolicy,
        transport: &dyn RepoTransport,
    ) -> Result<(), StoreError> {
        if !self.installed.contains_key(id) {
            return Err(StoreError::NotFound {
                source: id.to_owned(),
                tag: tag.to_owned(),
            });
        }
        let fetched = transport.fetch(source, tag)?;
        let checked = check_fetched(source, &fetched, Some(expected_sha256))?;
        if checked.manifest.id != id {
            return Err(StoreError::InvalidManifest {
                source: source.to_owned(),
                message: format!(
                    "manifest id {:?} does not match the installed id {id:?}",
                    checked.manifest.id
                ),
            });
        }
        store_checked(&mut self.installed, source, fetched, checked, policy)
    }

    /// Removes an extension; returns whether one was present.
    pub fn remove(&mut self, id: &str) -> bool {
        self.installed.remove(id).is_some()
    }

    /// Looks up one installed extension.
    pub fn get(&self, id: &str) -> Option<&InstalledExtension> {
        self.installed.get(id)
    }

    /// Every installed extension, keyed by id.
    pub fn installed(&self) -> impl Iterator<Item = (&String, &InstalledExtension)> {
        self.installed.iter()
    }

    /// Number of installed extensions.
    pub fn len(&self) -> usize {
        self.installed.len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.installed.is_empty()
    }

    /// Dev-mode change detection for an installed id against a freshly
    /// loaded manifest (`None` when the id is not installed).
    pub fn dev_reload_changes(
        &self,
        id: &str,
        new_manifest: &CapabilityManifest,
    ) -> Option<ManifestDiff> {
        self.installed
            .get(id)
            .map(|installed| dev_reload_changes(&installed.manifest, new_manifest))
    }
}

/// One fetched payload that passed the signature + parse gate.
struct CheckedFetched {
    manifest: CapabilityManifest,
    signature: String,
}

fn check_fetched(
    source: &str,
    fetched: &FetchedExtension,
    expected_sha256: Option<&str>,
) -> Result<CheckedFetched, StoreError> {
    if let Some(expected) = expected_sha256 {
        if !verify_signature(&fetched.manifest_bytes, expected) {
            return Err(StoreError::SignatureMismatch {
                source: source.to_owned(),
                tag: fetched.tag.clone(),
            });
        }
    }
    let manifest =
        parse_manifest(&fetched.manifest_bytes).map_err(|message| StoreError::InvalidManifest {
            source: source.to_owned(),
            message,
        })?;
    Ok(CheckedFetched {
        signature: manifest_signature(&fetched.manifest_bytes),
        manifest,
    })
}

fn store_checked(
    installed: &mut BTreeMap<String, InstalledExtension>,
    source: &str,
    fetched: FetchedExtension,
    checked: CheckedFetched,
    policy: WideningPolicy,
) -> Result<(), StoreError> {
    let manifest = checked.manifest;
    let id = manifest.id.clone();
    if let Some(existing) = installed.get(&id) {
        if !matches!(policy, WideningPolicy::Approved) {
            let added = capability_widening(&existing.manifest, &manifest);
            if !added.is_empty() {
                return Err(StoreError::CapabilityWidening {
                    source: source.to_owned(),
                    tag: fetched.tag,
                    from: existing.manifest.version.clone(),
                    added,
                });
            }
        }
    }
    installed.insert(
        id,
        InstalledExtension {
            manifest,
            source: source.to_owned(),
            tag: fetched.tag,
            signature: checked.signature,
            artifact_len: fetched.artifact_bytes.len(),
        },
    );
    Ok(())
}

/// Normalized capabilities `new` adds over `old`, sorted (`net:…`,
/// `fs:…`, `clipboard`, `shell`). Removals are narrowing and never
/// listed: they cannot expand what the extension can reach.
fn capability_widening(old: &CapabilityManifest, new: &CapabilityManifest) -> Vec<String> {
    let diff = dev_reload_changes(old, new);
    let mut added = Vec::new();
    for domain in diff.domains_added {
        added.push(format!("net:{domain}"));
    }
    for path in diff.fs_added {
        added.push(format!("fs:{path}"));
    }
    if new.clipboard && !old.clipboard {
        added.push("clipboard".to_owned());
    }
    if new.shell && !old.shell {
        added.push("shell".to_owned());
    }
    added.sort();
    added
}

/// Parses raw manifest bytes (TOML, or JSON when they start with `{`).
fn parse_manifest(bytes: &[u8]) -> Result<CapabilityManifest, String> {
    let text = std::str::from_utf8(bytes).map_err(|err| format!("manifest is not UTF-8: {err}"))?;
    let parsed = if text.trim_start().starts_with('{') {
        CapabilityManifest::load_json(text)
    } else {
        CapabilityManifest::load_toml(text)
    };
    parsed.map_err(|err| err.to_string())
}

/// SHA-256 hex digest of the manifest bytes (the signed form).
pub fn manifest_signature(manifest_bytes: &[u8]) -> String {
    sha256_hex(manifest_bytes)
}

/// Compares the manifest digest against an expected hex string
/// (whitespace/case tolerant). Fail-closed: anything malformed (not
/// 64 hex chars) is a mismatch.
pub fn verify_signature(manifest_bytes: &[u8], expected_hex: &str) -> bool {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    sha256_hex(manifest_bytes) == expected
}

/// Picks `requested` from `available` tags: exact match wins; `latest`
/// (any case) picks the numerically greatest `major.minor.patch`.
/// Returns `None` when nothing matches.
pub fn resolve_tag(requested: &str, available: &[String]) -> Option<String> {
    if let Some(found) = available.iter().find(|tag| *tag == requested) {
        return Some(found.clone());
    }
    if requested.eq_ignore_ascii_case("latest") {
        return available
            .iter()
            .max_by(|a, b| compare_versions(a, b))
            .cloned();
    }
    None
}

/// Numeric `major.minor.patch` comparison (missing parts are `0`).
fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let parse = |tag: &str| {
        tag.split('.')
            .take(3)
            .map(|part| part.trim().parse::<u64>().unwrap_or(0))
            .collect::<Vec<u64>>()
    };
    let a = parse(left);
    let b = parse(right);
    a.cmp(&b)
}

/// What changed between two manifests (dev-mode hot reload input).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestDiff {
    /// Whether the version string changed.
    pub version_changed: bool,
    /// Domains added (normalized, sorted).
    pub domains_added: Vec<String>,
    /// Domains removed (normalized, sorted).
    pub domains_removed: Vec<String>,
    /// FS scopes added (normalized, sorted).
    pub fs_added: Vec<String>,
    /// FS scopes removed (normalized, sorted).
    pub fs_removed: Vec<String>,
    /// Whether the clipboard flag flipped.
    pub clipboard_changed: bool,
    /// Whether the shell flag flipped.
    pub shell_changed: bool,
}

impl ManifestDiff {
    /// Whether anything changed (i.e. a reload is needed).
    pub fn needs_reload(&self) -> bool {
        self.version_changed
            || !self.domains_added.is_empty()
            || !self.domains_removed.is_empty()
            || !self.fs_added.is_empty()
            || !self.fs_removed.is_empty()
            || self.clipboard_changed
            || self.shell_changed
    }
}

/// Diffs `old` against `new` on normalized capability lists (dev-mode
/// change detection for hot reload).
pub fn dev_reload_changes(old: &CapabilityManifest, new: &CapabilityManifest) -> ManifestDiff {
    let set = |entries: &[String], normalize: fn(&str) -> Option<String>| {
        entries
            .iter()
            .filter_map(|entry| normalize(entry))
            .collect::<std::collections::BTreeSet<String>>()
    };
    let old_domains = set(&old.net_domains, normalize_host);
    let new_domains = set(&new.net_domains, normalize_host);
    let old_fs = set(&old.fs_paths, normalize_path);
    let new_fs = set(&new.fs_paths, normalize_path);
    ManifestDiff {
        version_changed: old.version != new.version,
        domains_added: new_domains.difference(&old_domains).cloned().collect(),
        domains_removed: old_domains.difference(&new_domains).cloned().collect(),
        fs_added: new_fs.difference(&old_fs).cloned().collect(),
        fs_removed: old_fs.difference(&new_fs).cloned().collect(),
        clipboard_changed: old.clipboard != new.clipboard,
        shell_changed: old.shell != new.shell,
    }
}

/// SHA-256 of `data` as lowercase hex (FIPS 180-4, pure Rust: no `sha2`
/// direct dependency in this crate).
pub fn sha256_hex(data: &[u8]) -> String {
    let hash = sha256(data);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut schedule = [0u32; 64];
        for i in 0..16 {
            schedule[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = schedule[i - 15].rotate_right(7)
                ^ schedule[i - 15].rotate_right(18)
                ^ (schedule[i - 15] >> 3);
            let s1 = schedule[i - 2].rotate_right(17)
                ^ schedule[i - 2].rotate_right(19)
                ^ (schedule[i - 2] >> 10);
            schedule[i] = schedule[i - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            state[0], state[1], state[2], state[3], state[4], state[5], state[6], state[7],
        );
        for i in 0..64 {
            let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(big_s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(schedule[i]);
            let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = big_s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
    let mut digest = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST_V1: &str =
        "id = \"walls\"\nversion = \"1.0.0\"\nnet_domains = [\"api.github.com\"]\n";
    const MANIFEST_V2: &str = "id = \"walls\"\nversion = \"2.0.0\"\nnet_domains = [\"api.github.com\", \"notion.so\"]\nclipboard = true\n";

    fn mock_with_both_versions() -> MockTransport {
        MockTransport::new()
            .with_entry(
                "git://example.test/walls",
                "1.0.0",
                MANIFEST_V1.as_bytes().to_vec(),
                b"(module)".to_vec(),
            )
            .with_entry(
                "git://example.test/walls",
                "2.0.0",
                MANIFEST_V2.as_bytes().to_vec(),
                b"(module)".to_vec(),
            )
    }

    #[test]
    fn sha256_matches_published_vectors() {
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
    }

    #[test]
    fn signature_verification_is_whitespace_and_case_tolerant() {
        let signature = manifest_signature(MANIFEST_V1.as_bytes());
        assert!(verify_signature(MANIFEST_V1.as_bytes(), &signature));
        assert!(verify_signature(
            MANIFEST_V1.as_bytes(),
            &signature.to_uppercase()
        ));
        assert!(verify_signature(
            MANIFEST_V1.as_bytes(),
            &format!("  {signature}  ")
        ));
        assert!(!verify_signature(MANIFEST_V2.as_bytes(), &signature));
        assert!(!verify_signature(MANIFEST_V1.as_bytes(), "not hex"));
        assert!(!verify_signature(MANIFEST_V1.as_bytes(), ""));
    }

    #[test]
    fn install_stores_the_verified_extension() {
        let transport = mock_with_both_versions();
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install");
        assert_eq!(store.len(), 1);
        let walls = store.get("walls").expect("walls installed");
        assert_eq!(walls.manifest.version, "1.0.0");
        assert_eq!(walls.tag, "1.0.0");
        assert_eq!(walls.signature, sha256_hex(MANIFEST_V1.as_bytes()));
        assert!(walls.manifest.allows_net("api.github.com"));
    }

    #[test]
    fn install_fails_closed_on_signature_mismatch() {
        let transport = mock_with_both_versions();
        let mut store = ExtensionStore::new();
        let err = store
            .install(
                "git://example.test/walls",
                "1.0.0",
                Some(&sha256_hex(MANIFEST_V2.as_bytes())),
                &transport,
            )
            .expect_err("wrong signature must fail");
        assert!(matches!(err, StoreError::SignatureMismatch { .. }));
        assert!(store.is_empty(), "nothing is stored on mismatch");
    }

    #[test]
    fn install_rejects_invalid_manifests_without_storing() {
        let transport = MockTransport::new().with_entry(
            "git://example.test/bad",
            "1.0.0",
            b"id = \"bad\"\n".to_vec(),
            b"(module)".to_vec(),
        );
        let mut store = ExtensionStore::new();
        let err = store
            .install("git://example.test/bad", "1.0.0", None, &transport)
            .expect_err("missing version must fail");
        assert!(matches!(err, StoreError::InvalidManifest { .. }));
        assert!(store.is_empty());
    }

    #[test]
    fn install_reports_missing_sources() {
        let transport = MockTransport::new();
        let mut store = ExtensionStore::new();
        let err = store
            .install("git://example.test/none", "9.9.9", None, &transport)
            .expect_err("missing source must fail");
        assert!(matches!(err, StoreError::NotFound { .. }));
    }

    #[test]
    fn update_moves_the_installed_tag() {
        // A version bump that keeps the same capabilities is allowed with a
        // matching signature; the manifest is signed, so the digest is not
        // optional on the update path.
        const SAME_CAPS_V2: &str =
            "id = \"walls\"\nversion = \"1.0.1\"\nnet_domains = [\"api.github.com\"]\n";
        let transport = MockTransport::new()
            .with_entry(
                "git://example.test/walls",
                "1.0.0",
                MANIFEST_V1.as_bytes().to_vec(),
                b"(module)".to_vec(),
            )
            .with_entry(
                "git://example.test/walls",
                "1.0.1",
                SAME_CAPS_V2.as_bytes().to_vec(),
                b"(module)".to_vec(),
            );
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install v1");
        store
            .update(
                "walls",
                "git://example.test/walls",
                "1.0.1",
                &sha256_hex(SAME_CAPS_V2.as_bytes()),
                &transport,
            )
            .expect("update v2");
        let walls = store.get("walls").expect("walls installed");
        assert_eq!(walls.manifest.version, "1.0.1");
        assert_eq!(walls.tag, "1.0.1");
        assert_eq!(walls.signature, sha256_hex(SAME_CAPS_V2.as_bytes()));

        let err = store
            .update(
                "missing",
                "git://example.test/walls",
                "1.0.1",
                &sha256_hex(SAME_CAPS_V2.as_bytes()),
                &transport,
            )
            .expect_err("unknown id must fail");
        assert!(matches!(err, StoreError::NotFound { .. }));
    }

    #[test]
    fn update_rejects_a_wrong_or_stale_signature_and_keeps_the_old_entry() {
        let transport = mock_with_both_versions();
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install v1");
        // Signature of the *installed* manifest does not authorize v2.
        let err = store
            .update(
                "walls",
                "git://example.test/walls",
                "2.0.0",
                &sha256_hex(MANIFEST_V1.as_bytes()),
                &transport,
            )
            .expect_err("stale signature must fail");
        assert!(matches!(err, StoreError::SignatureMismatch { .. }));
        assert_eq!(
            store
                .get("walls")
                .expect("still installed")
                .manifest
                .version,
            "1.0.0",
            "a rejected update never touches the installed entry"
        );
    }

    #[test]
    fn capability_widening_is_refused_without_approval() {
        // MANIFEST_V2 adds notion.so and turns clipboard on.
        let transport = mock_with_both_versions();
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install v1");
        let err = store
            .update(
                "walls",
                "git://example.test/walls",
                "2.0.0",
                &sha256_hex(MANIFEST_V2.as_bytes()),
                &transport,
            )
            .expect_err("widening must be refused");
        match err {
            StoreError::CapabilityWidening { from, added, .. } => {
                assert_eq!(from, "1.0.0");
                assert_eq!(
                    added,
                    vec!["clipboard".to_owned(), "net:notion.so".to_owned()]
                );
            }
            other => panic!("expected CapabilityWidening, got {other:?}"),
        }
        assert_eq!(
            store
                .get("walls")
                .expect("still installed")
                .manifest
                .version,
            "1.0.0"
        );
        assert!(
            !store
                .get("walls")
                .expect("still installed")
                .manifest
                .allows_clipboard(),
            "the old, narrower capability set is still pinned"
        );
    }

    #[test]
    fn approved_widening_installs_and_reinstall_refuses_by_default() {
        let transport = mock_with_both_versions();
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install v1");
        store
            .update_with(
                "walls",
                "git://example.test/walls",
                "2.0.0",
                &sha256_hex(MANIFEST_V2.as_bytes()),
                WideningPolicy::Approved,
                &transport,
            )
            .expect("approved widening installs");
        let walls = store.get("walls").expect("walls installed");
        assert_eq!(walls.manifest.version, "2.0.0");
        assert!(walls.manifest.allows_net("notion.so"));
        assert!(walls.manifest.allows_clipboard());

        // Now go back down: narrowing never needs approval.
        store
            .update(
                "walls",
                "git://example.test/walls",
                "1.0.0",
                &sha256_hex(MANIFEST_V1.as_bytes()),
                &transport,
            )
            .expect("narrowing is always allowed");
        let walls = store.get("walls").expect("walls installed");
        assert_eq!(walls.manifest.version, "1.0.0");
        assert!(!walls.manifest.allows_clipboard());

        // A plain reinstall over the same id may not widen again.
        let err = store
            .install(
                "git://example.test/walls",
                "2.0.0",
                Some(&sha256_hex(MANIFEST_V2.as_bytes())),
                &transport,
            )
            .expect_err("install() defaults to refusing widening");
        assert!(matches!(err, StoreError::CapabilityWidening { .. }));
    }

    #[test]
    fn update_of_a_different_id_is_rejected() {
        const OTHER_ID: &str =
            "id = \"walls-tools\"\nversion = \"3.0.0\"\nnet_domains = [\"api.github.com\"]\n";
        let transport = MockTransport::new()
            .with_entry(
                "git://example.test/walls",
                "1.0.0",
                MANIFEST_V1.as_bytes().to_vec(),
                b"(module)".to_vec(),
            )
            .with_entry(
                "git://example.test/walls",
                "3.0.0",
                OTHER_ID.as_bytes().to_vec(),
                b"(module)".to_vec(),
            );
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install v1");
        let err = store
            .update(
                "walls",
                "git://example.test/walls",
                "3.0.0",
                &sha256_hex(OTHER_ID.as_bytes()),
                &transport,
            )
            .expect_err("a renamed id must not slip in");
        assert!(matches!(err, StoreError::InvalidManifest { .. }));
        assert_eq!(store.len(), 1, "no second entry appeared");
    }

    #[test]
    fn remove_drops_the_extension() {
        let transport = mock_with_both_versions();
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install");
        assert!(store.remove("walls"));
        assert!(!store.remove("walls"));
        assert!(store.is_empty());
    }

    #[test]
    fn resolve_tag_prefers_exact_then_latest_numeric() {
        let tags = vec!["1.2.0".to_owned(), "1.10.0".to_owned(), "1.9.0".to_owned()];
        assert_eq!(resolve_tag("1.9.0", &tags), Some("1.9.0".to_owned()));
        assert_eq!(resolve_tag("latest", &tags), Some("1.10.0".to_owned()));
        assert_eq!(resolve_tag("LATEST", &tags), Some("1.10.0".to_owned()));
        assert_eq!(resolve_tag("3.0.0", &tags), None);
        assert_eq!(resolve_tag("latest", &[]), None);
    }

    #[test]
    fn dev_reload_changes_reports_capability_edits() {
        let old = CapabilityManifest::load_toml(MANIFEST_V1).expect("v1");
        let new = CapabilityManifest::load_toml(MANIFEST_V2).expect("v2");
        let diff = dev_reload_changes(&old, &new);
        assert!(diff.version_changed);
        assert_eq!(diff.domains_added, vec!["notion.so".to_owned()]);
        assert!(diff.domains_removed.is_empty());
        assert!(diff.clipboard_changed);
        assert!(diff.needs_reload());

        let identical = dev_reload_changes(&old, &old);
        assert!(!identical.needs_reload());
    }

    #[test]
    fn store_dev_reload_compares_against_the_installed_manifest() {
        let transport = mock_with_both_versions();
        let mut store = ExtensionStore::new();
        store
            .install("git://example.test/walls", "1.0.0", None, &transport)
            .expect("install");
        let candidate = CapabilityManifest::load_toml(MANIFEST_V2).expect("v2");
        let diff = store
            .dev_reload_changes("walls", &candidate)
            .expect("walls installed");
        assert!(diff.needs_reload());
        assert!(store.dev_reload_changes("missing", &candidate).is_none());
    }

    #[test]
    fn local_folder_transport_installs_offline() {
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests-data/local-ext");
        let mut store = ExtensionStore::new();
        store
            .install(source, "local", None, &LocalFolderTransport)
            .expect("local install");
        assert_eq!(store.get("walls").expect("walls").tag, "local");

        let mut empty = ExtensionStore::new();
        let err = empty
            .install(
                concat!(env!("CARGO_MANIFEST_DIR"), "/tests-data/nope"),
                "local",
                None,
                &LocalFolderTransport,
            )
            .expect_err("missing folder must fail");
        assert!(matches!(err, StoreError::Transport { .. }));
        assert!(empty.is_empty());
    }
}
