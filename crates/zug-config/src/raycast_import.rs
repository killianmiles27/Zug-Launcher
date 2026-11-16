//! Import from Raycast (DATA-03).
//!
//! Raycast users export three machine-readable shapes that import cleanly:
//!
//! * **Snippets JSON** — a JSON array of snippet objects (keyword/title,
//!   text/content, optional description). Aliases are accepted so exports
//!   from different Raycast versions land in the same
//!   [`crate::Snippet`].
//! * **Quicklinks JSON** — a JSON array (or `{"quicklinks": [...]}` map) of
//!   `{name, link, iconName, openWith}`. `link` becomes the quicklink URL;
//!   `iconName`/`openWith` are preserved as a description suffix so no
//!   information is silently dropped.
//! * **`providers.yaml`** — a YAML list of provider maps (`id`/`name`,
//!   `base_url`, optional `models`). There is no `serde_yaml` dependency
//!   (only `serde_json` is available in this crate), so a small,
//!   purpose-built YAML subset parser handles `- key: value` entries,
//!   quoted scalars, and inline `[a, b]` lists.
//!
//! The one-click **`.rayconfig`** export is **not** importable: it is a
//! binary (encrypted/password-protected) archive, not plaintext JSON or
//! YAML. [`import_rayconfig`] (and anything reading a `.rayconfig` file)
//! reports [`ImportError::RayconfigEncrypted`] with a human-readable
//! explanation and the working alternative (re-export snippets/quicklinks
//! as JSON). It never panics and never returns partial data.

use serde::Deserialize;

use crate::types::{Provider, Quicklink, Snippet};

/// Errors from Raycast import parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    /// The payload was not valid JSON for the expected shape (or not
    /// well-formed for the YAML subset parser).
    Malformed {
        /// Which importer failed (`"snippets"`, `"quicklinks"`, `"providers.yaml"`).
        source: String,
        /// Parser message.
        message: String,
    },
    /// The payload is a `.rayconfig` file: a binary encrypted archive.
    /// Snippets/quicklinks must be re-exported as JSON (per-item exports
    /// in Raycast Settings) and imported instead.
    RayconfigEncrypted {
        /// Why it was detected as `.rayconfig` (extension and/or magic).
        detail: String,
    },
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed { source, message } => {
                write!(f, "cannot import {source}: {message}")
            }
            Self::RayconfigEncrypted { detail } => write!(
                f,
                ".rayconfig files are an encrypted binary archive ({detail}) and cannot be \
                 imported directly. In Raycast, open Settings > Snippets (or Quicklinks), \
                 export the item as JSON instead, and import that JSON here."
            ),
        }
    }
}

impl std::error::Error for ImportError {}

/// Heuristic detection of the binary `.rayconfig` format.
///
/// Returns `Some(human-readable detail)` when the payload is (or claims to
/// be) a `.rayconfig`: the `.rayconfig` extension, a ZIP archive signature
/// (`PK\x03\x04`, which Raycast's container uses), or content that is not
/// plausible JSON/YAML text at all. Plain JSON/YAML exports always return
/// `None`, so importers can use this as a pre-flight check without false
/// positives on real exports.
pub fn detect_rayconfig(bytes: &[u8], filename_hint: Option<&str>) -> Option<String> {
    if let Some(name) = filename_hint {
        if name.to_ascii_lowercase().ends_with(".rayconfig") {
            return Some("file name ends in .rayconfig".to_owned());
        }
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return Some("payload starts with a ZIP archive signature".to_owned());
    }
    match String::from_utf8(bytes.to_vec()) {
        Err(_) => Some("payload is not valid UTF-8 text".to_owned()),
        Ok(text) => {
            let trimmed = text.trim_start();
            let looks_like_text = trimmed.starts_with('{')
                || trimmed.starts_with('[')
                || trimmed.starts_with('-')
                || trimmed.contains(':');
            if looks_like_text || trimmed.is_empty() {
                None
            } else {
                Some("payload is not JSON/YAML-shaped text".to_owned())
            }
        }
    }
}

/// Imports a `.rayconfig` payload. Always fails with
/// [`ImportError::RayconfigEncrypted`]: the format is an encrypted binary
/// archive, so the only honest behaviour is to explain and point at the
/// JSON exports.
pub fn import_rayconfig(bytes: &[u8], filename_hint: Option<&str>) -> Result<(), ImportError> {
    let detail = detect_rayconfig(bytes, filename_hint).unwrap_or_else(|| {
        "binary .rayconfig archive (encrypted; no plaintext JSON/YAML inside)".to_owned()
    });
    Err(ImportError::RayconfigEncrypted { detail })
}

// --- snippets JSON ---

#[derive(Debug, Deserialize)]
struct SnippetJson {
    #[serde(default)]
    keyword: Option<String>,
    #[serde(default, alias = "title")]
    title: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default, alias = "content")]
    content: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

/// Parses Raycast snippets JSON (array, or `{ "snippets": [...] }` object).
pub fn import_snippets_json(text: &str) -> Result<Vec<Snippet>, ImportError> {
    let wrapped: Vec<SnippetJson> = parse_json_maybe_wrapped(text, "snippets")?;
    Ok(wrapped
        .into_iter()
        .map(|s| Snippet {
            keyword: s.keyword.or(s.title).unwrap_or_default(),
            text: s.text.or(s.content).unwrap_or_default(),
            description: s.description.unwrap_or_default(),
        })
        .filter(|s| !s.keyword.trim().is_empty() || !s.text.trim().is_empty())
        .collect())
}

/// Parses Raycast quicklinks JSON: array or `{ "quicklinks": [...] }` of
/// `{name, link, iconName, openWith}`. `link` maps to the URL; the icon and
/// open-with application ride along in the description so nothing is lost.
pub fn import_quicklinks_json(text: &str) -> Result<Vec<Quicklink>, ImportError> {
    #[derive(Debug, Deserialize)]
    struct RawCamel {
        #[serde(default)]
        name: Option<String>,
        #[serde(default, alias = "link", alias = "url")]
        link: Option<String>,
        #[serde(default, rename = "iconName")]
        icon_name: Option<String>,
        #[serde(default, rename = "openWith")]
        open_with: Option<String>,
        #[serde(default)]
        description: Option<String>,
    }

    let rows: Vec<serde_json::Value> = parse_json_maybe_wrapped(text, "quicklinks")?;
    let mut out = Vec::new();
    for row in rows {
        let camel: RawCamel = serde_json::from_value(row).map_err(|e| ImportError::Malformed {
            source: "quicklinks".to_owned(),
            message: e.to_string(),
        })?;
        let name = camel.name.unwrap_or_default();
        let url = camel.link.unwrap_or_default();
        if name.trim().is_empty() && url.trim().is_empty() {
            continue;
        }
        let mut description = camel.description.unwrap_or_default();
        if let Some(icon) = camel.icon_name.filter(|s| !s.is_empty()) {
            if description.is_empty() {
                description = format!("icon: {icon}");
            } else {
                description.push_str(&format!(" (icon: {icon})"));
            }
        }
        if let Some(opener) = camel.open_with.filter(|s| !s.is_empty()) {
            if description.is_empty() {
                description = format!("open with: {opener}");
            } else {
                description.push_str(&format!(" (open with: {opener})"));
            }
        }
        out.push(Quicklink {
            name,
            url,
            description,
        });
    }
    Ok(out)
}

fn parse_json_maybe_wrapped<T: for<'de> Deserialize<'de>>(
    text: &str,
    key: &str,
) -> Result<Vec<T>, ImportError> {
    let malformed = |message: String| ImportError::Malformed {
        source: key.to_owned(),
        message,
    };
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| malformed(e.to_string()))?;
    match value {
        serde_json::Value::Array(_) => {
            serde_json::from_value(value).map_err(|e| malformed(e.to_string()))
        }
        serde_json::Value::Object(_) => {
            // Wrapped form: { "snippets": [...] } / { "quicklinks": [...] }.
            let mut wrapper: std::collections::BTreeMap<String, Vec<T>> =
                serde_json::from_value(value).map_err(|e| malformed(e.to_string()))?;
            if let Some((_, items)) = wrapper.pop_first() {
                return Ok(items);
            }
            Err(malformed(
                "empty JSON object: expected an array or { \"<key>\": [...] }".into(),
            ))
        }
        _ => Err(malformed(
            "expected a JSON array (or an object wrapping one)".into(),
        )),
    }
}

// --- providers.yaml (tiny subset parser; no serde_yaml dep) ---

/// Imports a Raycast `providers.yaml` (a YAML list of provider maps).
///
/// Supports the subset Raycast emits: `- key: value` list items, `key:
/// value` pairs, double/single-quoted scalars, and inline `[a, b]` lists
/// for `models`. Comments (`#`) and blank lines are ignored. Unknown keys
/// are ignored (forward compatibility — they never fail the import).
/// Anything outside the subset yields [`ImportError::Malformed`], never a
/// panic.
pub fn import_providers_yaml(text: &str) -> Result<Vec<Provider>, ImportError> {
    let malformed = |message: String| ImportError::Malformed {
        source: "providers.yaml".to_owned(),
        message,
    };

    let mut providers: Vec<Provider> = Vec::new();
    let mut current: Option<Provider> = None;

    for (line_no, raw_line) in text.lines().enumerate() {
        let line = raw_line.split('#').next().unwrap_or("").trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let pair = if let Some(rest) = trimmed.strip_prefix('-') {
            if let Some(done) = current.take() {
                providers.push(done);
            }
            let rest = rest.trim();
            if rest.is_empty() {
                current = Some(Provider::default());
                continue;
            }
            current = Some(Provider::default());
            rest
        } else {
            trimmed
        };
        let (key, value) = pair.split_once(':').ok_or_else(|| {
            malformed(format!(
                "line {}: expected `key: value`, found `{pair}`",
                line_no + 1
            ))
        })?;
        let key = key.trim();
        let value = unquote(value.trim());
        let slot = current.get_or_insert_with(Provider::default);
        match key {
            "id" | "name" => slot.name = value,
            "base_url" | "baseUrl" | "url" => slot.base_url = value,
            "models" => slot.models = parse_inline_list(&value),
            _ => {}
        }
    }
    if let Some(done) = current.take() {
        providers.push(done);
    }
    providers.retain(|p| !p.name.trim().is_empty() || !p.base_url.trim().is_empty());
    Ok(providers)
}

fn unquote(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        v[1..v.len() - 1].to_owned()
    } else {
        v.to_owned()
    }
}

fn parse_inline_list(value: &str) -> Vec<String> {
    let v = value.trim();
    if v.starts_with('[') && v.ends_with(']') {
        v[1..v.len() - 1]
            .split(',')
            .map(|item| unquote(item.trim()))
            .filter(|s| !s.is_empty())
            .collect()
    } else if v.is_empty() {
        Vec::new()
    } else {
        vec![unquote(v)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_snippet_json_array() {
        let json = r#"[
            {"keyword": "hdr", "text": "Toggle HDR", "description": "HDR switch"},
            {"title": "sigh", "content": "custom text"}
        ]"#;
        let snippets = import_snippets_json(json).unwrap();
        assert_eq!(snippets.len(), 2);
        assert_eq!(snippets[0].keyword, "hdr");
        assert_eq!(snippets[0].text, "Toggle HDR");
        assert_eq!(snippets[0].description, "HDR switch");
        assert_eq!(snippets[1].keyword, "sigh");
        assert_eq!(snippets[1].text, "custom text");
    }

    #[test]
    fn imports_wrapped_snippet_object() {
        let json = r#"{"snippets": [{"keyword": "hi", "text": "Hello"}]}"#;
        let snippets = import_snippets_json(json).unwrap();
        assert_eq!(snippets.len(), 1);
        assert_eq!(snippets[0].keyword, "hi");
    }

    #[test]
    fn imports_quicklinks_with_icon_and_open_with() {
        let json = r#"[
            {"name": "GitHub", "link": "https://github.com/?q={argument}",
             "iconName": "github", "openWith": "Arc"},
            {"name": "Docs", "link": "https://example.com/docs"}
        ]"#;
        let links = import_quicklinks_json(json).unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].name, "GitHub");
        assert_eq!(links[0].url, "https://github.com/?q={argument}");
        assert!(
            links[0].description.contains("github"),
            "icon preserved: {:?}",
            links[0]
        );
        assert!(
            links[0].description.contains("Arc"),
            "openWith preserved: {:?}",
            links[0]
        );
        assert_eq!(links[1].description, "");
    }

    #[test]
    fn imports_providers_yaml_list() {
        let yaml = r#"
# Raycast providers export
- id: openai
  base_url: https://api.openai.com/v1
  models: [gpt-5, gpt-5-mini]
- name: "Local Ollama"
  base_url: http://localhost:11434/v1
"#;
        let providers = import_providers_yaml(yaml).unwrap();
        assert_eq!(providers.len(), 2);
        assert_eq!(providers[0].name, "openai");
        assert_eq!(providers[0].base_url, "https://api.openai.com/v1");
        assert_eq!(providers[0].models, vec!["gpt-5", "gpt-5-mini"]);
        assert_eq!(providers[1].name, "Local Ollama");
        assert_eq!(providers[1].base_url, "http://localhost:11434/v1");
    }

    #[test]
    fn rayconfig_is_detected_and_reported_gracefully() {
        let zip_like = [b'P', b'K', 0x03, 0x04, 0x00, 0xff];
        let err = import_rayconfig(&zip_like, Some("export.rayconfig")).unwrap_err();
        assert!(
            matches!(err, ImportError::RayconfigEncrypted { .. }),
            "{err:?}"
        );
        assert!(
            err.to_string().contains("JSON"),
            "offers the working alternative: {err}"
        );
        assert!(detect_rayconfig(br#"[{"keyword":"hi"}]"#, None).is_none());
        assert!(detect_rayconfig(b"- id: x\n  base_url: y", None).is_none());
    }

    #[test]
    fn malformed_imports_error_without_panicking() {
        assert!(matches!(
            import_snippets_json("{not json"),
            Err(ImportError::Malformed { .. })
        ));
        assert!(matches!(
            import_quicklinks_json("42"),
            Err(ImportError::Malformed { .. })
        ));
        assert!(matches!(
            import_providers_yaml("no colon here"),
            Err(ImportError::Malformed { .. })
        ));
    }
}
