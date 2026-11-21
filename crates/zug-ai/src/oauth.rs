//! ChatGPT Subscription OAuth (Hermes / Codex PKCE flow).
//!
//! Connects a user's existing ChatGPT Plus/Pro subscription via the same
//! OAuth 2.0 PKCE flow that Hermes (`openai-codex`) and Codex CLI use:
//!
//! 1. If the user is already authenticated locally in `~/.hermes/auth.json`
//!    or `~/.codex/auth.json`, [`import_existing_cli_token`] imports the
//!    existing access token in one click.
//! 2. Otherwise [`run_chatgpt_oauth_login`] opens the browser to OpenAI's
//!    OAuth authorize endpoint with an S256 PKCE challenge, listens on a
//!    one-shot loopback callback (`http://127.0.0.1:1455/auth/callback`),
//!    exchanges the authorization code for an access token, and returns it
//!    for secure storage in Windows Credential Manager.
//!
//! Every OS/network call is dry-run gated (`zug_platform::skip_if_dry_run`).
//! Zero extra crate dependencies: SHA-256 and base64url are implemented
//! directly below.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::AiError;

/// OpenAI Codex / Hermes OAuth client ID.
pub const CHATGPT_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
/// OpenAI OAuth authorize endpoint.
pub const CHATGPT_AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
/// OpenAI OAuth token exchange endpoint.
pub const CHATGPT_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
/// Default loopback callback port (matches Codex CLI / Hermes).
pub const CHATGPT_CALLBACK_PORT: u16 = 1455;

/// PKCE verifier + S256 challenge pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

/// Parsed OAuth token returned by browser login or local CLI import.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub account_id: Option<String>,
}

impl std::fmt::Debug for OAuthToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthToken")
            .field("access_token", &"•••")
            .field("has_refresh_token", &self.refresh_token.is_some())
            .field("account_id", &self.account_id)
            .finish()
    }
}

/// Generates a fresh PKCE verifier and S256 challenge.
pub fn generate_pkce() -> PkcePair {
    let mut seed = Vec::with_capacity(48);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    seed.extend_from_slice(&nanos.to_le_bytes());
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    let addr = (&seed as *const Vec<u8>) as usize;
    seed.extend_from_slice(&addr.to_le_bytes());
    let first = sha256(&seed);
    let mut second_in = Vec::from(first);
    second_in.extend_from_slice(b"zug-pkce-verifier");
    let second = sha256(&second_in);
    let mut raw = [0u8; 48];
    raw[..32].copy_from_slice(&first);
    raw[32..48].copy_from_slice(&second[..16]);
    let verifier = base64url_no_pad(&raw);
    let challenge = base64url_no_pad(&sha256(verifier.as_bytes()));
    PkcePair {
        verifier,
        challenge,
    }
}

/// Builds the OpenAI OAuth PKCE authorize URL (Hermes / Codex compatible).
pub fn build_chatgpt_authorize_url(challenge: &str, state: &str, redirect_uri: &str) -> String {
    format!(
        "{CHATGPT_AUTHORIZE_URL}?response_type=code&client_id={CHATGPT_OAUTH_CLIENT_ID}\
         &redirect_uri={}&scope=openid%20profile%20email%20offline_access\
         &code_challenge={}&code_challenge_method=S256&state={}\
         &id_token_add_organizations=true&codex_cli_simplified_flow=true",
        percent_encode(redirect_uri),
        percent_encode(challenge),
        percent_encode(state),
    )
}

/// Parses a standard OAuth token endpoint JSON response.
pub fn parse_oauth_token_json(body: &str) -> Result<OAuthToken, AiError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|err| AiError::parse(format!("oauth json: {err}")))?;
    let access_token = value
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AiError::parse("oauth response missing access_token"))?
        .to_owned();
    let refresh_token = value
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    let account_id = value
        .get("account_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned);
    Ok(OAuthToken {
        access_token,
        refresh_token,
        account_id,
    })
}

/// Parses an existing Hermes (`~/.hermes/auth.json`) or Codex
/// (`~/.codex/auth.json`) credential file without touching the filesystem.
pub fn parse_cli_auth_json(raw: &str) -> Option<OAuthToken> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    // Shape 1: Codex CLI `{ "tokens": { "access_token": "...", "refresh_token": "...", "account_id": "..." } }`
    if let Some(tokens) = value.get("tokens") {
        if let Some(access) = tokens
            .get("access_token")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            return Some(OAuthToken {
                access_token: access.to_owned(),
                refresh_token: tokens
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
                account_id: tokens
                    .get("account_id")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
            });
        }
    }
    // Shape 2: Hermes `{ "openai-codex": { "access_token": "...", ... } }`
    if let Some(entry) = value
        .get("openai-codex")
        .or_else(|| value.get("providers").and_then(|p| p.get("openai-codex")))
    {
        if let Some(access) = entry
            .get("access_token")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            return Some(OAuthToken {
                access_token: access.to_owned(),
                refresh_token: entry
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
                account_id: entry
                    .get("account_id")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
            });
        }
    }
    // Shape 3: Flat `{ "access_token": "..." }`
    parse_oauth_token_json(raw).ok()
}

/// Attempts to import an already-authenticated ChatGPT/Codex token from
/// `~/.hermes/auth.json` or `~/.codex/auth.json`. Dry-run gated.
pub fn import_existing_cli_token() -> Option<OAuthToken> {
    if zug_platform::skip_if_dry_run("oauth_import_cli", "hermes/codex auth.json") {
        return None;
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    for rel in [".hermes/auth.json", ".codex/auth.json"] {
        let path = home.join(rel);
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Some(token) = parse_cli_auth_json(&raw) {
                return Some(token);
            }
        }
    }
    None
}

/// Runs the interactive ChatGPT Subscription OAuth PKCE flow (or imports an
/// existing Hermes/Codex CLI token immediately if one is already present).
/// Dry-run gated: returns [`AiError::Offline`] in lab/tests.
pub fn run_chatgpt_oauth_login() -> Result<OAuthToken, AiError> {
    if zug_platform::skip_if_dry_run("chatgpt_oauth_login", "openai-codex PKCE") {
        return Err(AiError::offline("OAuth login is blocked in dry-run/lab"));
    }
    if let Some(token) = import_existing_cli_token() {
        return Ok(token);
    }
    let pkce = generate_pkce();
    let state =
        base64url_no_pad(&sha256(format!("state:{}", pkce.verifier).as_bytes()))[..24].to_owned();
    let listener = TcpListener::bind(("127.0.0.1", CHATGPT_CALLBACK_PORT))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
        .map_err(|err| AiError::network(format!("oauth callback bind failed: {err}")))?;
    let port = listener
        .local_addr()
        .map_err(|err| AiError::network(format!("oauth callback addr failed: {err}")))?
        .port();
    let redirect_uri = format!("http://localhost:{port}/auth/callback");
    let auth_url = build_chatgpt_authorize_url(&pkce.challenge, &state, &redirect_uri);
    open_browser_url(&auth_url)?;

    listener
        .set_nonblocking(true)
        .map_err(|err| AiError::network(format!("oauth listener nonblocking: {err}")))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    let code = loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                if let Some((got_code, got_state)) = parse_callback_request(&req) {
                    if got_state.as_deref() == Some(state.as_str()) {
                        let html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n\
                                    <html><body style=\"font-family:Segoe UI,sans-serif;background:#101522;color:#f1f5fc;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\">\
                                    <div style=\"text-align:center\"><h2>Signed in to Zug Launcher</h2><p>You can close this browser tab.</p></div></body></html>";
                        let _ = stream.write_all(html.as_bytes());
                        break got_code;
                    }
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\nInvalid OAuth callback",
                );
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err(AiError::network("ChatGPT sign-in timed out after 120s"));
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(err) => {
                return Err(AiError::network(format!("oauth accept failed: {err}")));
            }
        }
    };

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|err| AiError::network(format!("oauth http client: {err}")))?;
    let response = client
        .post(CHATGPT_TOKEN_URL)
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", CHATGPT_OAUTH_CLIENT_ID),
            ("code", code.as_str()),
            ("code_verifier", pkce.verifier.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
        ])
        .send()
        .map_err(|err| AiError::network(format!("oauth token exchange failed: {err}")))?;
    let status = response.status().as_u16();
    let body = response
        .text()
        .map_err(|err| AiError::network(format!("oauth token body: {err}")))?;
    if !(200..300).contains(&status) {
        return Err(AiError::network(format!(
            "ChatGPT OAuth token exchange failed (HTTP {status})"
        )));
    }
    parse_oauth_token_json(&body)
}

fn open_browser_url(url: &str) -> Result<(), AiError> {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map_err(|err| AiError::network(format!("could not open browser: {err}")))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err(AiError::unsupported("browser OAuth requires Windows"))
    }
}

/// Extracts `(code, state)` from an HTTP `GET /auth/callback?code=...&state=...` line.
pub fn parse_callback_request(request: &str) -> Option<(String, Option<String>)> {
    let first_line = request.lines().next()?;
    let path = first_line.split_whitespace().nth(1)?;
    let query = path.split_once('?')?.1;
    let mut code = None;
    let mut state = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(percent_decode(v)),
                "state" => state = Some(percent_decode(v)),
                _ => {}
            }
        }
    }
    code.filter(|c| !c.is_empty()).map(|c| (c, state))
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(val) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Pure-Rust base64url encoder (no padding, RFC 4648 §5).
pub fn base64url_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

/// Pure-Rust SHA-256 (FIPS 180-4) for PKCE S256 challenges.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut digest = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_pkce_match_rfc_vectors() {
        // RFC 7636 Appendix B test vector:
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = base64url_no_pad(&sha256(verifier.as_bytes()));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");

        let pkce = generate_pkce();
        assert!(pkce.verifier.len() >= 43);
        assert_eq!(
            pkce.challenge,
            base64url_no_pad(&sha256(pkce.verifier.as_bytes()))
        );
    }

    #[test]
    fn authorize_url_and_callback_parser_round_trip() {
        let url = build_chatgpt_authorize_url(
            "abc123",
            "state-xyz",
            "http://localhost:1455/auth/callback",
        );
        assert!(url.starts_with(CHATGPT_AUTHORIZE_URL));
        assert!(url.contains(CHATGPT_OAUTH_CLIENT_ID));
        assert!(url.contains("code_challenge=abc123"));
        assert!(url.contains("state=state-xyz"));
        assert!(url.contains("codex_cli_simplified_flow=true"));

        let req = "GET /auth/callback?code=my_code_123&state=state-xyz HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let (code, state) = parse_callback_request(req).expect("callback parsed");
        assert_eq!(code, "my_code_123");
        assert_eq!(state.as_deref(), Some("state-xyz"));
    }

    #[test]
    fn cli_auth_json_parses_codex_and_hermes_shapes() {
        let codex = r#"{"tokens":{"access_token":"tok-codex","refresh_token":"ref-1","account_id":"acct-9"}}"#;
        let parsed = parse_cli_auth_json(codex).expect("codex shape");
        assert_eq!(parsed.access_token, "tok-codex");
        assert_eq!(parsed.refresh_token.as_deref(), Some("ref-1"));
        assert_eq!(parsed.account_id.as_deref(), Some("acct-9"));

        let hermes = r#"{"openai-codex":{"access_token":"tok-hermes","refresh_token":"ref-2"}}"#;
        let parsed = parse_cli_auth_json(hermes).expect("hermes shape");
        assert_eq!(parsed.access_token, "tok-hermes");

        let flat = r#"{"access_token":"tok-flat"}"#;
        let parsed = parse_oauth_token_json(flat).expect("flat shape");
        assert_eq!(parsed.access_token, "tok-flat");
    }
}
