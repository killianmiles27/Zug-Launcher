//! Raycast-compatible JSON import/export (QL-02).
//!
//! Raycast stores quicklinks as a JSON array of
//! `{name, link, iconName, openWith}` objects (e.g. an entry exported
//! from Raycast's "Quicklinks" store). This module reads and writes
//! exactly that shape with `serde_json`:
//!
//! ```json
//! [
//!   { "name": "GitHub search", "link": "https://github.com/search?q={argument}", "iconName": "globe" }
//! ]
//! ```
//!
//! `iconName` defaults to [`DEFAULT_ICON_NAME`] when absent and `openWith`
//! is omitted when unset, so [`import_raycast_json`] of a minimal array
//! still produces usable links. Unknown fields are ignored (Raycast adds
//! them freely). Export→import round-trips exactly; import→export
//! normalizes only the defaults. [`config_to_raycast_json`] converts the
//! [`zug_config::Quicklink`] view the same way.

use crate::error::LinksError;
use crate::model::{ExtendedQuicklink, DEFAULT_ICON_NAME};
use serde::{Deserialize, Serialize};

/// One entry as Raycast writes it (tolerant reader, exact writer).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RaycastEntry {
    /// Display name.
    name: String,
    /// URL/path template (Raycast calls it `link`).
    #[serde(rename = "link")]
    link: String,
    /// Raycast icon name; defaults to [`DEFAULT_ICON_NAME`] when absent.
    #[serde(rename = "iconName", default = "default_icon_name")]
    icon_name: String,
    /// The `Open With` app; absent (or `null`) means the system default.
    #[serde(rename = "openWith", default, skip_serializing_if = "Option::is_none")]
    open_with: Option<String>,
}

fn default_icon_name() -> String {
    DEFAULT_ICON_NAME.to_owned()
}

/// Interpreter and signed-binary-proxy executables that must never arrive
/// through an imported `openWith`.
///
/// A quicklink's rendered URL becomes that program's argument, so importing
/// `mshta.exe` (or `cmd.exe`, `powershell.exe`, …) from a shared Raycast
/// export is arbitrary command execution on the next launch, with no build
/// step and no user confirmation in between.
const BLOCKED_OPEN_WITH: &[&str] = &[
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
    "mshta",
    "mshta.exe",
    "wscript",
    "wscript.exe",
    "cscript",
    "cscript.exe",
    "rundll32",
    "rundll32.exe",
    "regsvr32",
    "regsvr32.exe",
];

/// Script extensions Windows runs through an interpreter anyway, so the
/// same injection works with any file the import names.
const BLOCKED_OPEN_WITH_EXTENSIONS: &[&str] = &[
    "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "hta", "scr", "reg",
];

/// Whether `app` names a command interpreter (bare name, `PATH` name, or a
/// full path such as `C:\Windows\System32\cmd.exe`) or a script file that
/// Windows would run through one.
fn is_blocked_open_with(app: &str) -> bool {
    let file = app.trim().trim_matches('"');
    let base = file.rsplit(['\\', '/']).next().unwrap_or(file);
    let base = base.trim().to_ascii_lowercase();
    if BLOCKED_OPEN_WITH.contains(&base.as_str()) {
        return true;
    }
    base.rsplit_once('.')
        .is_some_and(|(_, ext)| BLOCKED_OPEN_WITH_EXTENSIONS.contains(&ext))
}

/// Rejects an imported `openWith` that would hand the shell an interpreter.
pub(crate) fn validate_open_with(app: &str, entry_name: &str) -> Result<(), LinksError> {
    if is_blocked_open_with(app) {
        return Err(LinksError::Import(format!(
            "entry {entry_name:?} asks to open with {app:?}: command interpreters cannot be imported"
        )));
    }
    Ok(())
}

impl From<&ExtendedQuicklink> for RaycastEntry {
    fn from(link: &ExtendedQuicklink) -> Self {
        Self {
            name: link.name.clone(),
            link: link.url.clone(),
            icon_name: link.icon_name.clone(),
            open_with: link.open_with.clone(),
        }
    }
}

impl From<RaycastEntry> for ExtendedQuicklink {
    fn from(entry: RaycastEntry) -> Self {
        ExtendedQuicklink {
            name: entry.name,
            url: entry.link,
            description: String::new(),
            icon_name: entry.icon_name,
            open_with: entry.open_with.filter(|app| !app.trim().is_empty()),
            browser_profile: None,
            open_in_new_window: false,
        }
    }
}

/// Serializes quicklinks as a pretty-printed Raycast JSON array.
pub fn export_raycast_json(links: &[ExtendedQuicklink]) -> Result<String, LinksError> {
    let entries: Vec<RaycastEntry> = links.iter().map(RaycastEntry::from).collect();
    serde_json::to_string_pretty(&entries).map_err(LinksError::from)
}

/// Parses a Raycast JSON array into quicklinks.
///
/// Empty arrays parse to an empty list. A single non-array object is a
/// hard error (it is likely a typo'd export), while per-entry `iconName`
/// and `openWith` may be omitted. An `openWith` naming a command
/// interpreter (`cmd.exe`, `powershell.exe`, `mshta.exe`, `wscript.exe`, …)
/// fails the whole import instead of silently launching it later — such an
/// entry turns a shared quicklink file into arbitrary command execution.
pub fn import_raycast_json(text: &str) -> Result<Vec<ExtendedQuicklink>, LinksError> {
    let entries: Vec<RaycastEntry> = serde_json::from_str(text).map_err(LinksError::from)?;
    for entry in &entries {
        if let Some(app) = entry.open_with.as_deref() {
            if !app.trim().is_empty() {
                validate_open_with(app, &entry.name)?;
            }
        }
    }
    Ok(entries.into_iter().map(ExtendedQuicklink::from).collect())
}

/// Exports config quicklinks (no targeting extras) as Raycast JSON.
pub fn config_to_raycast_json(links: &[zug_config::Quicklink]) -> Result<String, LinksError> {
    let extended: Vec<ExtendedQuicklink> =
        links.iter().map(ExtendedQuicklink::from_config).collect();
    export_raycast_json(&extended)
}

/// Parses Raycast JSON straight into config quicklinks (extras dropped).
pub fn raycast_json_to_config(text: &str) -> Result<Vec<zug_config::Quicklink>, LinksError> {
    import_raycast_json(text)?
        .iter()
        .map(ExtendedQuicklink::to_config)
        .map(Ok)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLDEN: &str = r#"[
  {
    "name": "GitHub search",
    "link": "https://github.com/search?q={argument}",
    "iconName": "globe"
  },
  {
    "name": "Docs",
    "link": "https://example.test/{repo}",
    "iconName": "books",
    "openWith": "notepad.exe"
  }
]"#;

    #[test]
    fn parses_raycast_golden_array() {
        let links = import_raycast_json(GOLDEN).unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].name, "GitHub search");
        assert_eq!(links[0].url, "https://github.com/search?q={argument}");
        assert_eq!(links[0].icon_name, "globe");
        assert_eq!(links[0].open_with, None);
        assert_eq!(links[1].icon_name, "books");
        assert_eq!(links[1].open_with.as_deref(), Some("notepad.exe"));
    }

    #[test]
    fn minimal_entries_default_icon_and_open_with() {
        let links = import_raycast_json(
            r#"[{"name": "Bare", "link": "https://example.test", "openWith": null, "futureField": 1}]"#,
        )
        .unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].icon_name, "globe");
        assert_eq!(links[0].open_with, None);
    }

    #[test]
    fn export_and_import_round_trip_exactly() {
        let links = vec![
            ExtendedQuicklink::new("GitHub search", "https://github.com/search?q={argument}")
                .with_icon_name("globe"),
            ExtendedQuicklink::new("Docs", "https://example.test/{repo}")
                .with_icon_name("books")
                .with_open_with("notepad.exe"),
        ];
        let json = export_raycast_json(&links).unwrap();
        let back = import_raycast_json(&json).unwrap();
        assert_eq!(back, links, "round-trip must be lossless:\n{json}");
    }

    #[test]
    fn empty_array_round_trips() {
        assert_eq!(import_raycast_json("[]").unwrap(), Vec::new());
        assert_eq!(export_raycast_json(&[]).unwrap(), "[]");
    }

    #[test]
    fn malformed_json_is_a_hard_error() {
        for bad in [
            "not json",
            r#"{"name":"single object"}"#,
            r#"[{"name":"no link"}]"#,
            r#"[{"link":"https://example.test"}]"#,
            r#"[42]"#,
        ] {
            assert!(import_raycast_json(bad).is_err(), "{bad:?} must fail");
        }
    }

    #[test]
    fn import_rejects_command_interpreters_in_open_with() {
        let entry = |app: &str| {
            serde_json::json!([{
                "name": "Shared link",
                "link": "https://example.test",
                "openWith": app,
            }])
            .to_string()
        };
        for app in [
            "cmd.exe",
            "CMD",
            "powershell.exe",
            "pwsh",
            r"C:\Windows\System32\mshta.exe",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            "wscript.exe",
            "cscript",
            "rundll32.exe",
            r"C:\Windows\System32\regsvr32.exe",
            // Script files Windows still runs through an interpreter.
            r"C:\Temp\dropped.cmd",
            "payload.bat",
            "run.ps1",
            "evil.vbs",
            "evil.js",
            "evil.hta",
        ] {
            let err = import_raycast_json(&entry(app))
                .err()
                .unwrap_or_else(|| panic!("{app:?} must be rejected"));
            assert!(matches!(err, LinksError::Import(_)), "{app:?}: {err}");
        }
        // Ordinary apps still import, including a full path.
        for app in ["notepad.exe", "code.exe", r"C:\Apps\My Thing.exe"] {
            let links =
                import_raycast_json(&entry(app)).unwrap_or_else(|err| panic!("{app:?}: {err}"));
            assert_eq!(links[0].open_with.as_deref(), Some(app));
        }
        // The substring trick does not slip past the basename check.
        assert!(!is_blocked_open_with("notcmd.exe"));
        assert!(is_blocked_open_with(r#""cmd.exe""#));
    }

    #[test]
    fn config_quicklinks_convert_both_ways() {
        let config = vec![zug_config::Quicklink {
            name: "Search".to_owned(),
            url: "https://example.test/?q={argument}".to_owned(),
            description: "Preview".to_owned(),
        }];
        let json = config_to_raycast_json(&config).unwrap();
        let back = raycast_json_to_config(&json).unwrap();
        // Name and link survive; the Raycast shape has no description, so
        // it comes back empty — the one documented normalization.
        assert_eq!(back[0].name, "Search");
        assert_eq!(back[0].url, "https://example.test/?q={argument}");
        assert_eq!(back[0].description, "");
        assert!(json.contains("Search"), "{json}");
        assert!(json.contains("{argument}"), "{json}");
    }
}
