//! Rankable items.

use std::fmt;

/// The kind of a [`SearchItem`].
///
/// Stable string forms match `tests/ranking.toml` `kind_first` values
/// (`calculator`, `folder`, `file`, `app`, `command`, `setting`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    /// An application.
    App,
    /// A launcher command (`Verb + Object`).
    Command,
    /// A Windows Settings page.
    Setting,
    /// A file (name in `title`, full path in `path`).
    File,
    /// A folder (name in `title`, full path in `path`).
    Folder,
    /// A computed calculator row (synthesized for calculator queries).
    Calculator,
}

impl ItemKind {
    /// Stable string form used in scenario and state dumps.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Command => "command",
            Self::Setting => "setting",
            Self::File => "file",
            Self::Folder => "folder",
            Self::Calculator => "calculator",
        }
    }

    /// Type prior from `docs/spec/fuzzy-search.md`: app `0.10`, command
    /// `0.08`, setting `0.04`, files must earn it (`0.0`). Folders share the
    /// file prior; the synthetic calculator row carries the app prior.
    pub fn type_prior(self) -> f64 {
        match self {
            Self::App | Self::Calculator => 0.10,
            Self::Command => 0.08,
            Self::Setting => 0.04,
            Self::File | Self::Folder => 0.0,
        }
    }

    /// Whether this kind is a file-tree entry.
    pub fn is_file_tree(self) -> bool {
        matches!(self, Self::File | Self::Folder)
    }

    /// Type tag shown on the right of the row (SRCH-01).
    ///
    /// `Command` / `Application` / `Windows Settings` match the Raycast
    /// root shell; file-tree kinds show `File` / `Folder` and the
    /// synthetic row shows `Calculator`.
    pub fn type_tag(self) -> &'static str {
        match self {
            Self::App => "Application",
            Self::Command => "Command",
            Self::Setting => "Windows Settings",
            Self::File => "File",
            Self::Folder => "Folder",
            Self::Calculator => "Calculator",
        }
    }

    /// Stable section id for grouped display (see [`crate::sections`]).
    pub fn section_id(self) -> &'static str {
        match self {
            Self::App => "applications",
            Self::Command => "commands",
            Self::Setting => "windows-settings",
            Self::File => "files",
            Self::Folder => "folders",
            Self::Calculator => "calculator",
        }
    }

    /// Section header shown above a group of rows (see [`crate::sections`]).
    pub fn section_title(self) -> &'static str {
        match self {
            Self::App => "Applications",
            Self::Command => "Commands",
            Self::Setting => "Windows Settings",
            Self::File => "Files",
            Self::Folder => "Folders",
            Self::Calculator => "Calculator",
        }
    }
}

impl fmt::Display for ItemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One rankable row: an app, command, settings page, file, folder or the
/// synthetic calculator row.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchItem {
    /// Stable slug (`arc`, `toggle-hdr`, or the full path for file-tree rows).
    pub id: String,
    /// Display title (catalog title, or file/folder name for file-tree rows).
    pub title: String,
    /// Short subtitle shown under the title (category, or parent dir).
    pub subtitle: String,
    /// What kind of row this is.
    pub kind: ItemKind,
    /// Lowercase match terms (synonyms, actions, category words).
    pub keywords: Vec<String>,
    /// Extra names the row also answers to (exe stems, short forms).
    pub aliases: Vec<String>,
    /// Executable for apps (`arc.exe`); `None` for commands/settings/files.
    pub exe: Option<String>,
    /// Full path for file-tree rows (`C:\...\invoice.pdf`); `None` otherwise.
    pub path: Option<String>,
    /// Lowercase extension without the dot (`pdf`); empty for non-files.
    pub extension: String,
    /// How often the row is used, `0..=1`.
    pub frecency: f32,
    /// Cold-start popularity prior, `-0.15..=0.10` (see `fuzzy-search.md`).
    pub popularity_prior: f32,
}

impl SearchItem {
    /// Builds a row with empty keywords/aliases, no exe/path and zero
    /// frecency/popularity.
    pub fn new(id: impl Into<String>, title: impl Into<String>, kind: ItemKind) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            kind,
            keywords: Vec::new(),
            aliases: Vec::new(),
            exe: None,
            path: None,
            extension: String::new(),
            frecency: 0.0,
            popularity_prior: 0.0,
        }
    }

    /// Builder: subtitle (short label under the title).
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    /// Builder: match keywords.
    pub fn keywords(mut self, keywords: impl IntoIterator<Item = String>) -> Self {
        self.keywords.extend(keywords);
        self
    }

    /// Builder: aliases.
    pub fn aliases(mut self, aliases: impl IntoIterator<Item = String>) -> Self {
        self.aliases.extend(aliases);
        self
    }

    /// Builder: executable name.
    pub fn exe(mut self, exe: impl Into<String>) -> Self {
        self.exe = Some(exe.into());
        self
    }

    /// Builder: full file-tree path.
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Builder: file extension (lowercase, no dot).
    pub fn extension(mut self, extension: impl Into<String>) -> Self {
        self.extension = extension.into().to_ascii_lowercase();
        self
    }

    /// Builder: frecency `0..=1`.
    pub fn frecency(mut self, frecency: f32) -> Self {
        self.frecency = frecency.clamp(0.0, 1.0);
        self
    }

    /// Builder: popularity prior.
    pub fn popularity_prior(mut self, popularity_prior: f32) -> Self {
        self.popularity_prior = popularity_prior.clamp(-0.15, 0.10);
        self
    }

    /// The full path for file-tree rows, if any.
    pub fn file_path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// Whether the row lives under a build/vendor/cache directory and
    /// carries the `-0.20` context penalty (`fuzzy-search.md`).
    pub fn is_under_vendor_dir(&self) -> bool {
        self.path
            .as_deref()
            .is_some_and(crate::matching::is_vendor_path)
    }
}
