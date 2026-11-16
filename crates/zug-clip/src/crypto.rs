//! DPAPI encryption helper (CLIP-03): blob bytes at rest.
//!
//! `crypt32!CryptProtectData` / `CryptUnprotectData` with the current
//! user's key (no `CRYPTPROTECT_LOCAL_MACHINE`, so blobs stay bound to
//! this user + this machine). The call is gated behind
//! `zug_platform::skip_if_dry_run` (AGENTS.md §2.4): in dry-run (tests /
//! lab) the intent is recorded and a reversible test transform runs
//! instead of DPAPI, so round-trip tests pass on any host without
//! touching DPAPI or the user's key store. Real runs encrypt with DPAPI
//! and record the executed call in `zug_platform::applied()`.

use crate::error::ClipError;

/// Prefix marking dry-run test-transform bytes, so an accidentally
/// decrypted real blob is never confused with a test blob (and vice
/// versa).
const TEST_PREFIX: &[u8] = b"ZUG-TEST-XOR\x00";
/// Reversible test key (dry-run only; never a real secret).
const TEST_KEY: &[u8] = b"zug-clip-dry-run-key";

/// Encrypts `data` for storage. Dry-run returns a reversible
/// test-transformed copy (never calls DPAPI); on Windows outside
/// dry-run this is DPAPI user-key encryption.
pub fn protect_bytes(data: &[u8]) -> Result<Vec<u8>, ClipError> {
    if zug_platform::skip_if_dry_run(
        "CryptProtectData",
        format!("cbData={} scope=USER (current user key)", data.len()),
    ) {
        return Ok(test_transform(data));
    }
    protect_bytes_real(data)
}

/// Decrypts bytes produced by [`protect_bytes`]. In dry-run mode the
/// test transform is inverted.
pub fn unprotect_bytes(data: &[u8]) -> Result<Vec<u8>, ClipError> {
    if zug_platform::skip_if_dry_run(
        "CryptUnprotectData",
        format!("cbData={} scope=USER (current user key)", data.len()),
    ) {
        return test_untransform(data);
    }
    unprotect_bytes_real(data)
}

/// Reversible dry-run transform: prefix + XOR with [`TEST_KEY`].
fn test_transform(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(TEST_PREFIX.len() + data.len());
    out.extend_from_slice(TEST_PREFIX);
    out.extend(xor(data));
    out
}

/// Inverts [`test_transform`]; strips the prefix when present.
fn test_untransform(data: &[u8]) -> Result<Vec<u8>, ClipError> {
    let Some(payload) = data.strip_prefix(TEST_PREFIX) else {
        return Err(ClipError::Crypto(
            "dry-run blob missing test prefix; not a dry-run-encrypted blob".to_owned(),
        ));
    };
    Ok(xor(payload))
}

fn xor(data: &[u8]) -> Vec<u8> {
    data.iter()
        .enumerate()
        .map(|(index, byte)| byte ^ TEST_KEY[index % TEST_KEY.len()])
        .collect()
}

#[cfg(windows)]
fn protect_bytes_real(data: &[u8]) -> Result<Vec<u8>, ClipError> {
    use windows::Win32::Foundation::LocalFree;
    use windows::Win32::Foundation::HLOCAL;
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if data.is_empty() {
        return Err(ClipError::Crypto("cannot protect an empty blob".to_owned()));
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` borrows `data`, which outlives the call; `output`
    // is caller-owned storage the call fills with a LocalAlloc'd buffer
    // (freed below with LocalFree). `dwflags` is 0 (user key, current
    // profile); PROMPT flags are not set, so no UI can appear.
    let result = unsafe {
        CryptProtectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if result.is_err() {
        return Err(ClipError::Crypto(format!(
            "CryptProtectData failed: {result:?}"
        )));
    }
    let encrypted = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let owned = encrypted.to_vec();
    // SAFETY: `output.pbData` was LocalAlloc'd by CryptProtectData and
    // is freed exactly once here.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
    }
    let _ = zug_platform::applied();
    Ok(owned)
}

#[cfg(windows)]
fn unprotect_bytes_real(data: &[u8]) -> Result<Vec<u8>, ClipError> {
    use windows::Win32::Foundation::LocalFree;
    use windows::Win32::Foundation::HLOCAL;
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if data.is_empty() {
        return Err(ClipError::Crypto(
            "cannot unprotect an empty blob".to_owned(),
        ));
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: same contract as CryptProtectData above: `input` borrows
    // `data` for the call; `output` receives a LocalAlloc'd buffer freed
    // below. User-scope blobs need no special flags.
    let result = unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if result.is_err() {
        return Err(ClipError::Crypto(format!(
            "CryptUnprotectData failed: {result:?}"
        )));
    }
    let decrypted = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let owned = decrypted.to_vec();
    // SAFETY: LocalAlloc'd by CryptUnprotectData; freed exactly once.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
    }
    Ok(owned)
}

#[cfg(not(windows))]
fn protect_bytes_real(_data: &[u8]) -> Result<Vec<u8>, ClipError> {
    Err(ClipError::Unsupported)
}

#[cfg(not(windows))]
fn unprotect_bytes_real(_data: &[u8]) -> Result<Vec<u8>, ClipError> {
    Err(ClipError::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Round-trip under dry-run proves the gate: no DPAPI, no keystore,
    // and the stored bytes differ from the plaintext.
    #[test]
    fn dry_run_roundtrip_hides_the_plaintext() {
        let _env_guard = crate::test_env_lock();
        let prior_env = std::env::var_os("ZUG_DRY_RUN").is_some();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let secret = b"todo: hdr calibration screenshots";
        let encrypted = protect_bytes(secret).expect("dry-run protect");
        assert!(encrypted.starts_with(TEST_PREFIX));
        assert_ne!(encrypted, secret);
        assert!(
            !encrypted
                .windows(secret.len())
                .any(|window| window == secret),
            "plaintext must not appear inside the encrypted blob"
        );
        assert_eq!(
            unprotect_bytes(&encrypted).expect("dry-run unprotect"),
            secret
        );
        assert_eq!(
            unprotect_bytes(&protect_bytes(b"").expect("empty")).expect("empty roundtrip"),
            b""
        );
        if !prior_env {
            std::env::remove_var("ZUG_DRY_RUN");
        }
    }
}
