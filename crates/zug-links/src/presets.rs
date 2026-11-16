//! Built-in preset quicklink library (QL-01).
//!
//! Raycast ships the same idea ("create a quicklink from a preset").
//! Every preset is a plain URL template with `{argument}` — the same
//! [`ExtendedQuicklink`] the import path produces — so presets render and
//! launch without special handling. [`preset_library`] is the canonical
//! list; [`preset_by_name`] looks one up (case-insensitive).

use crate::model::ExtendedQuicklink;
use crate::template::Template;

/// One built-in preset quicklink.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    /// Display name (unique in the library).
    pub name: String,
    /// URL template; every preset takes `{argument}`.
    pub url_template: String,
    /// One-line description.
    pub description: String,
    /// Raycast-style icon name.
    pub icon_name: String,
}

impl Preset {
    /// The preset as a quicklink ready to render or launch.
    #[must_use]
    pub fn to_extended(&self) -> ExtendedQuicklink {
        ExtendedQuicklink::new(self.name.clone(), self.url_template.clone())
            .with_description(self.description.clone())
            .with_icon_name(self.icon_name.clone())
    }

    /// The preset's parsed template (always valid — asserted by tests).
    pub fn template(&self) -> Result<Template, crate::error::LinksError> {
        Template::parse(&self.url_template)
    }
}

/// The built-in preset quicklinks, in menu order.
#[must_use]
pub fn preset_library() -> Vec<Preset> {
    let preset = |name: &str, url_template: &str, description: &str, icon_name: &str| Preset {
        name: name.to_owned(),
        url_template: url_template.to_owned(),
        description: description.to_owned(),
        icon_name: icon_name.to_owned(),
    };
    vec![
        preset(
            "Google search",
            "https://www.google.com/search?q={argument}",
            "Search Google for the query",
            "globe",
        ),
        preset(
            "GitHub search",
            "https://github.com/search?q={argument}",
            "Search GitHub for the query",
            "github",
        ),
        preset(
            "YouTube search",
            "https://www.youtube.com/results?search_query={argument}",
            "Search YouTube for the query",
            "youtube",
        ),
        preset(
            "MDN search",
            "https://developer.mozilla.org/en-US/search?q={argument}",
            "Search MDN Web Docs for the query",
            "mdn",
        ),
        preset(
            "Rust Docs search",
            "https://docs.rs/search?q={argument}",
            "Search docs.rs for the crate or item",
            "rust",
        ),
        preset(
            "crates.io search",
            "https://crates.io/search?q={argument}",
            "Search crates.io for the query",
            "crates",
        ),
        preset(
            "Stack Overflow search",
            "https://stackoverflow.com/search?q={argument}",
            "Search Stack Overflow for the query",
            "stackoverflow",
        ),
        preset(
            "Wikipedia search",
            "https://en.wikipedia.org/w/index.php?search={argument}",
            "Search Wikipedia for the query",
            "wikipedia",
        ),
        preset(
            "DuckDuckGo search",
            "https://duckduckgo.com/?q={argument}",
            "Search DuckDuckGo for the query",
            "duck",
        ),
        preset(
            "Reddit search",
            "https://www.reddit.com/search/?q={argument}",
            "Search Reddit for the query",
            "reddit",
        ),
        preset(
            "ChatGPT search",
            "https://chatgpt.com/?q={argument}",
            "Ask ChatGPT the query",
            "chatgpt",
        ),
        preset(
            "Google Maps search",
            "https://www.google.com/maps/search/?api=1&query={argument}",
            "Search Google Maps for the query",
            "maps",
        ),
    ]
}

/// The preset named `name` (case-insensitive), if any.
#[must_use]
pub fn preset_by_name(name: &str) -> Option<Preset> {
    preset_library()
        .into_iter()
        .find(|preset| preset.name.eq_ignore_ascii_case(name))
}

/// `true` when the library lists `name` (case-insensitive).
#[must_use]
pub fn is_preset(name: &str) -> bool {
    preset_by_name(name).is_some()
}

/// Every preset as an [`ExtendedQuicklink`] (the importable shape).
#[must_use]
pub fn preset_quicklinks() -> Vec<ExtendedQuicklink> {
    preset_library().iter().map(Preset::to_extended).collect()
}

/// Guards the library invariant: non-empty unique names + parseable
/// templates that all take `{argument}`.
///
/// Returns the first violation description, if any.
#[must_use]
pub fn validate_library() -> Option<String> {
    let library = preset_library();
    if library.is_empty() {
        return Some("preset library is empty".to_owned());
    }
    let mut seen = std::collections::HashSet::new();
    for preset in &library {
        if preset.name.trim().is_empty() {
            return Some("preset has a blank name".to_owned());
        }
        if !seen.insert(preset.name.to_ascii_lowercase()) {
            return Some(format!("duplicate preset name {:?}", preset.name));
        }
        if preset.icon_name.trim().is_empty() {
            return Some(format!("preset {:?} has a blank icon", preset.name));
        }
        match preset.template() {
            Ok(template) => {
                let has_argument = template.placeholders().iter().any(|placeholder| {
                    matches!(
                        &placeholder.kind,
                        crate::template::PlaceholderKind::Positional(0)
                    )
                });
                if !has_argument {
                    return Some(format!(
                        "preset {:?} template lacks {{argument}}",
                        preset.name
                    ));
                }
            }
            Err(err) => return Some(format!("preset {:?}: {err}", preset.name)),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::DeterministicContext;

    #[test]
    fn library_satisfies_its_invariants() {
        assert_eq!(validate_library(), None);
        let library = preset_library();
        // The Raycast-parity headliners from the task are present.
        for name in [
            "Google search",
            "GitHub search",
            "YouTube search",
            "MDN search",
            "Rust Docs search",
        ] {
            assert!(is_preset(name), "{name:?} must be a preset");
        }
        let names: std::collections::HashSet<_> =
            library.iter().map(|preset| preset.name.as_str()).collect();
        assert_eq!(names.len(), library.len(), "preset names are unique");
    }

    #[test]
    fn every_preset_renders_an_encoded_search_url() {
        let context = DeterministicContext::new(None, 0, "uuid");
        for preset in preset_library() {
            let rendered = preset
                .template()
                .unwrap()
                .render(&["a b"], &[], &context)
                .unwrap();
            assert!(
                rendered.contains("a%20b"),
                "{:?} -> {rendered}",
                preset.name
            );
            assert!(
                rendered.starts_with("https://"),
                "{:?} -> {rendered}",
                preset.name
            );
        }
    }

    #[test]
    fn lookup_is_case_insensitive_and_presets_convert_cleanly() {
        let preset = preset_by_name("github SEARCH").expect("lookup");
        assert_eq!(
            preset.url_template,
            "https://github.com/search?q={argument}"
        );
        let extended = preset.to_extended();
        assert_eq!(extended.icon_name, "github");
        assert_eq!(extended.url, preset.url_template);
        // Presets survive a Raycast export/import round-trip.
        let json =
            crate::import_export::export_raycast_json(std::slice::from_ref(&extended)).unwrap();
        let back = crate::import_export::import_raycast_json(&json).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, extended.name);
        assert_eq!(back[0].url, extended.url);

        assert!(preset_by_name("no such preset").is_none());
        assert_eq!(preset_quicklinks().len(), preset_library().len());
    }
}
