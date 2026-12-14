//! Zero-key live web grounding (AI-10 companion).
//!
//! A super-lightweight, fast live-internet lookup using DuckDuckGo's HTML
//! endpoint (`https://html.duckduckgo.com/html/`) — no API key, no extra
//! dependency, and a 4-second timeout. [`needs_web_search`] is the pure
//! heuristic the prompt layer runs before deciding to hit the network;
//! [`parse_ddg_html`] is the pure offline parser for the endpoint's result
//! HTML; [`search_web_live`] wires the two together behind
//! [`zug_platform::skip_if_dry_run`] so lab/tests always get an empty
//! result and never touch the network; [`format_web_grounding`] renders
//! the citations as a compact, numbered context block the LLM can cite.
//!
//! Everything except the one blocking HTTP call is pure and unit-tested
//! offline with canned DuckDuckGo HTML.

use crate::transport::PooledClient;

use crate::tools::{collapse_ws, decode_entities};

/// DuckDuckGo HTML search endpoint (no key required).
const DDG_HTML_ENDPOINT: &str = "https://html.duckduckgo.com/html/";

/// Browser User-Agent for the DuckDuckGo request (the endpoint serves a
/// captcha page to bare clients).
const DDG_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

/// Default result cap when the caller passes `0`.
const DEFAULT_MAX_RESULTS: usize = 4;

/// One live web citation from a search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebCitation {
    /// Result title (HTML-stripped, entities decoded).
    pub title: String,
    /// Absolute result URL (`uddg=` redirects decoded).
    pub url: String,
    /// One-line snippet (HTML-stripped, entities decoded).
    pub snippet: String,
}

// ---- needs_web_search heuristic ------------------------------------------

/// Multi-word live cues (matched as substrings against the lowercased
/// query — phrases like `"price of"` are unambiguous).
const LIVE_PHRASES: &[&str] = &[
    "price of",
    "cost of",
    "how much is",
    "who won",
    "what is the current",
    "look up",
    "look it up",
    "search for",
    "search the web",
    "release date",
    "real-time",
    "real time",
    "realtime",
    "this morning",
    "last night",
    "this week",
    "this month",
    "this year",
    "breaking news",
    "what happened",
    "who is the",
    "who's the",
    "what time is",
    "what day is",
    "score of",
    "game score",
    "exchange rate",
];

/// Single-word live cues (matched on word boundaries so `"newsletter"` and
/// `"livestock"` do not false-positive).
const LIVE_WORDS: &[&str] = &[
    "today",
    "latest",
    "current",
    "currently",
    "news",
    "weather",
    "forecast",
    "stock",
    "stocks",
    "price",
    "prices",
    "score",
    "scores",
    "winner",
    "winning",
    "champion",
    "election",
    "president",
    "bitcoin",
    "btc",
    "ethereum",
    "eth",
    "headline",
    "headlines",
    "yesterday",
    "tomorrow",
    "tonight",
    "upcoming",
    "live",
    "now",
];

/// Pure coding / writing / screen cues. A query mentioning one of these
/// (with no live cue) never needs a lookup. Live cues take priority:
/// "write a headline about today's news" is still live (it contains
/// `"today"`), while "write a rust function" has no live cue at all.
const PURE_WORDS: &[&str] = &[
    "screenshot",
    "typo",
    "grammar",
    "python",
    "rust function",
    "javascript",
    "typescript",
    "kotlin",
    "golang",
];

/// Whether `query` asks for live / recent / real-world data the model
/// cannot know from training data (today's news, prices, scores, the
/// current date, …) — as opposed to a pure coding, math, writing, or
/// screen question that needs no lookup.
///
/// Pure and offline: tokenizes the lowercased query into words and matches
/// [`LIVE_PHRASES`] / [`LIVE_WORDS`] (plus bare-year cues `2025` / `2026`
/// for "what happened in 2025" style queries). Bare years must stand alone
/// (not as part of a larger number); [`PURE_WORDS`] only matter when no
/// live cue is present, so live takes priority by design.
pub fn needs_web_search(query: &str) -> bool {
    let lower = query.to_ascii_lowercase();
    let trimmed = lower.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Casual greetings / small talk never need a web search even if they
    // contain "today" (e.g. "how are you today").
    const SMALL_TALK: &[&str] = &[
        "how are you",
        "how's it going",
        "hows it going",
        "what's up",
        "whats up",
        "good morning",
        "good afternoon",
        "good evening",
        "hello",
        "hey there",
    ];
    if SMALL_TALK.iter().any(|g| trimmed.starts_with(g)) {
        return false;
    }
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    // Word-boundary live cues: today's news, the current price, …
    let has_live = words.iter().any(|word| LIVE_WORDS.contains(word))
        // Phrase cues: "price of BTC", "who won the game", "what is the
        // current time", …
        || LIVE_PHRASES.iter().any(|phrase| lower.contains(phrase))
        // Bare recent years: "what happened in 2025" / "best phones 2026".
        || words.iter().any(|word| *word == "2025" || *word == "2026");
    if has_live {
        return true;
    }
    // No live cue: pure coding / writing / screen questions stay offline.
    // (The explicit pure-cue check documents that decision — a bare
    // "search" instruction without any live content, e.g. "search my
    // python code for the typo", still answers offline.)
    if PURE_WORDS.iter().any(|cue| lower.contains(cue)) {
        return false;
    }
    false
}

// ---- DuckDuckGo HTML parsing (pure, offline) ------------------------------

/// Parses DuckDuckGo HTML search results into [`WebCitation`]s.
///
/// Handles the `html.duckduckgo.com/html/` shape: `<a class="result__a"
/// href="…">Title</a>` anchors (the href is usually a
/// `//duckduckgo.com/l/?uddg=<percent-encoded-url>` redirect, which is
/// decoded) followed by `<a class="result__snippet">…</a>`. Titles and
/// snippets are HTML-stripped and entity-decoded via
/// [`crate::tools::decode_entities`] / [`crate::tools::collapse_ws`].
/// Malformed or ad rows are skipped; never panics on arbitrary input.
pub fn parse_ddg_html(html: &str, max_results: usize) -> Vec<WebCitation> {
    let mut citations = Vec::new();
    let mut cursor = 0usize;
    while citations.len() < max_results {
        // Next result anchor.
        let Some(title_start) = html[cursor..].find("result__a") else {
            break;
        };
        let anchor_at = cursor + title_start;
        // The href must precede the class in the same <a …> tag; search
        // backwards a little for the opening '<a'. DDG emits:
        //   <a rel="nofollow" class="result__a" href="…">Title</a>
        let tag_open = html[..anchor_at].rfind('<').unwrap_or(anchor_at);
        let Some(tag_close_rel) = html[tag_open..].find('>') else {
            cursor = anchor_at + "result__a".len();
            continue;
        };
        let tag_end = tag_open + tag_close_rel + 1;
        let tag = &html[tag_open..tag_end];
        if !tag.starts_with("<a") {
            cursor = tag_end;
            continue;
        }
        let Some(href_raw) = extract_attr(tag, "href") else {
            cursor = tag_end;
            continue;
        };
        let href = decode_entities(&href_raw);
        let url = decode_ddg_redirect(&href);
        // Title = text between the tag's '>' and the next '</a>'.
        let Some(close_rel) = html[tag_end..].find("</a>") else {
            break;
        };
        let title_raw = &html[tag_end..tag_end + close_rel];
        let title = collapse_ws(&decode_entities(&strip_html_tags(title_raw)));
        let after_title = tag_end + close_rel + "</a>".len();
        // Snippet = the next result__snippet before the next result__a.
        let snippet = extract_snippet(html, after_title);
        if !title.is_empty() && !url.is_empty() {
            citations.push(WebCitation {
                title,
                url,
                snippet,
            });
        }
        cursor = after_title;
    }
    citations
}

/// Extracts the `attr="value"` (also single-quoted) attribute from a tag.
fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let end = rest[1..].find(quote)? + 1;
    Some(rest[1..end].to_owned())
}

/// If `href` is a DuckDuckGo redirect (`…uddg=<encoded>&…`), returns the
/// decoded target; otherwise returns the href itself.
fn decode_ddg_redirect(href: &str) -> String {
    let Some(uddg_at) = href.find("uddg=") else {
        return href.to_owned();
    };
    let encoded = &href[uddg_at + "uddg=".len()..];
    let encoded = encoded.split('&').next().unwrap_or(encoded);
    percent_decode(encoded)
}

/// Decodes `%XX` escapes (and `+` → space, as in query strings). Invalid
/// escapes pass through literally.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = |b: u8| -> Option<u8> {
                    match b {
                        b'0'..=b'9' => Some(b - b'0'),
                        b'a'..=b'f' => Some(b - b'a' + 10),
                        b'A'..=b'F' => Some(b - b'A' + 10),
                        _ => None,
                    }
                };
                if i + 2 < bytes.len() {
                    if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                        out.push(hi * 16 + lo);
                        i += 3;
                        continue;
                    }
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Strips `<…>` tags from a fragment (keeps the inner text).
fn strip_html_tags(fragment: &str) -> String {
    let mut out = String::with_capacity(fragment.len());
    let mut rest = fragment;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        match rest[open..].find('>') {
            Some(close) => rest = &rest[open + close + 1..],
            // Unterminated tag: drop the remainder.
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Extracts the first `result__snippet` text after `start`, stopping at the
/// next `result__a` (or end of input) so snippets never bleed across rows.
fn extract_snippet(html: &str, start: usize) -> String {
    let rest = &html[start..];
    let Some(snippet_rel) = rest.find("result__snippet") else {
        return String::new();
    };
    let snippet_at = start + snippet_rel;
    if let Some(next_result) = rest.find("result__a") {
        if snippet_rel > next_result {
            return String::new();
        }
    }
    let Some(open_rel) = html[snippet_at..].find('>') else {
        return String::new();
    };
    let text_start = snippet_at + open_rel + 1;
    let Some(close_rel) = html[text_start..].find("</a>") else {
        return String::new();
    };
    let raw = &html[text_start..text_start + close_rel];
    collapse_ws(&decode_entities(&strip_html_tags(raw)))
}

// ---- live search (dry-run gated) -----------------------------------------

/// Percent-encodes `input` for a query string (unreserved bytes pass
/// through, everything else becomes `%XX`).
fn url_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Zero-key live web search over DuckDuckGo's HTML endpoint.
///
/// Dry-run gated via [`zug_platform::skip_if_dry_run`] (`"web_search_live"` +
/// the query length only — the query text is the user's words and must
/// never land in the dry-run/applied log): under lab / dry-run returns an
/// empty vec without any network access. Outside dry-run, GETs the endpoint
/// with a 4-second timeout and a browser User-Agent, and returns up to
/// `max_results` citations (0 means [`DEFAULT_MAX_RESULTS`]). Never panics
/// on network failure — every error path returns an empty vec.
pub fn search_web_live(query: &str, max_results: usize) -> Vec<WebCitation> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    if zug_platform::skip_if_dry_run(
        "web_search_live",
        format!("query_len={}", query.trim().len()),
    ) {
        return Vec::new();
    }
    let cap = if max_results == 0 {
        DEFAULT_MAX_RESULTS
    } else {
        max_results
    };
    let url = format!(
        "{DDG_HTML_ENDPOINT}?q={}",
        url_encode_component(query.trim())
    );
    static CLIENT: PooledClient = PooledClient::new(4);
    let client = match CLIENT.get() {
        Ok(client) => client,
        Err(_) => return Vec::new(),
    };
    let html = match client
        .get(&url)
        .header(reqwest::header::USER_AGENT, DDG_USER_AGENT)
        .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml")
        .send()
    {
        Ok(response) if response.status().is_success() => match response.text() {
            Ok(text) => text,
            Err(_) => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    parse_ddg_html(&html, cap)
}

// ---- rendering -------------------------------------------------------------

/// Renders `citations` as a compact, numbered grounding block for the
/// prompt: `[1] Title (URL): snippet`, one source per line, with snippets
/// truncated so the block stays token-efficient.
///
/// Returns an empty string when there are no citations (so callers can
/// append it unconditionally).
pub fn format_web_grounding(query: &str, citations: &[WebCitation]) -> String {
    if citations.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "Live web results for \"{}\" (cite sources like [1] in your answer):",
        collapse_ws(query)
    );
    for (index, citation) in citations.iter().enumerate() {
        let snippet = collapse_ws(&citation.snippet);
        let snippet: String = snippet.chars().take(240).collect();
        out.push('\n');
        if snippet.is_empty() {
            out.push_str(&format!(
                "[{}] {} ({})",
                index + 1,
                citation.title,
                citation.url
            ));
        } else {
            out.push_str(&format!(
                "[{}] {} ({}): {}",
                index + 1,
                citation.title,
                citation.url,
                snippet
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- needs_web_search -------------------------------------------------

    #[test]
    fn needs_search_for_live_temporal_and_real_world_queries() {
        for query in [
            "what is the price of bitcoin today?",
            "who won the game last night",
            "latest news about the election",
            "what's the weather in Berlin today",
            "what is the current time in Tokyo",
            "show me the stock price of NVDA",
            "what happened in 2025",
            "best phones of 2026",
            "when is the next apple release date",
            "look up the current ETH price",
            "search for breaking headlines",
            "game score for the finals",
            "what is the current exchange rate for USD EUR",
            "who is the current president",
        ] {
            assert!(needs_web_search(query), "should search: {query}");
        }
    }

    #[test]
    fn needs_search_is_case_insensitive_and_trims() {
        assert!(needs_web_search("TODAY'S NEWS PLEASE"));
        assert!(needs_web_search("  Latest    Bitcoin Price  "));
    }

    #[test]
    fn no_search_for_coding_math_writing_or_screen_questions() {
        for query in [
            "what's on my screen",
            "write a rust function to sort a vec",
            "fix this typo in my email",
            "explain what this python script does",
            "what is the capital of france",
            "how do i take a screenshot on mac",
            "summarize this article I pasted",
            "write a sonnet about the sea",
            "what is 12 times 8",
            "translate this sentence to french",
            "how do I fix a rust borrow error",
            "what does this regex mean",
        ] {
            assert!(!needs_web_search(query), "should not search: {query}");
        }
    }

    #[test]
    fn near_misses_do_not_trigger_live_search() {
        // Substrings of live words inside other words are not cues.
        assert!(!needs_web_search("newsletter template hello"));
        assert!(!needs_web_search("livestock auction rules"));
        assert!(!needs_web_search("community newsletter announcement"));
    }

    #[test]
    fn empty_and_whitespace_queries_do_not_search() {
        assert!(!needs_web_search(""));
        assert!(!needs_web_search("   "));
    }

    // ---- parse_ddg_html ---------------------------------------------------

    const SAMPLE_HTML: &str = r#"
<div class="result">
  <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.bbc.com%2Fnews&amp;rut=abc">BBC News &amp; Headlines</a>
  <a class="result__snippet" href="https://www.bbc.com/news">Top <b>stories</b> today &mdash; &lt;live&gt;</a>
</div>
<div class="result">
  <a class="result__a" href="https://example.com/direct">Direct &quot;Result&quot;</a>
  <a class="result__snippet">Plain snippet text.</a>
</div>
<div class="result">
  <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2Fthird%3Fx%3D1%26y%3D2&amp;rut=z">Third Result</a>
</div>
"#;

    #[test]
    fn parses_title_url_and_snippet_with_entity_decoding() {
        let citations = parse_ddg_html(SAMPLE_HTML, 4);
        assert_eq!(citations.len(), 3, "{citations:?}");
        assert_eq!(citations[0].title, "BBC News & Headlines");
        assert_eq!(citations[0].url, "https://www.bbc.com/news");
        // Tags stripped, entities decoded, &mdash; left as-is by the
        // limited decoder but the comparison is against collapsed text.
        assert!(citations[0].snippet.contains("Top stories today"));
        assert!(citations[0].snippet.contains("<live>"));
        assert_eq!(citations[1].title, "Direct \"Result\"");
        assert_eq!(citations[1].url, "https://example.com/direct");
        assert_eq!(citations[1].snippet, "Plain snippet text.");
        assert_eq!(citations[2].title, "Third Result");
        assert_eq!(citations[2].url, "https://example.org/third?x=1&y=2");
        assert_eq!(citations[2].snippet, "");
    }

    #[test]
    fn respects_max_results_and_skips_garbage() {
        assert_eq!(parse_ddg_html(SAMPLE_HTML, 0).len(), 0);
        assert_eq!(parse_ddg_html(SAMPLE_HTML, 2).len(), 2);
        assert_eq!(parse_ddg_html(SAMPLE_HTML, 99).len(), 3);
        assert!(parse_ddg_html("", 4).is_empty());
        assert!(parse_ddg_html("<html><body>no results</body></html>", 4).is_empty());
        assert!(parse_ddg_html("random <b>markup", 4).is_empty());
    }

    #[test]
    fn percent_decodes_uddg_redirects_including_escapes() {
        assert_eq!(
            percent_decode("https%3A%2F%2Fexample.com%2Fpath%3Fa%3D1%26b%3D2"),
            "https://example.com/path?a=1&b=2"
        );
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("trailing%"), "trailing%");
        assert_eq!(percent_decode("100%25"), "100%");
        assert_eq!(
            decode_ddg_redirect("https://example.com/x"),
            "https://example.com/x"
        );
        assert_eq!(
            decode_ddg_redirect("//duckduckgo.com/l/?uddg=https%3A%2F%2Fa.example&amp;rut=1"),
            "https://a.example"
        );
    }

    #[test]
    fn url_encodes_query_components() {
        assert_eq!(url_encode_component("hello world"), "hello+world");
        assert_eq!(url_encode_component("a&b=c"), "a%26b%3Dc");
        assert_eq!(
            url_encode_component("what's the price?"),
            "what%27s+the+price%3F"
        );
    }

    // ---- search_web_live (dry-run, offline) --------------------------------

    #[test]
    fn search_web_live_is_dry_run_gated_offline() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let prior = std::env::var_os("ZUG_DRY_RUN");
        let _ = zug_platform::log().take();
        std::env::set_var("ZUG_DRY_RUN", "1");
        let results = search_web_live("latest bitcoin price", 4);
        assert!(
            results.is_empty(),
            "dry-run must not hit the network: {results:?}"
        );
        let log = zug_platform::log().take();
        match prior {
            Some(value) => std::env::set_var("ZUG_DRY_RUN", value),
            None => std::env::remove_var("ZUG_DRY_RUN"),
        }
        assert!(
            log.iter().any(|entry| entry.api == "web_search_live"),
            "dry-run must record the search intent: {log:?}"
        );
        // The user's query text itself must never land in the log detail.
        assert!(
            !log.iter().any(|entry| entry.detail.contains("bitcoin")),
            "dry-run detail must not contain the query: {log:?}"
        );
    }

    #[test]
    fn search_web_live_empty_query_short_circuits() {
        assert!(search_web_live("   ", 4).is_empty());
    }

    // ---- format_web_grounding ----------------------------------------------

    #[test]
    fn formats_numbered_citations_with_query_header() {
        let citations = vec![
            WebCitation {
                title: "Bitcoin Price Today".to_owned(),
                url: "https://example.com/btc".to_owned(),
                snippet: "BTC is $97,000 right now.".to_owned(),
            },
            WebCitation {
                title: "BTC News".to_owned(),
                url: "https://example.com/news".to_owned(),
                snippet: String::new(),
            },
        ];
        let grounded = format_web_grounding("bitcoin price", &citations);
        assert!(
            grounded.starts_with("Live web results for \"bitcoin price\""),
            "{grounded}"
        );
        assert!(grounded.contains(
            "[1] Bitcoin Price Today (https://example.com/btc): BTC is $97,000 right now."
        ));
        assert!(grounded.contains("[2] BTC News (https://example.com/news)"));
    }

    #[test]
    fn format_web_grounding_empty_when_no_citations() {
        assert_eq!(format_web_grounding("anything", &[]), "");
    }
}
