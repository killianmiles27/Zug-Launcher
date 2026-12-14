//! BYOK credential storage (AI-02): Windows Credential Manager, with an
//! in-memory fake for tests / lab.
//!
//! Keys are never written to TOML/YAML or log lines. Every real Win32 call
//! is gated behind [`zug_platform::skip_if_dry_run`] (the task text calls it
//! `zug_lab::dry_run::skip_if_dry_run`; the function lives in
//! `zug-platform` — `zug-lab` re-exports only the test recorder): in
//! dry-run (tests / `--lab`, `ZUG_DRY_RUN=1`) the intent is recorded in the
//! dry-run log and the OS is never touched, so no key ever reaches the
//! vault from a test. Outside dry-run the call executes and is recorded via
//! [`zug_platform::applied()`]. All dry-run / applied details name only the
//! target (`ZugLauncher/ai/<provider>`) and the blob length — never the
//! secret.
//!
//! Real credential buffers are zeroed on drop (see [`SecretBuf`]) and the
//! temporary credential-blob copy is overwritten before it is freed on the
//! write path. The `unsafe` blocks below carry `// SAFETY:` notes.
//!
//! Tests / lab must use [`MemorySecretStore`] (or [`SecretBuf`] alone) so
//! no OS vault is involved. [`CredentialManagerStore`] is the production
//! store; its dry-run branch deliberately reports "no key" on `get` so a
//! lab run can never surface a real key.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::AiError;

/// Credential-manager target prefix for AI provider keys.
pub const CREDENTIAL_TARGET_PREFIX: &str = "ZugLauncher/ai/";

/// Normalizes a provider id for the credential target: trims, lowercases,
/// and rejects empty ids or ids containing path separators.
///
/// The result is `ZugLauncher/ai/<normalized>`; it never contains the
/// secret, so it is safe to put in dry-run / applied log details.
pub fn credential_target(provider: &str) -> Result<String, AiError> {
    let normalized = provider.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(AiError::secret("provider id must not be empty"));
    }
    if normalized.contains('\\') || normalized.contains('/') {
        return Err(AiError::secret(format!(
            "invalid provider id {provider:?}: must not contain '/' or '\\'"
        )));
    }
    if normalized.contains('\0') {
        return Err(AiError::secret("invalid provider id: must not contain NUL"));
    }
    Ok(format!("{CREDENTIAL_TARGET_PREFIX}{normalized}"))
}

/// Zeroes `buf` in place. Marked `#[cold]`-ish by callers only from `Drop`.
/// The write goes through raw pointers so the optimizer cannot elide it.
pub fn zeroize_bytes(buf: &mut [u8]) {
    // SAFETY: `buf` is a live, exclusively-owned mutable slice; writing
    // zeroes through its raw pointer is in-bounds by construction. The
    // `black_box` sink prevents the zeroing store from being optimized
    // away as a dead store before drop.
    unsafe {
        std::ptr::write_bytes(buf.as_mut_ptr(), 0, buf.len());
        std::hint::black_box(&*buf);
    }
}

/// An API key held in memory with zeroize-on-drop.
///
/// `Debug` prints only the length (never the bytes) so a `SecretBuf` can
/// appear in a log line without leaking. `Clone` copies the bytes; each
/// copy zeroes on drop. Production code should keep the lifetime short
/// (read → send request → drop) and should never serialize it.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretBuf {
    bytes: Vec<u8>,
}

impl SecretBuf {
    /// Wraps raw key bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Wraps a key from a string (e.g. a test fixture or a pasted key).
    pub fn from_text(key: &str) -> Self {
        Self {
            bytes: key.as_bytes().to_vec(),
        }
    }

    /// Raw bytes (use for the auth header / query param only).
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// String view (callers must not log it).
    pub fn as_str(&self) -> &str {
        // Keys are ASCII secrets; lossy conversion keeps this total even
        // if a caller stored non-UTF8 bytes.
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }

    /// Number of key bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the key is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

impl std::fmt::Debug for SecretBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretBuf")
            .field("len", &self.len())
            .field("redacted", &true)
            .finish()
    }
}

impl Drop for SecretBuf {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.bytes);
    }
}

/// Store interface for provider API keys (one key per provider id).
pub trait SecretStore: Send + Sync {
    /// Stores `secret` for `provider` (overwrites any existing key).
    fn set(&self, provider: &str, secret: &SecretBuf) -> Result<(), AiError>;

    /// Reads the key for `provider`, if one is stored.
    fn get(&self, provider: &str) -> Result<Option<SecretBuf>, AiError>;

    /// Deletes the key for `provider`; returns whether one was present.
    fn delete(&self, provider: &str) -> Result<bool, AiError>;

    /// Whether a key is stored for `provider`.
    fn has(&self, provider: &str) -> Result<bool, AiError> {
        self.get(provider).map(|value| value.is_some())
    }
}

// ---- in-memory fake (tests / lab) ---------------------------------------

/// In-memory [`SecretStore`] for tests and lab: no OS calls, no disk.
///
/// This is the only store scenarios must use; it proves the trait contract
/// without touching the real vault. `Debug` prints only the credential
/// targets (provider ids) — never the key bytes, which a derived impl
/// would render as a reversible decimal byte list.
#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<HashMap<String, Vec<u8>>>,
}

impl std::fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut targets: Vec<String> = self
            .entries
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .keys()
            .cloned()
            .collect();
        targets.sort();
        f.debug_struct("MemorySecretStore")
            .field("targets", &targets)
            .finish()
    }
}

impl MemorySecretStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of providers with a stored key.
    pub fn len(&self) -> usize {
        self.entries.lock().expect("memory secret store").len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl SecretStore for MemorySecretStore {
    fn set(&self, provider: &str, secret: &SecretBuf) -> Result<(), AiError> {
        let target = credential_target(provider)?;
        self.entries
            .lock()
            .expect("memory secret store")
            .insert(target, secret.as_bytes().to_vec());
        Ok(())
    }

    fn get(&self, provider: &str) -> Result<Option<SecretBuf>, AiError> {
        let target = credential_target(provider)?;
        Ok(self
            .entries
            .lock()
            .expect("memory secret store")
            .get(&target)
            .map(|bytes| SecretBuf::from_bytes(bytes.clone())))
    }

    fn delete(&self, provider: &str) -> Result<bool, AiError> {
        let target = credential_target(provider)?;
        Ok(self
            .entries
            .lock()
            .expect("memory secret store")
            .remove(&target)
            .is_some())
    }
}

// ---- production: Windows Credential Manager ------------------------------

/// Production [`SecretStore`] backed by
/// `CredWriteW` / `CredReadW` / `CredDeleteW` under
/// `ZugLauncher/ai/<provider>`.
///
/// In dry-run (tests / lab) every method records its intent via
/// [`zug_platform::skip_if_dry_run`] and returns without touching the OS:
/// `set` / `delete` succeed, `get` reports no key. Outside dry-run the
/// Win32 call executes and is recorded via `applied()`.
#[derive(Debug, Default)]
pub struct CredentialManagerStore;

impl CredentialManagerStore {
    /// The production store (stateless; the vault is the state).
    pub fn new() -> Self {
        Self
    }
}

impl SecretStore for CredentialManagerStore {
    fn set(&self, provider: &str, secret: &SecretBuf) -> Result<(), AiError> {
        let target = credential_target(provider)?;
        let detail = format!(
            "target={target} blob_len={} persist=LOCAL_MACHINE",
            secret.len()
        );
        if zug_platform::skip_if_dry_run("CredWriteW", detail) {
            return Ok(());
        }
        cred_write_real(&target, secret.as_bytes())
    }

    fn get(&self, provider: &str) -> Result<Option<SecretBuf>, AiError> {
        let target = credential_target(provider)?;
        let detail = format!("target={target} type=GENERIC");
        if zug_platform::skip_if_dry_run("CredReadW", detail) {
            // Lab / tests never surface a real key.
            return Ok(None);
        }
        cred_read_real(&target)
    }

    fn delete(&self, provider: &str) -> Result<bool, AiError> {
        let target = credential_target(provider)?;
        let detail = format!("target={target} type=GENERIC");
        if zug_platform::skip_if_dry_run("CredDeleteW", detail) {
            return Ok(false);
        }
        cred_delete_real(&target)
    }
}

#[cfg(windows)]
fn cred_write_real(target: &str, secret: &[u8]) -> Result<(), AiError> {
    use windows::core::PWSTR;
    use windows::Win32::Security::Credentials::{
        CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    let mut target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut blob = secret.to_vec();

    // SAFETY: `target_w` and `blob` are NUL-terminated / length-correct and
    // outlive the call. `CREDENTIALW` borrows them only for the call; the
    // blob is zeroed immediately after the call, before return, so the
    // secret never lingers in freed memory. The local (non-enterprise)
    // persist scope keeps the credential on this machine.
    let result = unsafe {
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            TargetName: PWSTR(target_w.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            UserName: PWSTR::null(),
            TargetAlias: PWSTR::null(),
            ..Default::default()
        };
        CredWriteW(&cred, 0)
    };
    // Zeroize the temporary blob copy regardless of outcome.
    zeroize_bytes(&mut blob);
    drop(blob);

    result.map_err(|_| {
        AiError::secret(format!(
            "CredWriteW failed for {target} (GetLastError={})",
            windows_last_error()
        ))
    })?;
    zug_platform::applied().record(
        "CredWriteW",
        format!("target={target} blob_len={} ok", secret.len()),
    );
    Ok(())
}

#[cfg(not(windows))]
fn cred_write_real(_target: &str, _secret: &[u8]) -> Result<(), AiError> {
    Err(AiError::unsupported(
        "Windows Credential Manager is only available on Windows",
    ))
}

#[cfg(windows)]
fn cred_read_real(target: &str) -> Result<Option<SecretBuf>, AiError> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
    };

    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `target_w` is NUL-terminated and outlives the call. On success
    // `ptr` is a `CREDENTIALW` allocated by the Vault (freed with `CredFree`
    // below); the blob is copied out before the free, so no Windows-owned
    // pointer escapes this function.
    let result = unsafe {
        CredReadW(
            PCWSTR(target_w.as_ptr()),
            CRED_TYPE_GENERIC,
            None,
            &mut ptr as *mut *mut CREDENTIALW,
        )
    };
    if result.is_err() {
        // ERROR_NOT_FOUND (1168) means "no credential", not an error.
        if windows_last_error() == 1168 {
            return Ok(None);
        }
        return Err(AiError::secret(format!(
            "CredReadW failed for {target} (GetLastError={})",
            windows_last_error()
        )));
    }
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: `ptr` is a valid `CREDENTIALW` returned by `CredReadW`.
    // `CredentialBlobSize` / `CredentialBlob` describe the key bytes.
    let (blob_size, blob_ptr) = unsafe {
        let cred = &*ptr;
        (
            cred.CredentialBlobSize as usize,
            cred.CredentialBlob as *const u8,
        )
    };
    let mut owned = Vec::new();
    if blob_size > 0 && !blob_ptr.is_null() {
        // SAFETY: the blob points to `blob_size` readable bytes owned by
        // the `CREDENTIALW` allocation, which is still live (not yet
        // freed). Copy before freeing.
        owned = unsafe { std::slice::from_raw_parts(blob_ptr, blob_size) }.to_vec();
    }
    // SAFETY: `ptr` was allocated by `CredReadW` and is freed exactly once.
    unsafe {
        CredFree(ptr as *const core::ffi::c_void);
    }
    zug_platform::applied().record(
        "CredReadW",
        format!("target={target} blob_len={} ok", owned.len()),
    );
    Ok(Some(SecretBuf::from_bytes(owned)))
}

#[cfg(not(windows))]
fn cred_read_real(_target: &str) -> Result<Option<SecretBuf>, AiError> {
    Err(AiError::unsupported(
        "Windows Credential Manager is only available on Windows",
    ))
}

#[cfg(windows)]
fn cred_delete_real(target: &str) -> Result<bool, AiError> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};

    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `target_w` is NUL-terminated and outlives the call.
    let result = unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, None) };
    if result.is_err() {
        // ERROR_NOT_FOUND means "nothing to delete".
        if windows_last_error() == 1168 {
            return Ok(false);
        }
        return Err(AiError::secret(format!(
            "CredDeleteW failed for {target} (GetLastError={})",
            windows_last_error()
        )));
    }
    zug_platform::applied().record("CredDeleteW", format!("target={target} ok"));
    Ok(true)
}

#[cfg(not(windows))]
fn cred_delete_real(_target: &str) -> Result<bool, AiError> {
    Err(AiError::unsupported(
        "Windows Credential Manager is only available on Windows",
    ))
}

#[cfg(windows)]
fn windows_last_error() -> u32 {
    // SAFETY: `GetLastError` reads thread-local state; no pointers.
    unsafe { windows::Win32::Foundation::GetLastError().0 }
}

#[cfg(not(windows))]
fn windows_last_error() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_has_prefix_and_normalizes() {
        assert_eq!(
            credential_target(" OpenAI ").expect("target"),
            "ZugLauncher/ai/openai"
        );
        assert_eq!(
            credential_target("ANTHROPIC").expect("target"),
            "ZugLauncher/ai/anthropic"
        );
        assert!(credential_target("").is_err());
        assert!(credential_target("a/b").is_err());
        assert!(credential_target("a\\b").is_err());
    }

    #[test]
    fn secret_debug_never_prints_bytes() {
        let secret = SecretBuf::from_text("sk-test-secret-value");
        let rendered = format!("{secret:?}");
        assert!(
            rendered.contains("len: 20"),
            "debug shows length: {rendered}"
        );
        assert!(!rendered.contains("sk-test"), "debug must not show bytes");
    }

    #[test]
    fn zeroize_overwrites_the_buffer() {
        let mut buf = vec![0x41u8; 8];
        zeroize_bytes(&mut buf);
        assert_eq!(buf, vec![0u8; 8]);
    }

    #[test]
    fn memory_store_roundtrip_and_delete() {
        let store = MemorySecretStore::new();
        assert!(!store.has("openai").unwrap());
        store.set("openai", &SecretBuf::from_text("k1")).unwrap();
        assert!(store.has("openai").unwrap());
        assert_eq!(store.get("openai").unwrap().unwrap().as_str(), "k1");
        // Case-insensitive ids share one target.
        store.set("OPENAI", &SecretBuf::from_text("k2")).unwrap();
        assert_eq!(store.get("openai").unwrap().unwrap().as_str(), "k2");
        assert!(store.delete("openai").unwrap());
        assert!(!store.delete("openai").unwrap());
        assert!(!store.has("openai").unwrap());
        // Store Debug never prints key bytes.
        let debug = format!("{store:?}");
        assert!(!debug.contains("k2"));
    }

    #[test]
    fn memory_store_debug_never_renders_key_bytes() {
        // Regression: the derived Debug printed the stored `Vec<u8>` as
        // a decimal byte list (`[115, 107, 45, …]`), which trivially
        // decodes back to the key. Only targets may render.
        let store = MemorySecretStore::new();
        store
            .set("openai", &SecretBuf::from_text("sk-debug-probe-1"))
            .unwrap();
        store
            .set("anthropic", &SecretBuf::from_text("sk-ant-probe-22"))
            .unwrap();
        let debug = format!("{store:?}");
        assert!(!debug.contains("sk-debug-probe-1"), "{debug}");
        assert!(!debug.contains("sk-ant-probe-22"), "{debug}");
        assert!(
            !debug.contains("[115"),
            "byte-list rendering leaked: {debug}"
        );
        // Targets are provider ids only — safe and still useful.
        assert!(debug.contains("ZugLauncher/ai/openai"), "{debug}");
        assert!(debug.contains("ZugLauncher/ai/anthropic"), "{debug}");
    }

    #[test]
    fn memory_store_rejects_bad_provider_ids_without_storing() {
        let store = MemorySecretStore::new();
        assert!(store.set("../evil", &SecretBuf::from_text("x")).is_err());
        assert!(store.is_empty());
    }

    #[test]
    fn credential_manager_dry_run_records_without_touching_vault() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let store = CredentialManagerStore::new();
        store
            .set(
                "openai",
                &SecretBuf::from_text("sk-secret-value-must-not-log"),
            )
            .unwrap();
        assert_eq!(store.get("openai").unwrap(), None);
        assert!(!store.delete("openai").unwrap());
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "CredWriteW"),
            "dry-run must record CredWriteW"
        );
        assert!(
            log.iter().any(|entry| entry.api == "CredReadW"),
            "dry-run must record CredReadW"
        );
        assert!(
            !log.iter().any(|entry| entry.detail.contains("sk-secret")),
            "dry-run details must never contain the secret"
        );
    }
}
