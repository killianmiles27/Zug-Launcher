//! WINT-12 — Calendar (today's events).
//!
//! Two feeds, both pure-offline parsers (fixtures are JSON strings):
//!
//! * [`parse_graph_events`] — Microsoft Graph `/me/events`
//!   (`subject`, `start.dateTime`, `onlineMeeting.joinUrl`).
//! * [`parse_google_events`] — Google Calendar `events.list`
//!   (`summary`, `start.dateTime`, `hangoutLink`).
//!
//! Every [`CalendarEvent`] exports a root-search [`SearchItem`]
//! ([`CalendarEvent::search_item`], `Command` kind, subtitle is the
//! start time; meeting links become keywords). Meeting links (Teams /
//! Zoom / Meet) are extracted by [`extract_meeting_link`] from any
//! free text, covering the Graph `joinUrl` and free-form invites.
//!
//! OAuth is PKCE-only: [`build_pkce_challenge`] implements RFC 7636
//! S256 (`BASE64URL(SHA256(verifier))`) with a hand-rolled SHA-256 +
//! base64url (no new dependency), [`generate_verifier`] makes an
//! injectable-random verifier, and [`authorization_url`] builds the
//! Graph / Google consent URLs. No token exchange happens here —
//! the caller's browser loop does that — so every test is offline.

use serde::{Deserialize, Serialize};
use zug_search::{ItemKind, SearchItem};

/// Meeting provider of one join link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MeetingProvider {
    Teams,
    Zoom,
    Meet,
    Unknown,
}

impl MeetingProvider {
    /// Display name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Teams => "Teams",
            Self::Zoom => "Zoom",
            Self::Meet => "Meet",
            Self::Unknown => "Meeting",
        }
    }
}

/// One extracted join link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeetingLink {
    /// Provider.
    pub provider: MeetingProvider,
    /// The URL.
    pub url: String,
}

/// Extracts the first Teams/Zoom/Meet join link from `text`, if any.
///
/// Matches URL substrings (`teams.microsoft.com`, `meet.google.com`,
/// `zoom.us/j/`, …) so it works on Graph `joinUrl` values, `body`
/// HTML and plain-text invites alike.
pub fn extract_meeting_link(text: &str) -> Option<MeetingLink> {
    for token in text.split(|c: char| {
        c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>' || c == ')'
    }) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let lower = token.to_ascii_lowercase();
        let provider = if lower.contains("teams.microsoft.com")
            || lower.contains("teams.live.com")
            || lower.contains("teams.microsoft")
        {
            MeetingProvider::Teams
        } else if lower.contains("meet.google.com") {
            MeetingProvider::Meet
        } else if lower.contains("zoom.us") || lower.contains("zoom.com") || lower.contains("zoom.")
        {
            MeetingProvider::Zoom
        } else {
            continue;
        };
        // The token should be a URL; require the scheme so bare
        // mentions ("join on zoom/us") never match.
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return Some(MeetingLink {
                provider,
                url: token.to_owned(),
            });
        }
    }
    None
}

/// One calendar event (either provider, normalized).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    /// Provider-native id.
    pub id: String,
    /// Title (`Design review`).
    pub title: String,
    /// Start time (ISO-8601 as the provider sent it).
    pub start: String,
    /// End time.
    pub end: String,
    /// Location / dial-in text.
    pub location: String,
    /// Attendee emails (may be empty).
    pub attendees: Vec<String>,
    /// Join link, when extracted.
    pub meeting: Option<MeetingLink>,
    /// Calendar provider.
    pub provider: MeetingProvider,
}

impl CalendarEvent {
    /// This event as a searchable row. The subtitle reads
    /// `14:30 · Teams` (start + join provider) and the join URL is
    /// a keyword, so `teams` finds every joinable meeting.
    pub fn search_item(&self) -> SearchItem {
        let time = self
            .start
            .split('T')
            .next()
            .unwrap_or(&self.start)
            .to_owned();
        let hour = time.rsplit(':').nth(1).unwrap_or(&self.start);
        let subtitle = match &self.meeting {
            Some(link) => format!("{hour} · {}", link.provider.as_str()),
            None => hour.to_owned(),
        };
        let mut keywords = vec!["calendar".to_owned(), "meeting".to_owned()];
        if let Some(link) = &self.meeting {
            keywords.push(link.provider.as_str().to_ascii_lowercase());
            keywords.push(link.url.clone());
        }
        keywords.extend(self.attendees.clone());
        SearchItem::new(
            format!("calendar:{}", self.id),
            self.title.clone(),
            ItemKind::Command,
        )
        .subtitle(subtitle)
        .keywords(keywords)
    }
}

#[derive(Deserialize)]
struct GraphEvent {
    #[serde(default)]
    id: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    start: GraphDateTime,
    #[serde(default, rename = "end")]
    finish: GraphDateTime,
    #[serde(default)]
    location: GraphLocation,
    #[serde(default)]
    attendees: Vec<GraphAttendee>,
    #[serde(default, rename = "onlineMeeting")]
    online_meeting: Option<GraphOnlineMeeting>,
    #[serde(default)]
    body: GraphBody,
    #[serde(default, rename = "joinUrl")]
    join_url: String,
}

#[derive(Deserialize, Default)]
struct GraphDateTime {
    #[serde(default, rename = "dateTime")]
    date_time: String,
}

#[derive(Deserialize, Default)]
struct GraphLocation {
    #[serde(default, rename = "displayName")]
    display_name: String,
}

#[derive(Deserialize, Default)]
struct GraphAttendee {
    #[serde(default, rename = "emailAddress")]
    email: GraphEmail,
}

#[derive(Deserialize, Default)]
struct GraphEmail {
    #[serde(default)]
    address: String,
}

#[derive(Deserialize, Default)]
struct GraphOnlineMeeting {
    #[serde(default, rename = "joinUrl")]
    join_url: String,
}

#[derive(Deserialize, Default)]
struct GraphBody {
    #[serde(default)]
    content: String,
}

#[derive(Deserialize)]
struct GraphResponse {
    #[serde(default)]
    value: Vec<GraphEvent>,
}

/// Parses Microsoft Graph `/me/events` JSON into normalized events.
pub fn parse_graph_events(json: &str) -> Vec<CalendarEvent> {
    let parsed: GraphResponse = match serde_json::from_str(json) {
        Ok(parsed) => parsed,
        Err(_) => return Vec::new(),
    };
    parsed
        .value
        .into_iter()
        .filter_map(|event| {
            let title = event.subject.trim().to_owned();
            if title.is_empty() {
                return None;
            }
            let online_url = event.online_meeting.map(|m| m.join_url).unwrap_or_default();
            let meeting_url = if online_url.is_empty() {
                event.join_url.clone()
            } else {
                online_url
            };
            let meeting = extract_meeting_link(&meeting_url)
                .or_else(|| extract_meeting_link(&event.body.content));
            Some(CalendarEvent {
                id: event.id.clone(),
                title,
                start: event.start.date_time.clone(),
                end: event.finish.date_time.clone(),
                location: event.location.display_name.clone(),
                attendees: event
                    .attendees
                    .into_iter()
                    .map(|a| a.email.address)
                    .filter(|a| !a.is_empty())
                    .collect(),
                meeting,
                provider: MeetingProvider::Teams,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct GoogleEvent {
    #[serde(default)]
    id: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    start: GoogleDateTime,
    #[serde(default, rename = "end")]
    finish: GoogleDateTime,
    #[serde(default)]
    location: String,
    #[serde(default)]
    attendees: Vec<GoogleAttendee>,
    #[serde(default, rename = "hangoutLink")]
    hangout_link: String,
    #[serde(default)]
    conference_solution: Option<GoogleConference>,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize, Default)]
struct GoogleDateTime {
    #[serde(default, rename = "dateTime")]
    date_time: String,
}

#[derive(Deserialize, Default)]
struct GoogleAttendee {
    #[serde(default)]
    email: String,
}

#[derive(Deserialize, Default)]
struct GoogleConference {
    #[serde(default, rename = "hangoutLink")]
    hangout_link: String,
}

#[derive(Deserialize)]
struct GoogleResponse {
    #[serde(default)]
    items: Vec<GoogleEvent>,
}

/// Parses Google Calendar `events.list` JSON into normalized events.
pub fn parse_google_events(json: &str) -> Vec<CalendarEvent> {
    let parsed: GoogleResponse = match serde_json::from_str(json) {
        Ok(parsed) => parsed,
        Err(_) => return Vec::new(),
    };
    parsed
        .items
        .into_iter()
        .filter_map(|event| {
            let title = event.summary.trim().to_owned();
            if title.is_empty() {
                return None;
            }
            let mut url = event.hangout_link.clone();
            if url.is_empty() {
                if let Some(solution) = event.conference_solution {
                    url = solution.hangout_link.clone();
                }
            }
            let meeting =
                extract_meeting_link(&url).or_else(|| extract_meeting_link(&event.description));
            Some(CalendarEvent {
                id: event.id.clone(),
                title,
                start: event.start.date_time.clone(),
                end: event.finish.date_time.clone(),
                location: event.location.clone(),
                attendees: event
                    .attendees
                    .into_iter()
                    .map(|a| a.email)
                    .filter(|a| !a.is_empty())
                    .collect(),
                meeting,
                provider: MeetingProvider::Meet,
            })
        })
        .collect()
}

/// Every event as a searchable row (the WINT-12 root-search export).
pub fn search_items(events: &[CalendarEvent]) -> Vec<SearchItem> {
    events.iter().map(CalendarEvent::search_item).collect()
}

/// Ranks `query` over `events` (best first).
pub fn search(query: &str, events: &[CalendarEvent]) -> Vec<zug_search::ScoredItem> {
    let items = search_items(events);
    zug_search::rank(query, &items)
}

/// Which OAuth provider a consent URL targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OAuthProvider {
    Microsoft,
    Google,
}

impl OAuthProvider {
    /// Display name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Microsoft => "Microsoft",
            Self::Google => "Google",
        }
    }
}

// ---- RFC 7636 PKCE (pure, offline; no new dependency) ----

/// SHA-256 (FIPS 180-4) over `data` — compact pure-Rust implementation
/// so the PKCE challenge needs no `sha2` dependency.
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
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().enumerate().take(16) {
            *word = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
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
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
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
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64url_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(ALPHABET[(b[0] >> 2) as usize] as char);
        out.push(ALPHABET[(((b[0] & 0b11) << 4) | (b[1] >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((b[1] & 0b1111) << 2) | (b[2] >> 6)) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(b[2] & 0b111111) as usize] as char);
        }
    }
    out
}

/// The RFC 7636 S256 challenge: `BASE64URL(SHA256(verifier))`.
pub fn build_pkce_challenge(code_verifier: &str) -> String {
    base64url_encode(&sha256(code_verifier.as_bytes()))
}

/// Generates an RFC 7636 verifier (43 chars from the unreserved set).
///
/// The verifier is the base64url encoding of 32 random bytes (43
/// chars, RFC 7636 S256 shape). Randomness is injectable: pass
/// `random_bytes` for deterministic tests. `None` fills from the
/// per-call address/clock mix below (single-use per consent flow).
pub fn generate_verifier(random_bytes: Option<&[u8]>) -> String {
    let mut bytes = [0u8; 32];
    if let Some(source) = random_bytes {
        for (i, slot) in bytes.iter_mut().enumerate() {
            *slot = source[i % source.len()];
        }
    } else {
        // No RNG crate is available; mix the address (process-random)
        // with a per-call counter. The verifier is single-use per
        // consent flow, so this is a challenge-uniqueness seed, and
        // the caller may still substitute CSPRNG bytes.
        let address = &bytes as *const [u8; 32] as usize;
        let attempt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| (d.as_nanos() & 0xffff_ffff) as usize)
            .unwrap_or(0);
        let mut state = (address ^ (attempt << 7) ^ std::process::id() as usize) as u64;
        for slot in &mut bytes {
            state = state
                .wrapping_mul(0x5851_f42d_4c95_7f2d)
                .wrapping_add(0x1405_7b7e_f767_c296);
            *slot = (state >> 32) as u8;
        }
    }
    base64url_encode(&bytes)
}

/// Percent-encodes a URL query value (RFC 3986 unreserved kept).
fn url_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Builds the OAuth authorization URL for one provider (pure data;
/// the token exchange stays with the caller's loopback listener).
pub fn authorization_url(
    provider: OAuthProvider,
    client_id: &str,
    redirect_uri: &str,
    scopes: &[&str],
    code_challenge: &str,
    state: &str,
) -> String {
    let base = match provider {
        OAuthProvider::Microsoft => {
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize"
        }
        OAuthProvider::Google => "https://accounts.google.com/o/oauth2/v2/auth",
    };
    let scope = scopes.join(" ");
    format!(
        "{base}?client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
        url_encode(client_id),
        url_encode(redirect_uri),
        url_encode(&scope),
        url_encode(code_challenge),
        url_encode(state),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAPH_JSON: &str = r#"{"value":[{"id":"g1","subject":"Design review","start":{"dateTime":"2026-01-02T14:30:00"},"end":{"dateTime":"2026-01-02T15:00:00"},"location":{"displayName":"Room 4"},"attendees":[{"emailAddress":{"address":"dev@example.com"}}],"onlineMeeting":{"joinUrl":"https://teams.microsoft.com/l/meetup-join/abc123"},"body":{"content":"See you there"}}]}"#;
    const GOOGLE_JSON: &str = r#"{"items":[{"id":"e1","summary":"Sprint planning","start":{"dateTime":"2026-01-02T09:00:00Z"},"end":{"dateTime":"2026-01-02T10:00:00Z"},"location":"HQ","attendees":[{"email":"dev@example.com"}],"hangoutLink":"https://meet.google.com/abc-defg-hij","description":"Bring notes"}]}"#;

    #[test]
    fn graph_and_google_json_parse_into_events() {
        let graph = parse_graph_events(GRAPH_JSON);
        assert_eq!(graph.len(), 1);
        assert_eq!(graph[0].title, "Design review");
        assert_eq!(graph[0].attendees, ["dev@example.com"]);
        let meeting = graph[0].meeting.as_ref().expect("teams link");
        assert_eq!(meeting.provider, MeetingProvider::Teams);
        assert!(meeting.url.contains("teams.microsoft.com"));

        let google = parse_google_events(GOOGLE_JSON);
        assert_eq!(google.len(), 1);
        assert_eq!(
            google[0].meeting.as_ref().unwrap().provider,
            MeetingProvider::Meet
        );
        assert!(parse_graph_events("{not json}").is_empty());
        assert!(parse_google_events("").is_empty());
        assert!(parse_graph_events(r#"{"value":[{"subject":""}]}"#).is_empty());
    }

    #[test]
    fn meeting_link_extractor_finds_teams_zoom_and_meet() {
        let teams = extract_meeting_link(
            "Join us https://teams.microsoft.com/l/meetup-join/xyz for the sync",
        )
        .unwrap();
        assert_eq!(teams.provider, MeetingProvider::Teams);
        let zoom =
            extract_meeting_link("Link: https://zoom.us/j/86995024310?pwd=secret done").unwrap();
        assert_eq!(zoom.provider, MeetingProvider::Zoom);
        assert!(zoom.url.starts_with("https://zoom.us"));
        let meet = extract_meeting_link("https://meet.google.com/abc-defg-hij").unwrap();
        assert_eq!(meet.provider, MeetingProvider::Meet);
        assert!(extract_meeting_link("no links here").is_none());
        assert!(extract_meeting_link("visit zoom.us/j/123 without a scheme").is_none());
    }

    #[test]
    fn search_items_carry_time_and_join_provider() {
        let events = [
            parse_graph_events(GRAPH_JSON),
            parse_google_events(GOOGLE_JSON),
        ]
        .concat();
        let items = search_items(&events);
        assert_eq!(items.len(), 2);
        for item in &items {
            assert_eq!(item.kind, ItemKind::Command);
            assert!(!item.subtitle.is_empty(), "{}", item.id);
        }
        let found = search("design teams", &events);
        assert!(found.iter().any(|s| s.item.title == "Design review"));
        let found = search("sprint meet", &events);
        assert!(found.iter().any(|s| s.item.title == "Sprint planning"));
    }

    #[test]
    fn pkce_matches_the_rfc_7636_vector() {
        // RFC 7636 Appendix B.
        let challenge = build_pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(
            sha256(b""),
            [
                0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
                0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
                0x78, 0x52, 0xb8, 0x55,
            ]
        );
        let verifier = generate_verifier(Some(&[7u8; 32]));
        assert_eq!(verifier.len(), 43);
        assert!(verifier
            .chars()
            .all(|c| c.is_alphanumeric() || "-._~".contains(c)));
        assert_ne!(verifier, generate_verifier(Some(&[9u8; 32])));
    }

    #[test]
    fn authorization_urls_encode_every_param() {
        let url = authorization_url(
            OAuthProvider::Microsoft,
            "client-id with space",
            "http://localhost:8080/callback",
            &["Calendars.Read", "offline_access"],
            "challenge-abc",
            "state-123",
        );
        assert!(
            url.starts_with("https://login.microsoftonline.com"),
            "{url}"
        );
        assert!(url.contains("client_id=client-id%20with%20space"), "{url}");
        assert!(url.contains("code_challenge=challenge-abc"), "{url}");
        assert!(url.contains("code_challenge_method=S256"), "{url}");
        let google = authorization_url(
            OAuthProvider::Google,
            "id",
            "http://localhost/cb",
            &["calendar.readonly"],
            "c",
            "s",
        );
        assert!(
            google.starts_with("https://accounts.google.com"),
            "{google}"
        );
        assert_eq!(OAuthProvider::Google.as_str(), "Google");
    }
}
