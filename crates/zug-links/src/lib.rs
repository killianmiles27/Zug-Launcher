//! Quicklinks with arguments, presets, favicons, import/export (QL-*).
//!
//! What lives here:
//!
//! * [`template`] — URL/path templates with positional `{argument}`,
//!   named `{arg}` / `{arg|default:...}` and dynamic placeholders
//!   (`{clipboard}`, `{date}`, `{uuid}`, …) resolved through an injectable
//!   [`template::LinkContext`] (`FakeClock`-anchored for lab determinism).
//!   Substitutions are percent-encoded; URLs validate with `url`.
//! * [`model`] — [`model::ExtendedQuicklink`], the rich model over
//!   `zug_config::Quicklink` (targeting extras, config conversion).
//! * [`presets`] — the built-in preset library (`Google`, `GitHub`,
//!   `YouTube`, `MDN`, `Rust Docs`, …).
//! * [`launch`] — dry-run-gated execution through an injectable
//!   [`launch::CommandRunner`] (production `ShellExecuteW` via
//!   `zug-platform`, fake in tests) with browser-profile and `Open With`
//!   targets. No `unsafe` in this crate.
//! * [`favicon`] — origin-keyed favicon cache with an injectable
//!   [`favicon::HttpFetcher`] seam; the production reqwest fetcher is
//!   dry-run gated so lab/tests never touch the network.
//! * [`import_export`] — Raycast-compatible JSON `{name, link, iconName,
//!   openWith}` import/export that round-trips through `zug-config`.
//! * [`tabs`] — [`tabs::ExistingTabMatcher`] + [`tabs::BrowserTabBridge`]
//!   to prefer an already-open Chromium tab before launching a new one.
//!
//! Coordinator wiring note: the launcher shell does not surface quicklink
//! rows yet (that integration point lives in `crates/zug-app`, outside
//! this crate). Until it does, [`preset_quicklinks`] is the importable
//! seed list and the QL lab scenarios are shell smoke shots — all
//! rendering/execution behaviour is proved by the unit tests here, the
//! same evidence pattern as `lab/scenarios/clip-01.toml`.

#![forbid(unsafe_code)]

pub mod error;
pub mod favicon;
pub mod import_export;
pub mod launch;
pub mod model;
pub mod presets;
pub mod tabs;
pub mod template;

pub use error::LinksError;
pub use favicon::{
    favicon_url_for, fetch_favicon, origin_for, FakeFetcher, FaviconCache, FetchedIcon,
    HttpFetcher, ReqwestFetcher, DEFAULT_CACHE_ENTRIES, MAX_ICON_BYTES,
};
pub use import_export::{
    config_to_raycast_json, export_raycast_json, import_raycast_json, raycast_json_to_config,
};
pub use launch::{
    build_launch_command, launch_url, validate_launch_target, CommandRunner, FakeRunner,
    LaunchCommand, LaunchOutcome, LaunchTarget, PlatformRunner, DEFAULT_BROWSER_EXE,
};
pub use model::{ExtendedQuicklink, DEFAULT_ICON_NAME};
pub use presets::{is_preset, preset_by_name, preset_library, preset_quicklinks, Preset};
pub use tabs::{
    glob_match, normalize_url, record_tab_activation, urls_match, BrowserTab, BrowserTabBridge,
    ExistingTabMatcher, InMemoryBridge, StubTabBridge,
};
pub use template::{
    percent_encode_component, random_uuid, DeterministicContext, FakeClockContext, LinkContext,
    Placeholder, PlaceholderKind, Segment, Template, DYNAMIC_NAMES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_root_re_exports_resolve() {
        // Every public re-export used below must exist and be usable.
        assert_eq!(DEFAULT_BROWSER_EXE, "msedge.exe");
        assert_eq!(MAX_ICON_BYTES, 512 * 1024);
        assert!(!DYNAMIC_NAMES.is_empty());
        assert!(normalize_url("https://example.test/").is_some());
        assert!(!urls_match("https://a.test", "https://b.test"));
        assert!(glob_match("https://*", "https://example.test/a"));
        assert!(!record_tab_activation("t1", "https://example.test"));
        let _ = PlaceholderKind::Named("x".to_owned());
    }

    #[test]
    fn end_to_end_preset_render_launch_and_export() {
        let quicklink = preset_by_name("GitHub search").unwrap().to_extended();
        let context = DeterministicContext::new(None, 0, "uuid");
        let rendered = quicklink
            .render(&["zugeben launcher"], &[], &context)
            .unwrap();
        assert_eq!(rendered, "https://github.com/search?q=zugeben%20launcher");

        let runner = FakeRunner::new();
        launch_url(&runner, &rendered, &quicklink.target()).unwrap();
        assert_eq!(runner.calls().len(), 1);

        let json = export_raycast_json(&[quicklink]).unwrap();
        assert!(json.contains("GitHub search"), "{json}");
    }
}
