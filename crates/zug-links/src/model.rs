//! The rich quicklink model: our superset of `zug_config::Quicklink`.
//!
//! [`zug_config::Quicklink`] carries only `name`, `url` and `description`
//! (that is what `quicklinks.toml` persists today). A quicklink that also
//! declares an `openWith` app or a browser profile needs more, so
//! [`ExtendedQuicklink`] adds `icon_name`, `open_with`, `browser_profile`
//! and `open_in_new_window` on top — the exact extras Raycast's JSON
//! (`{name, link, iconName, openWith}`) and the preset library express.
//! [`ExtendedQuicklink::to_config`] drops the extras for TOML round-trips;
//! nothing is lost in either direction for plain links.

use crate::error::LinksError;
use crate::launch::LaunchTarget;
use crate::template::{LinkContext, Template};

/// The default Raycast-style icon name when none is declared.
pub const DEFAULT_ICON_NAME: &str = "globe";

/// A quicklink with arguments, launch targeting and a favicon icon.
///
/// `url` is a [`Template`] (it may contain `{argument}` placeholders);
/// it is only parsed when rendering or launching, never at rest, so a
/// half-written template in config cannot break the loader.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtendedQuicklink {
    /// Display name.
    pub name: String,
    /// URL or path template (may contain placeholders).
    pub url: String,
    /// Optional description (shown in search / Settings).
    pub description: String,
    /// Raycast-style icon name (e.g. `globe`, `github`); never empty.
    pub icon_name: String,
    /// `Open With` app (executable path/name); takes over the launch when set.
    pub open_with: Option<String>,
    /// Browser profile name; empty (`None`) opens in the default profile.
    pub browser_profile: Option<String>,
    /// Open in a new browser window when targeting a browser profile.
    pub open_in_new_window: bool,
}

impl ExtendedQuicklink {
    /// A quicklink with just a name and URL template (all targeting default).
    #[must_use]
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            url: url.into(),
            description: String::new(),
            icon_name: DEFAULT_ICON_NAME.to_owned(),
            open_with: None,
            browser_profile: None,
            open_in_new_window: false,
        }
    }

    /// Reads a plain config quicklink (targeting extras default).
    #[must_use]
    pub fn from_config(quicklink: &zug_config::Quicklink) -> Self {
        Self::new(quicklink.name.clone(), quicklink.url.clone())
            .with_description(quicklink.description.clone())
    }

    /// The config view of this quicklink (targeting extras dropped).
    #[must_use]
    pub fn to_config(&self) -> zug_config::Quicklink {
        zug_config::Quicklink {
            name: self.name.clone(),
            url: self.url.clone(),
            description: self.description.clone(),
        }
    }

    /// Sets the description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Sets the icon name (blank values fall back to `globe`).
    #[must_use]
    pub fn with_icon_name(mut self, icon_name: impl Into<String>) -> Self {
        let icon_name = icon_name.into();
        self.icon_name = if icon_name.trim().is_empty() {
            DEFAULT_ICON_NAME.to_owned()
        } else {
            icon_name
        };
        self
    }

    /// Sets the `Open With` app target.
    #[must_use]
    pub fn with_open_with(mut self, app: impl Into<String>) -> Self {
        self.open_with = Some(app.into());
        self
    }

    /// Sets the browser profile target.
    #[must_use]
    pub fn with_browser_profile(mut self, profile: impl Into<String>) -> Self {
        self.browser_profile = Some(profile.into());
        self
    }

    /// Parses the URL template.
    pub fn template(&self) -> Result<Template, LinksError> {
        Template::parse(&self.url)
    }

    /// Renders the template (percent-encoded substitutions) and validates
    /// the result is a launchable URL or file path.
    pub fn render(
        &self,
        positional: &[&str],
        named: &[(&str, &str)],
        context: &dyn LinkContext,
    ) -> Result<String, LinksError> {
        let rendered = self.template()?.render(positional, named, context)?;
        crate::launch::validate_launch_target(&rendered)?;
        Ok(rendered)
    }

    /// Renders without percent-encoding (file-path templates).
    pub fn render_raw(
        &self,
        positional: &[&str],
        named: &[(&str, &str)],
        context: &dyn LinkContext,
    ) -> Result<String, LinksError> {
        let rendered = self.template()?.render_raw(positional, named, context)?;
        crate::launch::validate_launch_target(&rendered)?;
        Ok(rendered)
    }

    /// Where this quicklink launches: an `Open With` app beats a browser
    /// profile, which beats the system default (browser for URLs).
    #[must_use]
    pub fn target(&self) -> LaunchTarget {
        if let Some(app) = &self.open_with {
            if !app.trim().is_empty() {
                return LaunchTarget::OpenWithApp { app: app.clone() };
            }
        }
        if self.browser_profile.is_some() || self.open_in_new_window {
            return LaunchTarget::BrowserProfile {
                executable: crate::launch::DEFAULT_BROWSER_EXE.to_owned(),
                profile: self.browser_profile.clone().unwrap_or_default(),
                new_window: self.open_in_new_window,
            };
        }
        LaunchTarget::SystemUrl
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::DeterministicContext;

    #[test]
    fn config_round_trip_preserves_name_url_and_description() {
        let config = zug_config::Quicklink {
            name: "Docs".to_owned(),
            url: "https://example.test/{query}".to_owned(),
            description: "Search docs".to_owned(),
        };
        let extended = ExtendedQuicklink::from_config(&config);
        assert_eq!(extended.icon_name, "globe");
        assert_eq!(extended.to_config(), config);
    }

    #[test]
    fn target_prefers_open_with_then_profile_then_system() {
        let plain = ExtendedQuicklink::new("A", "https://example.test");
        assert_eq!(plain.target(), LaunchTarget::SystemUrl);

        let mut profiled = plain.clone().with_browser_profile("work");
        profiled.open_in_new_window = true;
        assert_eq!(
            profiled.target(),
            LaunchTarget::BrowserProfile {
                executable: crate::launch::DEFAULT_BROWSER_EXE.to_owned(),
                profile: "work".to_owned(),
                new_window: true
            }
        );

        // `Open With` wins over a profile when both are set.
        let app = profiled.clone().with_open_with("code.cmd");
        assert_eq!(
            app.target(),
            LaunchTarget::OpenWithApp {
                app: "code.cmd".to_owned()
            }
        );

        // A blank `Open With` falls through to the system target.
        let blank = ExtendedQuicklink::new("A", "https://example.test").with_open_with("  ");
        assert_eq!(blank.target(), LaunchTarget::SystemUrl);
    }

    #[test]
    fn render_ints_template_through_the_model() {
        let quicklink = ExtendedQuicklink::new("Search", "https://example.test/?q={argument}")
            .with_open_with("notepad.exe");
        let context = DeterministicContext::new(None, 0, "uuid");
        assert_eq!(
            quicklink.render(&["a b"], &[], &context).unwrap(),
            "https://example.test/?q=a%20b"
        );
        assert_eq!(
            quicklink.target(),
            LaunchTarget::OpenWithApp {
                app: "notepad.exe".to_owned()
            }
        );
    }
}
