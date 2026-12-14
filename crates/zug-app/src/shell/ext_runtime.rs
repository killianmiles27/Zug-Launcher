//! Extensions & Script Commands live desktop bridge (`zug-ext` + `zug-win::scripts`).
//!
//! This module is the one place `zug-app` touches the extension surfaces, so
//! the two crates that own them stop being unreachable from the launcher:
//!
//! * **Installed extensions** ([`ExtensionsCatalog::extensions`]) — every
//!   folder under `<config dir>/extensions` that carries a
//!   `manifest.toml` / `manifest.json` ([`zug_ext::manifest::CapabilityManifest`],
//!   the same parser + validator `zug_ext::store::ExtensionStore` signs) and
//!   whose commands are the `commands/<cmd>.wasm|.wat` modules next to it
//!   (falling back to a single `main` command when the folder only ships the
//!   store layout's `module.wat|wasm`). A folder that also went through the
//!   store can be read straight from the store's verified set with
//!   [`ExtensionsCatalog::from_store`].
//! * **Script Commands** ([`ExtensionsCatalog::scripts`]) — every file under
//!   `<config dir>/scripts` whose `@raycast.*` / `@zug.*` header block parses
//!   through [`zug_win::scripts::parse_script_headers`], with the run plan
//!   built by [`zug_win::scripts::run_script_plan`].
//!
//! Both are searchable: [`ExtensionsCatalog::search_items`] returns ordinary
//! [`zug_search::SearchItem`]s with stable ids —
//! `ext:<extension id>:<command id>` and `script:<slug>` — so extension rows
//! rank through the same blended pipeline as apps and built-ins instead of
//! living in a silo, and Settings can list
//! [`ExtensionsCatalog::installed_extensions`].
//!
//! # Execution model
//!
//! [`execute_extension_or_script`] maps one selected row id to an
//! [`ExtensionCommandOutcome`]: a footer [`ExtensionCommandOutcome::Toast`]
//! (silent / compact script modes, failures) or an
//! [`ExtensionCommandOutcome::OpenView`] carrying an [`ExtensionViewState`]
//! for the shell to paint — a declarative [`zug_ext::ui::ExtensionView`]
//! (`List`, `Detail`, `Form`, `Grid`, …) or a full-output script's
//! stdout/stderr.
//!
//! Neither real side of the work lives in this file, by design:
//!
//! * **Scripts** are planned, never spawned here. `zug-win` states the rule
//!   itself: *"The host spawns real processes from the plan (tokio); this
//!   crate never spawns one itself."* `zug-app` has no async runtime, so the
//!   spawn is a seam: [`ScriptRunner`]. The launcher injects the real
//!   runner (tokio child + Win32 Job Object, see
//!   `zug_platform::watchdog`); [`UnattachedRunner`] is the default and fails
//!   loudly instead of pretending a script ran.
//! * **Extension commands** return their declarative view from the runtime
//!   that owns the WASM instance / Raycast stdio bridge
//!   ([`zug_ext::runtime`], [`zug_ext::raycast_compat`]); that arrives through
//!   [`ExtensionViewProvider`]. [`UnattachedViews`] is the default and reports
//!   that no host is attached.
//!
//! Nothing here invents a WASM ABI or a JSON-RPC handshake: this module is
//! the bridge, the seams are the two calls that need a process.
//!
//! # Safety
//!
//! [`ExecutionMode`] is snapshotted when the host is built and follows
//! [`zug_platform::dry_run_enabled`] (lab mode is always dry-run). In
//! [`ExecutionMode::DryRun`] the runner and the view provider are **never
//! called**: the script plan is handed to [`zug_win::scripts::run_script`],
//! which records the `CreateProcessW` intent in the dry-run log and spawns
//! nothing, and an extension command yields a deterministic `Detail` view
//! describing what would have run plus its declared capabilities. Extension
//! commands additionally record an `extension-run` intent.
//!
//! Discovery never panics: a missing, unreadable or malformed entry is
//! skipped ([`ExtensionsCatalog::warnings`]), never a crash or a failed
//! launch, and nothing outside those two folders is read or written.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use zug_config::ConfigPaths;
use zug_ext::manifest::CapabilityManifest;
use zug_ext::store::{ExtensionStore, InstalledExtension};
use zug_ext::ui::{
    Accessory, AccessoryKind, ChartKind, ChartView, DetailMetadata, DetailView, ExtensionView,
    FormField, FormFieldKind, GridItem, ListItem, TableView,
};
use zug_search::{ItemKind, SearchItem};
use zug_win::scripts::{self as script_commands, RunPlan, ScriptMetadata, ScriptMode};

/// Folder under the config dir that holds installed extensions.
pub const EXTENSIONS_DIR_NAME: &str = "extensions";
/// Folder under the config dir that holds Script Commands.
pub const SCRIPTS_DIR_NAME: &str = "scripts";
/// Prefix of an extension command row id (`ext:<extension>:<command>`).
pub const EXTENSION_ID_PREFIX: &str = "ext:";
/// Prefix of a script command row id (`script:<slug>`).
pub const SCRIPT_ID_PREFIX: &str = "script:";

/// `tag` reported for an extension installed as a plain folder (no store tag).
pub const FOLDER_TAG: &str = "folder";

/// Module extensions the command scanner accepts.
const MODULE_EXTENSIONS: [&str; 2] = ["wasm", "wat"];
/// Store-layout artifact names at the extension root (one `main` command).
const ROOT_MODULE_FILE_NAMES: [&str; 2] = ["module.wat", "module.wasm"];
/// Manifest file names, in lookup order.
const MANIFEST_FILE_NAMES: [&str; 2] = ["manifest.toml", "manifest.json"];
/// Folder inside an extension that holds one module per command.
const COMMANDS_DIR_NAME: &str = "commands";
/// Largest script file read for headers (anything bigger is not a command).
const MAX_SCRIPT_BYTES: u64 = 512 * 1024;
/// How many folders deep the script scan goes (`scripts/pkg/hello.ps1` is 1).
const MAX_SCAN_DEPTH: usize = 3;
/// Cap on rendered stdout/stderr rows so a chatty script cannot flood a view.
const MAX_OUTPUT_ROWS: usize = 200;

/// Whether the host may do more than record the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Never call the runner or the view provider; record the plan instead.
    ///
    /// This is what lab mode and `ZUG_DRY_RUN=1` select, and it is what makes
    /// a lab capture of an extension row safe.
    DryRun,
    /// Ask the injected [`ScriptRunner`] / [`ExtensionViewProvider`] to do the
    /// work. The defaults still never spawn a process or run WASM.
    Live,
}

impl ExecutionMode {
    /// Whether this mode must not execute anything.
    pub fn is_dry_run(self) -> bool {
        matches!(self, Self::DryRun)
    }
}

impl fmt::Display for ExecutionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DryRun => "dry-run",
            Self::Live => "live",
        })
    }
}

/// One command module inside an installed extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCommand {
    /// Command id (`toggle-hdr`), the `<cmd_id>` half of its row id.
    pub id: String,
    /// Display title (`Toggle Hdr`); manifests carry no titles, so this is
    /// derived from the module file name.
    pub title: String,
    /// Short subtitle (the module file name).
    pub subtitle: String,
    /// Module the command would run (`commands/toggle-hdr.wat`).
    pub module: PathBuf,
    /// Lowercase fuzzy match terms.
    pub keywords: Vec<String>,
}

impl ExtensionCommand {
    /// Stable row id: `ext:<extension id>:<command id>`.
    pub fn item_id(&self, extension_id: &str) -> String {
        format!("{EXTENSION_ID_PREFIX}{extension_id}:{}", self.id)
    }

    /// The row this command contributes to root search.
    pub fn search_item(&self, extension_id: &str) -> SearchItem {
        SearchItem::new(
            self.item_id(extension_id),
            self.title.clone(),
            ItemKind::Command,
        )
        .subtitle(format!("Extension · {extension_id}"))
        .keywords(
            self.keywords
                .iter()
                .map(|keyword| keyword.to_ascii_lowercase()),
        )
    }
}

/// One installed extension: its validated manifest plus its commands.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionEntry {
    /// Parsed and validated capability manifest.
    pub manifest: CapabilityManifest,
    /// Folder the extension was found in (`C:\…\Zug\extensions\gh-prs`).
    pub source: String,
    /// Installed tag (`1.2.0` from the store, [`FOLDER_TAG`] for a folder).
    pub tag: String,
    /// Commands in id order; empty when the folder ships no module yet.
    pub commands: Vec<ExtensionCommand>,
}

impl ExtensionEntry {
    /// Extension id from the manifest (`gh-prs`).
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    /// Command by id (`open-issues`).
    pub fn command(&self, command_id: &str) -> Option<&ExtensionCommand> {
        self.commands
            .iter()
            .find(|command| command.id == command_id)
    }

    /// Every capability as a stable `kind:value` string
    /// (`net:api.github.com`, `fs:C:\notes`, `clipboard`, `shell`), the form
    /// Settings and the dry-run view both show.
    pub fn capabilities(&self) -> Vec<String> {
        let mut capabilities = Vec::new();
        for host in &self.manifest.net_domains {
            capabilities.push(format!("net:{host}"));
        }
        for path in &self.manifest.fs_paths {
            capabilities.push(format!("fs:{path}"));
        }
        if self.manifest.allows_clipboard() {
            capabilities.push("clipboard".to_owned());
        }
        if self.manifest.allows_shell() {
            capabilities.push("shell".to_owned());
        }
        capabilities
    }

    /// The Settings row for this extension.
    pub fn summary(&self) -> InstalledExtensionSummary {
        InstalledExtensionSummary {
            id: self.manifest.id.clone(),
            version: self.manifest.version.clone(),
            source: self.source.clone(),
            tag: self.tag.clone(),
            capabilities: self.capabilities(),
            commands: self
                .commands
                .iter()
                .map(|command| ExtensionCommandSummary {
                    id: command.id.clone(),
                    title: command.title.clone(),
                })
                .collect(),
        }
    }
}

/// One command line in an [`InstalledExtensionSummary`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCommandSummary {
    /// Command id (`open-issues`).
    pub id: String,
    /// Display title (`Open Issues`).
    pub title: String,
}

/// Settings-facing view of one installed extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledExtensionSummary {
    /// Extension id.
    pub id: String,
    /// Manifest version.
    pub version: String,
    /// Where it came from (folder path or store source).
    pub source: String,
    /// Installed tag, or [`FOLDER_TAG`].
    pub tag: String,
    /// Declared capabilities (`net:…`, `fs:…`, `clipboard`, `shell`).
    pub capabilities: Vec<String>,
    /// Commands in id order.
    pub commands: Vec<ExtensionCommandSummary>,
}

impl InstalledExtensionSummary {
    /// How many commands the extension contributes.
    pub fn command_count(&self) -> usize {
        self.commands.len()
    }
}

/// One discovered Script Command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptCommand {
    /// Row id (`script:toggle-dark-mode`).
    pub id: String,
    /// Id half (`toggle-dark-mode`), unique within the catalog.
    pub slug: String,
    /// Script file on disk.
    pub path: PathBuf,
    /// Parsed `@raycast.*` / `@zug.*` headers.
    pub metadata: ScriptMetadata,
}

impl ScriptCommand {
    /// Display title from the headers.
    pub fn title(&self) -> &str {
        &self.metadata.title
    }

    /// Output mode from the headers.
    pub fn mode(&self) -> &ScriptMode {
        &self.metadata.mode
    }

    /// Optional `@zug.description`.
    pub fn description(&self) -> &str {
        &self.metadata.description
    }

    /// The row this script contributes to root search.
    pub fn search_item(&self) -> SearchItem {
        let mut keywords = vec![
            "script".to_owned(),
            self.metadata.mode.as_str().to_ascii_lowercase(),
        ];
        if !self.metadata.package_name.is_empty() {
            keywords.push(self.metadata.package_name.to_ascii_lowercase());
        }
        for argument in &self.metadata.arguments {
            // Header arguments are written quoted (`@zug.argument1 "filter"`);
            // the quotes are syntax, not part of the match term.
            keywords.push(unquote(&argument.name).to_ascii_lowercase());
        }
        keywords.extend(self.slug.split('-').map(str::to_owned));
        keywords.extend(
            self.metadata
                .description
                .split_whitespace()
                .map(|word| word.to_ascii_lowercase()),
        );
        keywords.retain(|keyword| !keyword.is_empty());
        keywords.sort();
        keywords.dedup();
        let subtitle = if self.metadata.package_name.is_empty() {
            format!("Script · {}", self.metadata.mode.as_str())
        } else {
            format!(
                "{} · {}",
                self.metadata.package_name,
                self.metadata.mode.as_str()
            )
        };
        SearchItem::new(
            self.id.clone(),
            self.metadata.title.clone(),
            ItemKind::Command,
        )
        .subtitle(subtitle)
        .keywords(keywords)
        .aliases([self.slug.clone()])
    }
}

/// Everything discovered on disk. Pure data: no runner, no I/O after `discover`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionsCatalog {
    extensions: Vec<ExtensionEntry>,
    scripts: Vec<ScriptCommand>,
    warnings: Vec<String>,
    extensions_dir: Option<PathBuf>,
    scripts_dir: PathBuf,
}

impl ExtensionsCatalog {
    /// A catalog with nothing in it (no folders are touched).
    pub fn empty() -> Self {
        Self {
            extensions: Vec::new(),
            scripts: Vec::new(),
            warnings: Vec::new(),
            extensions_dir: None,
            scripts_dir: PathBuf::new(),
        }
    }

    /// Scans both folders. Missing, unreadable and malformed entries are
    /// reported in [`ExtensionsCatalog::warnings`] and skipped; this never
    /// panics and never writes.
    pub fn discover(extensions_dir: impl Into<PathBuf>, scripts_dir: impl Into<PathBuf>) -> Self {
        let extensions_dir = extensions_dir.into();
        let scripts_dir = scripts_dir.into();
        let mut warnings = Vec::new();
        let mut extensions = discover_extensions(&extensions_dir, &mut warnings);
        extensions.sort_by(|left, right| left.manifest.id.cmp(&right.manifest.id));
        let mut seen = std::collections::BTreeSet::new();
        extensions.retain(|extension| {
            let fresh = seen.insert(extension.manifest.id.clone());
            if !fresh {
                let id = &extension.manifest.id;
                let source = warning_subject(Path::new(&extension.source));
                warnings.push(format!("{source}: duplicate extension id {id:?}, skipped"));
            }
            fresh
        });
        let mut scripts = discover_scripts(&scripts_dir, &mut warnings);
        scripts.sort_by(|left, right| left.id.cmp(&right.id));
        Self {
            extensions,
            scripts,
            warnings,
            extensions_dir: Some(extensions_dir),
            scripts_dir,
        }
    }

    /// Reads the store's verified installed set (EXT-06) instead of scanning
    /// the extensions folder: the manifest and tag come from
    /// [`InstalledExtension`], the commands from the entry's source folder.
    ///
    /// `scripts_dir` is still scanned, so a store-backed host keeps its Script
    /// Commands.
    pub fn from_store(store: &ExtensionStore, scripts_dir: impl Into<PathBuf>) -> Self {
        let scripts_dir = scripts_dir.into();
        let mut warnings = Vec::new();
        let mut extensions: Vec<ExtensionEntry> = store
            .installed()
            .map(|(_, installed)| extension_entry_from_installed(installed))
            .collect();
        extensions.sort_by(|left, right| left.manifest.id.cmp(&right.manifest.id));
        let mut scripts = discover_scripts(&scripts_dir, &mut warnings);
        scripts.sort_by(|left, right| left.id.cmp(&right.id));
        Self {
            extensions,
            scripts,
            warnings,
            extensions_dir: None,
            scripts_dir,
        }
    }

    /// Installed extensions, sorted by id.
    pub fn extensions(&self) -> &[ExtensionEntry] {
        &self.extensions
    }

    /// Discovered Script Commands, sorted by id.
    pub fn scripts(&self) -> &[ScriptCommand] {
        &self.scripts
    }

    /// Non-fatal discovery problems, in scan order.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Folder that was scanned for extensions (`None` for a store catalog).
    pub fn extensions_dir(&self) -> Option<&Path> {
        self.extensions_dir.as_deref()
    }

    /// Folder that was scanned for Script Commands.
    pub fn scripts_dir(&self) -> &Path {
        &self.scripts_dir
    }

    /// Whether nothing was discovered (an empty or missing pair of folders).
    pub fn is_empty(&self) -> bool {
        self.extensions.is_empty() && self.scripts.is_empty()
    }

    /// Extension by manifest id.
    pub fn extension(&self, extension_id: &str) -> Option<&ExtensionEntry> {
        self.extensions
            .iter()
            .find(|extension| extension.manifest.id == extension_id)
    }

    /// Script by row id (`script:<slug>`).
    pub fn script_by_item_id(&self, item_id: &str) -> Option<&ScriptCommand> {
        self.scripts.iter().find(|script| script.id == item_id)
    }

    /// Script by slug (`toggle-dark-mode`).
    pub fn script_by_slug(&self, slug: &str) -> Option<&ScriptCommand> {
        self.scripts.iter().find(|script| script.slug == slug)
    }

    /// The extension command behind a row id (`ext:<extension>:<command>`).
    pub fn extension_command(&self, item_id: &str) -> Option<(&ExtensionEntry, &ExtensionCommand)> {
        for extension in &self.extensions {
            for command in &extension.commands {
                if command.item_id(&extension.manifest.id) == item_id {
                    return Some((extension, command));
                }
            }
        }
        None
    }

    /// Every extension command and Script Command as a rankable row.
    ///
    /// Ids are stable (`ext:<extension>:<command>`, `script:<slug>`), kinds are
    /// [`ItemKind::Command`], and every keyword is lowercase so root search's
    /// fuzzy pipeline matches them exactly like built-in commands.
    pub fn search_items(&self) -> Vec<SearchItem> {
        let mut items = Vec::new();
        for extension in &self.extensions {
            for command in &extension.commands {
                items.push(command.search_item(&extension.manifest.id));
            }
        }
        for script in &self.scripts {
            items.push(script.search_item());
        }
        items
    }

    /// Settings rows for every installed extension, in id order.
    pub fn installed_extensions(&self) -> Vec<InstalledExtensionSummary> {
        self.extensions
            .iter()
            .map(ExtensionEntry::summary)
            .collect()
    }
}

/// Captured output of one Script Command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptOutput {
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
    /// Process exit code (`0` for a recorded dry run).
    pub exit_code: i32,
}

impl ScriptOutput {
    /// Builds an output record.
    pub fn new(stdout: impl Into<String>, stderr: impl Into<String>, exit_code: i32) -> Self {
        Self {
            stdout: stdout.into(),
            stderr: stderr.into(),
            exit_code,
        }
    }

    /// The same output with ANSI escape sequences stripped from both streams,
    /// the form every view and toast shows.
    pub fn cleaned(&self) -> Self {
        Self {
            stdout: script_commands::strip_ansi(&self.stdout),
            stderr: script_commands::strip_ansi(&self.stderr),
            exit_code: self.exit_code,
        }
    }

    /// Whether both streams are blank.
    pub fn is_empty(&self) -> bool {
        self.stdout.trim().is_empty() && self.stderr.trim().is_empty()
    }

    /// Stdout followed by stderr, the text a Copy activation hands over.
    pub fn combined(&self) -> String {
        let mut text = self.stdout.clone();
        if !self.stderr.trim().is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&self.stderr);
        }
        text
    }

    /// First non-blank line of the cleaned output.
    pub fn first_line(&self) -> Option<String> {
        self.cleaned()
            .combined()
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    }
}

/// Where a Script Command's process is spawned.
///
/// `zug-win` deliberately never spawns: the plan is data
/// ([`zug_win::scripts::run_script_plan`]) and the host turns it into a real
/// child under a Job Object. `zug-app` owns that spawn, so it arrives here as
/// an injected seam.
pub trait ScriptRunner: Send + Sync {
    /// Runs `plan` to completion and returns the captured output, or why the
    /// child could not be run.
    fn run(&self, plan: &RunPlan) -> Result<ScriptOutput, String>;
}

/// Default runner: never spawns anything.
///
/// In dry-run it is not called at all. In a live run it records the
/// `CreateProcessW` intent and reports that the process host is missing, so a
/// script row fails loudly instead of pretending it ran.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnattachedRunner;

impl ScriptRunner for UnattachedRunner {
    fn run(&self, plan: &RunPlan) -> Result<ScriptOutput, String> {
        script_commands::run_script(plan)?;
        Err(
            "no script process runner is attached (the WINT-14 host spawns from the plan)"
                .to_owned(),
        )
    }
}

/// Where an extension command's declarative view comes from.
///
/// The WASM instance ([`zug_ext::runtime::ExtensionRuntime`]) and the Raycast
/// stdio bridge ([`zug_ext::raycast_compat`]) live in the extension host; a
/// command therefore hands its [`ExtensionView`] over through this seam.
pub trait ExtensionViewProvider: Send + Sync {
    /// Runs one command and returns the view it produced.
    fn view(
        &self,
        extension: &ExtensionEntry,
        command: &ExtensionCommand,
        query: &str,
    ) -> Result<ExtensionView, String>;
}

/// Default provider: there is no extension host attached in this process.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnattachedViews;

impl ExtensionViewProvider for UnattachedViews {
    fn view(
        &self,
        _extension: &ExtensionEntry,
        _command: &ExtensionCommand,
        _query: &str,
    ) -> Result<ExtensionView, String> {
        Err("the extension runtime is not attached: no view provider is installed".to_owned())
    }
}

/// Discovery plus the two execution seams.
///
/// Build it with [`ExtensionsHost::from_env`] in the launcher (it follows
/// `ZUG_CONFIG_DIR` / `ZUG_LAB` / `%APPDATA%` through
/// [`zug_config::ConfigPaths`]) or with [`ExtensionsHost::discover`] on explicit
/// folders in tests.
pub struct ExtensionsHost {
    catalog: ExtensionsCatalog,
    mode: ExecutionMode,
    runner: Arc<dyn ScriptRunner>,
    views: Arc<dyn ExtensionViewProvider>,
    script_timeout: Duration,
    sandbox_dir: PathBuf,
}

impl ExtensionsHost {
    /// A host over an already discovered catalog.
    ///
    /// The execution mode is snapshotted here from
    /// [`zug_platform::dry_run_enabled`], so a lab host stays dry-run for its
    /// whole life and a later lab toggle can never flip it into a live one.
    pub fn new(catalog: ExtensionsCatalog) -> Self {
        let mode = if zug_platform::dry_run_enabled() {
            ExecutionMode::DryRun
        } else {
            ExecutionMode::Live
        };
        Self {
            catalog,
            mode,
            runner: Arc::new(UnattachedRunner),
            views: Arc::new(UnattachedViews),
            script_timeout: script_commands::JobTimeout::default_timeout().timeout,
            sandbox_dir: script_sandbox_dir(),
        }
    }

    /// Discovers both folders and wraps the result.
    pub fn discover(extensions_dir: impl Into<PathBuf>, scripts_dir: impl Into<PathBuf>) -> Self {
        Self::new(ExtensionsCatalog::discover(extensions_dir, scripts_dir))
    }

    /// Discovers `<config dir>/extensions` and `<config dir>/scripts`.
    ///
    /// `ConfigPaths::from_env()` resolves `ZUG_CONFIG_DIR`, then the
    /// `ZUG_LAB` instance's `%LOCALAPPDATA%\ZugLab\<name>\config`, then
    /// `%APPDATA%\Zug`, so a lab run never reads the user's real extensions.
    pub fn from_env() -> Self {
        let paths = ConfigPaths::from_env();
        Self::discover(
            paths.dir.join(EXTENSIONS_DIR_NAME),
            paths.dir.join(SCRIPTS_DIR_NAME),
        )
    }

    /// Overrides the snapshotted execution mode (tests and embeddings only; the
    /// launcher keeps the mode [`ExtensionsHost::new`] derived from the
    /// platform).
    pub fn with_mode(mut self, mode: ExecutionMode) -> Self {
        self.mode = mode;
        self
    }

    /// Injects the process runner that spawns Script Commands.
    pub fn with_runner(mut self, runner: Arc<dyn ScriptRunner>) -> Self {
        self.runner = runner;
        self
    }

    /// Injects the provider that runs extension commands.
    pub fn with_views(mut self, views: Arc<dyn ExtensionViewProvider>) -> Self {
        self.views = views;
        self
    }

    /// Overrides the per-script timeout handed to the run plan.
    pub fn with_script_timeout(mut self, timeout: Duration) -> Self {
        self.script_timeout = timeout;
        self
    }

    /// Overrides the working directory a script runs in.
    pub fn with_sandbox_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.sandbox_dir = dir.into();
        self
    }

    /// The mode this host executes in.
    pub fn mode(&self) -> ExecutionMode {
        self.mode
    }

    /// The discovered catalog.
    pub fn catalog(&self) -> &ExtensionsCatalog {
        &self.catalog
    }

    /// Discovery warnings (see [`ExtensionsCatalog::warnings`]).
    pub fn warnings(&self) -> &[String] {
        self.catalog.warnings()
    }

    /// Every extension and script row, ready for root search.
    pub fn search_items(&self) -> Vec<SearchItem> {
        self.catalog.search_items()
    }

    /// Settings rows for the installed extensions.
    pub fn installed_extensions(&self) -> Vec<InstalledExtensionSummary> {
        self.catalog.installed_extensions()
    }

    /// The plan a Script Command would run for `query`.
    ///
    /// Pure data: declared `@zug.argumentN` values are filled from the query's
    /// words (the last declared argument takes the rest of the query), the code
    /// (`powershell`, `python`, …) comes from the file extension, and nothing
    /// is spawned.
    pub fn script_plan(&self, script: &ScriptCommand, query: &str) -> RunPlan {
        let arguments = script_arguments(&script.metadata, query);
        script_commands::run_script_plan(
            &script.metadata,
            &script.path.to_string_lossy(),
            &arguments,
            self.script_timeout,
            self.sandbox_dir.clone(),
        )
    }

    /// Runs (or records) one Script Command and maps its mode to an outcome.
    pub fn run_script_command(
        &self,
        script: &ScriptCommand,
        query: &str,
    ) -> ExtensionCommandOutcome {
        let plan = self.script_plan(script, query);
        if self.mode.is_dry_run() {
            // Records `CreateProcessW` (and spawns nothing) when the platform
            // itself is in dry-run; the injected runner is never touched.
            if let Err(err) = script_commands::run_script(&plan) {
                return ExtensionCommandOutcome::Toast(format!(
                    "{} could not be planned: {err}",
                    script.metadata.title
                ));
            }
            let output = ScriptOutput::new(plan_line(&plan), String::new(), 0);
            return script_outcome(script, &output);
        }
        match self.runner.run(&plan) {
            Ok(output) => script_outcome(script, &output),
            Err(err) => {
                ExtensionCommandOutcome::Toast(format!("{} failed: {err}", script.metadata.title))
            }
        }
    }

    /// Runs (or records) one extension command.
    pub fn run_extension_command(
        &self,
        extension: &ExtensionEntry,
        command: &ExtensionCommand,
        query: &str,
    ) -> ExtensionCommandOutcome {
        let item_id = command.item_id(&extension.manifest.id);
        if self.mode.is_dry_run() {
            zug_platform::skip_if_dry_run(
                "extension-run",
                format!("id={item_id} module={}", warning_subject(&command.module)),
            );
            let view = dry_run_view(extension, command, query);
            return ExtensionCommandOutcome::OpenView(ExtensionViewState::from_view(
                item_id,
                command.title.clone(),
                view,
            ));
        }
        match self.views.view(extension, command, query) {
            Ok(view) => {
                let title = view_title(&view).unwrap_or_else(|| command.title.clone());
                ExtensionCommandOutcome::OpenView(ExtensionViewState::from_view(
                    item_id, title, view,
                ))
            }
            Err(err) => ExtensionCommandOutcome::Toast(format!("{} failed: {err}", command.title)),
        }
    }

    /// Dispatches one search row id (`ext:…` or `script:…`).
    ///
    /// `None` means the id is not an extension command or script in this
    /// catalog, so the caller should keep looking (or report an unknown row).
    pub fn execute(&self, id: &str, query: &str) -> Option<ExtensionCommandOutcome> {
        let id = id.trim();
        if id.is_empty() {
            return None;
        }
        if let Some(script) = self.catalog.script_by_item_id(id) {
            return Some(self.run_script_command(script, query));
        }
        let (extension, command) = self.catalog.extension_command(id)?;
        Some(self.run_extension_command(extension, command, query))
    }
}

impl fmt::Debug for ExtensionsHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtensionsHost")
            .field("mode", &self.mode)
            .field("extensions", &self.catalog.extensions.len())
            .field("scripts", &self.catalog.scripts.len())
            .field("warnings", &self.catalog.warnings.len())
            .field("script_timeout", &self.script_timeout)
            .field("sandbox_dir", &self.sandbox_dir)
            .finish_non_exhaustive()
    }
}

/// What one `Enter` on an extension or script row produced.
#[derive(Clone, Debug, PartialEq)]
// The view is the point of the variant; boxing it would push an allocation
// through the shell's render path for every extension row.
#[allow(clippy::large_enum_variant)]
pub enum ExtensionCommandOutcome {
    /// Report `0` in the footer and stay in root search (silent / compact
    /// scripts, and any failure worth surfacing).
    Toast(String),
    /// Paint `0` as the active view (view commands and full-output scripts).
    OpenView(ExtensionViewState),
}

impl ExtensionCommandOutcome {
    /// The toast text, when this is a toast.
    pub fn toast(&self) -> Option<&str> {
        match self {
            Self::Toast(message) => Some(message),
            Self::OpenView(_) => None,
        }
    }

    /// The view state, when this opens a view.
    pub fn view(&self) -> Option<&ExtensionViewState> {
        match self {
            Self::Toast(_) => None,
            Self::OpenView(state) => Some(state),
        }
    }

    /// Whether this outcome stays in root search.
    pub fn is_toast(&self) -> bool {
        matches!(self, Self::Toast(_))
    }
}

/// What `Enter` on the selected row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionActivation {
    /// Put `text` on the clipboard (a `Copy` accessory, or a script's output).
    Copy {
        /// Row title (`PR 42`), for the toast.
        title: String,
        /// Text to copy.
        text: String,
    },
    /// Run the selected row / open its detail.
    Run {
        /// Row title.
        title: String,
        /// Row detail, or the subtitle when it has none.
        detail: String,
    },
    /// Submit a `Form`; `fields` are the ids to collect and validate with
    /// [`zug_ext::ui::validate_form`].
    Submit {
        /// Submit button label.
        title: String,
        /// Field ids in display order.
        fields: Vec<String>,
    },
}

/// One row's cached match text: the lowercase haystack a query filters on.
#[derive(Clone, Debug, PartialEq)]
struct ViewRow {
    item: ListItem,
    search_text: String,
}

/// The rendered state of one open extension view.
///
/// Holds the active title, the live query filter, the selection index and the
/// declarative [`ExtensionView`] (or a script's captured output). Selection is
/// always an index into [`ExtensionViewState::rows`], the *filtered* list, so
/// the shell can render `selection()` directly.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionViewState {
    id: String,
    title: String,
    query: String,
    selection: usize,
    refresh_ms: Option<u64>,
    view: Option<ExtensionView>,
    output: Option<ScriptOutput>,
    rows: Vec<ViewRow>,
}

impl ExtensionViewState {
    /// State for a declarative view (`List`, `Detail`, `Form`, `Grid`, …).
    pub fn from_view(id: impl Into<String>, title: impl Into<String>, view: ExtensionView) -> Self {
        let rows = rows_for_view(&view).into_iter().map(view_row).collect();
        Self {
            id: id.into(),
            title: title.into(),
            query: String::new(),
            selection: 0,
            refresh_ms: None,
            view: Some(view),
            output: None,
            rows,
        }
    }

    /// State for a full-output (or inline) Script Command.
    pub fn from_output(
        id: impl Into<String>,
        title: impl Into<String>,
        output: ScriptOutput,
        refresh_ms: Option<u64>,
    ) -> Self {
        let output = output.cleaned();
        let rows = rows_for_output(&output).into_iter().map(view_row).collect();
        Self {
            id: id.into(),
            title: title.into(),
            query: String::new(),
            selection: 0,
            refresh_ms,
            view: None,
            output: Some(output),
            rows,
        }
    }

    /// Row id this view was opened from (`ext:…` / `script:…`).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Active view title (the command title, or the view's own title).
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Current query filter.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Selection index inside [`ExtensionViewState::rows`].
    pub fn selection(&self) -> usize {
        self.selection
    }

    /// Inline refresh interval, when the script asked for one.
    pub fn refresh_ms(&self) -> Option<u64> {
        self.refresh_ms
    }

    /// The declarative view, when this is not a script output.
    pub fn view(&self) -> Option<&ExtensionView> {
        self.view.as_ref()
    }

    /// The cleaned script output, when this is a script view.
    pub fn output(&self) -> Option<&ScriptOutput> {
        self.output.as_ref()
    }

    /// `"script"` for output views, otherwise the [`ExtensionView::kind`].
    pub fn kind(&self) -> &'static str {
        match &self.view {
            Some(view) => view.kind(),
            None => "script",
        }
    }

    /// Every row before filtering, in display order.
    pub fn all_rows(&self) -> impl Iterator<Item = &ListItem> {
        self.rows.iter().map(|row| &row.item)
    }

    /// Rows that match the current query, in display order.
    ///
    /// An empty query lists everything; otherwise every whitespace-separated
    /// token must appear (case-insensitively) in the row's title, subtitle,
    /// detail, keywords or accessory labels/values.
    pub fn rows(&self) -> Vec<&ListItem> {
        self.matching_rows().map(|(_, row)| &row.item).collect()
    }

    /// Number of rows after filtering.
    pub fn visible_count(&self) -> usize {
        self.matching_rows().count()
    }

    /// The selected row, if the filtered list is not empty.
    pub fn selected_row(&self) -> Option<&ListItem> {
        self.row_at(self.selection)
    }

    /// Sets the query filter and resets the selection to the first row.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.selection = 0;
    }

    /// Selects a filtered row index (clamped to the visible rows).
    pub fn set_selection(&mut self, index: usize) {
        let count = self.visible_count();
        self.selection = if count == 0 { 0 } else { index.min(count - 1) };
    }

    /// Moves the selection by `delta`, clamped to the filtered list (launcher
    /// style: Up on the first row stays there instead of wrapping).
    pub fn move_selection(&mut self, delta: isize) {
        let count = self.visible_count();
        if count == 0 {
            self.selection = 0;
            return;
        }
        let current = self.selection.min(count - 1);
        let next = current.saturating_add_signed(delta);
        self.selection = next.min(count - 1);
    }

    /// What `Enter` on the selected row should do.
    ///
    /// A script view copies its output, a form submits, a row with a `Copy`
    /// accessory copies that value, and anything else runs.
    pub fn activate_selected(&self) -> Option<ExtensionActivation> {
        if let Some(output) = &self.output {
            let text = output.combined();
            let text = if text.trim().is_empty() {
                self.title.clone()
            } else {
                text
            };
            return Some(ExtensionActivation::Copy {
                title: self.title.clone(),
                text,
            });
        }
        if let Some(ExtensionView::Form(form)) = &self.view {
            let title = if form.submit_title.trim().is_empty() {
                self.title.clone()
            } else {
                form.submit_title.clone()
            };
            return Some(ExtensionActivation::Submit {
                title,
                fields: form.fields.iter().map(|field| field.id.clone()).collect(),
            });
        }
        let row = self.selected_row()?;
        if let Some(accessory) = row
            .accessories
            .iter()
            .find(|accessory| accessory.kind == AccessoryKind::Copy && !accessory.value.is_empty())
        {
            return Some(ExtensionActivation::Copy {
                title: row.title.clone(),
                text: accessory.value.clone(),
            });
        }
        let detail = if row.detail.is_empty() {
            row.subtitle.clone()
        } else {
            row.detail.clone()
        };
        Some(ExtensionActivation::Run {
            title: row.title.clone(),
            detail,
        })
    }

    fn query_tokens(&self) -> Vec<String> {
        self.query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect()
    }

    fn matching_rows(&self) -> impl Iterator<Item = (usize, &ViewRow)> {
        let tokens = self.query_tokens();
        self.rows
            .iter()
            .enumerate()
            .filter(move |(_, row)| tokens.iter().all(|token| row.search_text.contains(token)))
    }

    fn row_at(&self, index: usize) -> Option<&ListItem> {
        self.matching_rows().nth(index).map(|(_, row)| &row.item)
    }
}

/// Dispatches one search row id against `host`.
///
/// `None` when `id` is not an extension command or Script Command in the
/// host's catalog, so the caller can fall back to its own rows.
pub fn execute_extension_or_script(
    id: &str,
    query: &str,
    host: &ExtensionsHost,
) -> Option<ExtensionCommandOutcome> {
    host.execute(id, query)
}

/// The command line a [`RunPlan`] would execute, in dry-run form.
pub fn plan_line(plan: &RunPlan) -> String {
    let mut line = String::from("Dry run: ");
    line.push_str(&plan.program);
    for argument in &plan.args {
        line.push(' ');
        if argument.contains(char::is_whitespace) {
            line.push('"');
            line.push_str(argument);
            line.push('"');
        } else {
            line.push_str(argument);
        }
    }
    line.push_str(&format!(" (timeout {} ms)", plan.timeout.as_millis()));
    line
}

/// Maps a script's mode and output to the outcome the shell paints.
fn script_outcome(script: &ScriptCommand, output: &ScriptOutput) -> ExtensionCommandOutcome {
    let cleaned = output.cleaned();
    let title = script.metadata.title.clone();
    match &script.metadata.mode {
        ScriptMode::Silent | ScriptMode::Compact => {
            let message = cleaned
                .first_line()
                .unwrap_or_else(|| format!("Ran {title}"));
            ExtensionCommandOutcome::Toast(message)
        }
        ScriptMode::FullOutput => ExtensionCommandOutcome::OpenView(
            ExtensionViewState::from_output(script.id.clone(), title, cleaned, None),
        ),
        ScriptMode::Inline { refresh_ms } => ExtensionCommandOutcome::OpenView(
            ExtensionViewState::from_output(script.id.clone(), title, cleaned, Some(*refresh_ms)),
        ),
    }
}

/// Fills a script's declared `@zug.argumentN` values from the query.
///
/// One word per declared argument; the last declared argument takes the rest of
/// the query (`"fix the flicker"` → `["fix", "the flicker"]` for two args).
/// Scripts that declare no arguments get none, so the query never leaks into a
/// command line that does not expect it.
fn script_arguments(metadata: &ScriptMetadata, query: &str) -> Vec<String> {
    let declared = metadata.arguments.len();
    if declared == 0 {
        return Vec::new();
    }
    let words: Vec<String> = query.split_whitespace().map(str::to_owned).collect();
    if words.is_empty() {
        return Vec::new();
    }
    if words.len() <= declared {
        return words;
    }
    let mut arguments = words[..declared - 1].to_vec();
    arguments.push(words[declared - 1..].join(" "));
    arguments
}

/// The deterministic `Detail` view a dry-run extension command shows.
fn dry_run_view(
    extension: &ExtensionEntry,
    command: &ExtensionCommand,
    query: &str,
) -> ExtensionView {
    let capabilities = extension.capabilities();
    let capability_line = if capabilities.is_empty() {
        "none (fully sandboxed)".to_owned()
    } else {
        capabilities.join(", ")
    };
    let query_len = query.chars().count();
    let markdown = format!(
        "No extension host is attached in this run, so **{}** was not executed.\n\n\
         Dry run: `{}` with {query_len} query characters.\n\n\
         Declared capabilities: {capability_line}",
        command.title,
        warning_subject(&command.module)
    );
    ExtensionView::Detail(DetailView {
        title: command.title.clone(),
        markdown,
        metadata: vec![
            DetailMetadata {
                label: "Extension".to_owned(),
                value: extension.manifest.id.clone(),
            },
            DetailMetadata {
                label: "Version".to_owned(),
                value: extension.manifest.version.clone(),
            },
            DetailMetadata {
                label: "Command".to_owned(),
                value: command.id.clone(),
            },
            DetailMetadata {
                label: "Source".to_owned(),
                value: warning_subject(Path::new(&extension.source)),
            },
        ],
    })
}

/// A view's own title, when it has one (`List`/`Table` do not).
fn view_title(view: &ExtensionView) -> Option<String> {
    let title = match view {
        ExtensionView::List(_) | ExtensionView::SearchList(_) => return None,
        ExtensionView::Table(_) | ExtensionView::ActionPanel(_) => return None,
        ExtensionView::Grid(grid) => &grid.title,
        ExtensionView::Detail(detail) => &detail.title,
        ExtensionView::Form(form) => &form.title,
        ExtensionView::MenuBarExtra(extra) => &extra.title,
        ExtensionView::Chart(chart) => &chart.title,
        ExtensionView::Kanban(board) => &board.title,
    };
    let title = title.trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_owned())
    }
}

/// Every family of extension view flattened into navigable rows.
fn rows_for_view(view: &ExtensionView) -> Vec<ListItem> {
    match view {
        ExtensionView::List(list) => list.rows().cloned().collect(),
        ExtensionView::SearchList(list) => list
            .sections
            .iter()
            .flat_map(|section| section.items.iter())
            .cloned()
            .collect(),
        ExtensionView::Grid(grid) => grid.items.iter().map(grid_row).collect(),
        ExtensionView::Detail(detail) => detail_rows(detail),
        ExtensionView::Form(form) => form.fields.iter().map(field_row).collect(),
        ExtensionView::ActionPanel(panel) => panel
            .actions
            .iter()
            .map(|action| ListItem {
                title: action.title.clone(),
                subtitle: if action.is_default {
                    "Default action".to_owned()
                } else {
                    action.shortcut.clone()
                },
                ..ListItem::default()
            })
            .collect(),
        ExtensionView::MenuBarExtra(extra) => extra
            .items
            .iter()
            .map(|item| ListItem::new(item.clone()))
            .collect(),
        ExtensionView::Table(table) => table.rows.iter().map(|row| table_row(row, table)).collect(),
        ExtensionView::Chart(chart) => vec![chart_row(chart)],
        ExtensionView::Kanban(board) => board
            .columns
            .iter()
            .flat_map(|column| {
                column
                    .cards
                    .iter()
                    .map(|card| ListItem::new(card.clone()).subtitle(column.name.clone()))
            })
            .collect(),
    }
}

fn grid_row(item: &GridItem) -> ListItem {
    let mut row = ListItem::new(item.title.clone())
        .subtitle(item.subtitle.clone())
        .keywords(
            item.keywords
                .iter()
                .map(|keyword| keyword.to_ascii_lowercase()),
        );
    if !item.icon.trim().is_empty() {
        row = row.accessory(Accessory::icon(String::new(), item.icon.clone()));
    }
    row
}

fn detail_rows(detail: &DetailView) -> Vec<ListItem> {
    if detail.metadata.is_empty() {
        return vec![ListItem {
            title: detail.title.clone(),
            subtitle: "Detail".to_owned(),
            detail: detail.markdown.clone(),
            ..ListItem::default()
        }];
    }
    detail
        .metadata
        .iter()
        .map(|entry| ListItem {
            title: entry.label.clone(),
            subtitle: entry.value.clone(),
            ..ListItem::default()
        })
        .collect()
}

fn field_row(field: &FormField) -> ListItem {
    let mut subtitle = match field.kind {
        FormFieldKind::Text => "Text",
        FormFieldKind::Password => "Password",
        FormFieldKind::Checkbox => "Checkbox",
        FormFieldKind::Dropdown => "Dropdown",
    }
    .to_owned();
    if field.required {
        subtitle.push_str(" · required");
    }
    if field.kind == FormFieldKind::Dropdown && !field.options.is_empty() {
        subtitle.push_str(" · ");
        subtitle.push_str(&field.options.join(", "));
    }
    ListItem {
        title: field.label.clone(),
        subtitle,
        detail: field.placeholder.clone(),
        keywords: vec![field.id.to_ascii_lowercase()],
        ..ListItem::default()
    }
}

fn table_row(row: &[String], table: &TableView) -> ListItem {
    let title = row.first().cloned().unwrap_or_default();
    let subtitle = row.iter().skip(1).cloned().collect::<Vec<_>>().join(" · ");
    ListItem {
        title,
        subtitle,
        keywords: table
            .columns
            .iter()
            .map(|column| column.to_ascii_lowercase())
            .collect(),
        ..ListItem::default()
    }
}

fn chart_row(chart: &ChartView) -> ListItem {
    let kind = match chart.kind {
        ChartKind::Sparkline => "Sparkline",
        ChartKind::Bar => "Bar",
    };
    let subtitle = match chart.min_max() {
        Some((min, max)) => format!("{kind} · {min} to {max} ({} points)", chart.data.len()),
        None => format!("{kind} · no data"),
    };
    ListItem {
        title: if chart.title.trim().is_empty() {
            "Chart".to_owned()
        } else {
            chart.title.clone()
        },
        subtitle,
        ..ListItem::default()
    }
}

/// One row per non-blank stdout line, then one per non-blank stderr line.
///
/// `stderr` rows carry the `stderr` subtitle so the shell can paint them in the
/// danger colour; a command that printed nothing still shows one honest row.
fn rows_for_output(output: &ScriptOutput) -> Vec<ListItem> {
    let mut rows: Vec<ListItem> = output
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(MAX_OUTPUT_ROWS)
        .map(|line| ListItem::new(line.trim_end()))
        .collect();
    rows.extend(
        output
            .stderr
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(MAX_OUTPUT_ROWS)
            .map(|line| ListItem::new(line.trim_end()).subtitle("stderr")),
    );
    if rows.is_empty() {
        rows.push(ListItem::new("No output").subtitle("The command printed nothing"));
    }
    rows
}

fn view_row(item: ListItem) -> ViewRow {
    let search_text = search_text_for(&item);
    ViewRow { item, search_text }
}

/// The lowercase haystack a query filters against: every visible string on the
/// row, so `#42` finds a subtitle and `hdr` finds a keyword.
fn search_text_for(item: &ListItem) -> String {
    let mut text =
        String::with_capacity(item.title.len() + item.subtitle.len() + item.detail.len() + 32);
    text.push_str(&item.title);
    text.push('\n');
    text.push_str(&item.subtitle);
    text.push('\n');
    text.push_str(&item.detail);
    for keyword in &item.keywords {
        text.push('\n');
        text.push_str(keyword);
    }
    for accessory in &item.accessories {
        text.push('\n');
        text.push_str(&accessory.label);
        text.push(' ');
        text.push_str(&accessory.value);
    }
    text.to_lowercase()
}

fn discover_extensions(dir: &Path, warnings: &mut Vec<String>) -> Vec<ExtensionEntry> {
    let mut extensions = Vec::new();
    for path in read_dir_sorted(dir, warnings) {
        if !path.is_dir() {
            continue;
        }
        match load_extension(&path, warnings) {
            Some(extension) => extensions.push(extension),
            None => continue,
        }
    }
    extensions
}

fn load_extension(dir: &Path, warnings: &mut Vec<String>) -> Option<ExtensionEntry> {
    let manifest = match load_manifest(dir) {
        Ok(manifest) => manifest,
        Err(reason) => {
            warnings.push(format!("{}: {reason}", warning_subject(dir)));
            return None;
        }
    };
    Some(ExtensionEntry {
        manifest,
        source: dir.display().to_string(),
        tag: FOLDER_TAG.to_owned(),
        commands: discover_commands(dir),
    })
}

fn extension_entry_from_installed(installed: &InstalledExtension) -> ExtensionEntry {
    let source_dir = PathBuf::from(&installed.source);
    ExtensionEntry {
        manifest: installed.manifest.clone(),
        source: installed.source.clone(),
        tag: installed.tag.clone(),
        commands: discover_commands(&source_dir),
    }
}

/// Parses `manifest.toml`/`manifest.json` with the store's own parser.
fn load_manifest(dir: &Path) -> Result<CapabilityManifest, String> {
    let mut found = None;
    for name in MANIFEST_FILE_NAMES {
        let path = dir.join(name);
        match fs::read_to_string(&path) {
            Ok(text) => {
                found = Some((name, text));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(format!("{name} is unreadable: {err}")),
        }
    }
    let Some((name, text)) = found else {
        return Err(format!(
            "no {} or {} (not an extension folder)",
            MANIFEST_FILE_NAMES[0], MANIFEST_FILE_NAMES[1]
        ));
    };
    let parsed = if text.trim_start().starts_with('{') {
        CapabilityManifest::load_json(&text)
    } else {
        CapabilityManifest::load_toml(&text)
    };
    parsed.map_err(|err| format!("{name} is invalid: {err}"))
}

/// One command per module in `commands/`, or the store layout's root module.
fn discover_commands(dir: &Path) -> Vec<ExtensionCommand> {
    let mut commands = Vec::new();
    let commands_dir = dir.join(COMMANDS_DIR_NAME);
    if commands_dir.is_dir() {
        let mut modules: Vec<PathBuf> = read_dir_sorted(&commands_dir, &mut Vec::new())
            .into_iter()
            .filter(|path| path.is_file() && is_module_file(path))
            .collect();
        modules.sort();
        for module in modules {
            if let Some(stem) = module.file_stem().and_then(|stem| stem.to_str()) {
                commands.push(command_from_module(stem, &module));
            }
        }
    }
    if commands.is_empty() {
        if let Some(module) = ROOT_MODULE_FILE_NAMES
            .iter()
            .map(|name| dir.join(name))
            .find(|path| path.is_file())
        {
            commands.push(command_from_module("main", &module));
        }
    }
    commands.sort_by(|left, right| left.id.cmp(&right.id));
    commands.dedup_by(|left, right| left.id == right.id);
    commands
}

fn command_from_module(command_id: &str, module: &Path) -> ExtensionCommand {
    let title = humanize(command_id);
    let mut keywords: Vec<String> = command_id
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_ascii_lowercase())
        .collect();
    keywords.push("extension".to_owned());
    keywords.extend(
        title
            .split_whitespace()
            .map(|word| word.to_ascii_lowercase()),
    );
    keywords.sort();
    keywords.dedup();
    ExtensionCommand {
        id: command_id.to_owned(),
        title,
        subtitle: module
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned(),
        module: module.to_path_buf(),
        keywords,
    }
}

fn discover_scripts(dir: &Path, warnings: &mut Vec<String>) -> Vec<ScriptCommand> {
    let mut paths = Vec::new();
    collect_files(dir, 0, &mut paths, warnings);
    paths.sort();
    let mut used_slugs: BTreeMap<String, usize> = BTreeMap::new();
    let mut scripts = Vec::new();
    for path in paths {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let file_name = file_name.to_owned();
        if fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0) > MAX_SCRIPT_BYTES {
            warnings.push(format!(
                "{}: skipped, larger than {} KiB",
                warning_subject(&path),
                MAX_SCRIPT_BYTES / 1024
            ));
            continue;
        }
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(err) => {
                if script_commands::interpreter_for(&file_name).is_some() {
                    warnings.push(format!("{}: unreadable: {err}", warning_subject(&path)));
                }
                continue;
            }
        };
        match script_commands::parse_script_headers(&file_name, &source) {
            Ok(metadata) => {
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(&file_name);
                let slug = unique_slug(stem, &mut used_slugs);
                scripts.push(ScriptCommand {
                    id: format!("{SCRIPT_ID_PREFIX}{slug}"),
                    slug,
                    path,
                    metadata,
                });
            }
            Err(err) => {
                // A file that looks like a script but has no usable headers is
                // a real problem; anything else in the folder is just noise.
                if script_commands::interpreter_for(&file_name).is_some() {
                    warnings.push(format!("{}: {err}", warning_subject(&path)));
                }
            }
        }
    }
    scripts
}

/// The log-safe subject for a discovery warning or evidence detail:
/// just the final path component. An extension/script directory lives
/// under the user's profile, so a full path would name the account in
/// every transcript and report that carries the warning.
fn warning_subject(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "[folder]".to_owned())
}

fn is_module_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            let extension = extension.to_ascii_lowercase();
            MODULE_EXTENSIONS.contains(&extension.as_str())
        })
}

/// A path-free sandbox cwd for scripts that do not create their own.
fn script_sandbox_dir() -> PathBuf {
    std::env::temp_dir().join("Zug").join("script-sandbox")
}

/// `read_dir` sorted by path, tolerant of a missing or unreadable folder.
fn read_dir_sorted(dir: &Path, warnings: &mut Vec<String>) -> Vec<PathBuf> {
    if dir.as_os_str().is_empty() {
        return Vec::new();
    }
    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            warnings.push(format!("{}: {err}", warning_subject(dir)));
            return Vec::new();
        }
    };
    let mut paths: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

/// Recursive, depth-capped, hidden/`node_modules`-skipping file walk.
fn collect_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, warnings: &mut Vec<String>) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    for path in read_dir_sorted(dir, warnings) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.starts_with('.') || name.eq_ignore_ascii_case("node_modules") {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, depth + 1, out, warnings);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// `Toggle HDR` from `toggle-hdr` (module file names are the only title source
/// on disk; the extension host supplies real titles through its view).
fn humanize(text: &str) -> String {
    let mut words = String::with_capacity(text.len());
    for word in text.split(|character: char| !character.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        if !words.is_empty() {
            words.push(' ');
        }
        let mut characters = word.chars();
        if let Some(first) = characters.next() {
            words.extend(first.to_uppercase());
            words.push_str(&characters.as_str().to_lowercase());
        }
    }
    if words.is_empty() {
        text.trim().to_owned()
    } else {
        words
    }
}

/// A header value without the quotes it is usually written with.
fn unquote(text: &str) -> &str {
    text.trim().trim_matches(['"', '\''])
}

fn slugify(text: &str) -> String {
    let mut slug = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_alphanumeric() {
            slug.extend(character.to_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "script".to_owned()
    } else {
        slug.to_owned()
    }
}

/// `dup`, `dup-2`, `dup-3` — two scripts with the same stem keep their own row.
///
/// The candidate is checked against `used` before it is handed out: a file
/// literally named `a-2.ps1` already owns the name the second `a.ps1` would
/// derive, and a duplicate id means `script_by_item_id` runs the wrong file.
fn unique_slug(stem: &str, used: &mut BTreeMap<String, usize>) -> String {
    let slug = slugify(stem);
    let mut count = used.get(&slug).copied().unwrap_or(0) + 1;
    let mut candidate = if count == 1 {
        slug.clone()
    } else {
        format!("{slug}-{count}")
    };
    while used.contains_key(&candidate) {
        count += 1;
        candidate = format!("{slug}-{count}");
    }
    used.insert(candidate.clone(), count);
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use zug_ext::store::{manifest_signature, LocalFolderTransport};
    use zug_ext::ui::{
        FormView, GridView, KanbanColumn, KanbanLite, ListSection, ListView, MenuBarExtra,
        SearchListView, UiAction,
    };

    const SILENT_SCRIPT: &str = "// @raycast.title Toggle Dark Mode\n\
                                 // @raycast.mode silent\n\
                                 // @raycast.description Flips the Windows theme\n\
                                 Write-Output done\n";
    const FULL_SCRIPT: &str = "# @zug.title Show System Report\n\
                                # @zug.mode fullOutput\n\
                                # @zug.argument1 \"filter\"\n\
                                Get-ComputerInfo\n";

    /// A temp folder that deletes itself (and everything in it) on drop.
    struct Scratch {
        path: PathBuf,
    }

    impl Scratch {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("zug-ext-runtime-{}-{tag}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("scratch dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn dir(&self, name: &str) -> PathBuf {
            let path = self.path.join(name);
            fs::create_dir_all(&path).expect("scratch subdir");
            path
        }

        fn write(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.path.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("scratch parent");
            }
            fs::write(&path, text).expect("write fixture");
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    /// Writes `<root>/extensions/<dir_name>` with a manifest and optional
    /// `commands/` modules, and returns the extension folder.
    fn write_extension(scratch: &Scratch, dir_name: &str, id: &str, modules: &[&str]) -> PathBuf {
        let root = scratch.path().join("extensions").join(dir_name);
        fs::create_dir_all(&root).expect("extension dir");
        let manifest = format!(
            "id = \"{id}\"\n\
             version = \"1.2.0\"\n\
             net_domains = [\"api.github.com\"]\n\
             fs_paths = [\"C:\\\\Users\\\\dev\\\\notes\"]\n\
             clipboard = true\n\
             shell = false\n"
        );
        fs::write(root.join("manifest.toml"), manifest).expect("manifest");
        if !modules.is_empty() {
            let commands = root.join(COMMANDS_DIR_NAME);
            fs::create_dir_all(&commands).expect("commands dir");
            for module in modules {
                fs::write(commands.join(module), "(module)\n").expect("module");
            }
        }
        root
    }

    /// A runner that records every plan and never spawns.
    struct FakeRunner {
        plans: Mutex<Vec<RunPlan>>,
        result: Mutex<Result<ScriptOutput, String>>,
    }

    impl FakeRunner {
        fn ok(stdout: &str, stderr: &str, exit_code: i32) -> Arc<Self> {
            Arc::new(Self {
                plans: Mutex::new(Vec::new()),
                result: Mutex::new(Ok(ScriptOutput::new(stdout, stderr, exit_code))),
            })
        }

        fn failing(message: &str) -> Arc<Self> {
            Arc::new(Self {
                plans: Mutex::new(Vec::new()),
                result: Mutex::new(Err(message.to_owned())),
            })
        }

        fn call_count(&self) -> usize {
            self.plans.lock().expect("plans").len()
        }
    }

    impl ScriptRunner for FakeRunner {
        fn run(&self, plan: &RunPlan) -> Result<ScriptOutput, String> {
            self.plans.lock().expect("plans").push(plan.clone());
            self.result.lock().expect("result").clone()
        }
    }

    struct FakeViews {
        view: ExtensionView,
    }

    impl ExtensionViewProvider for FakeViews {
        fn view(
            &self,
            _extension: &ExtensionEntry,
            _command: &ExtensionCommand,
            _query: &str,
        ) -> Result<ExtensionView, String> {
            Ok(self.view.clone())
        }
    }

    struct FailingViews(&'static str);

    impl ExtensionViewProvider for FailingViews {
        fn view(
            &self,
            _extension: &ExtensionEntry,
            _command: &ExtensionCommand,
            _query: &str,
        ) -> Result<ExtensionView, String> {
            Err(self.0.to_owned())
        }
    }

    /// Forces the process-wide lab flag on for one test and restores it after.
    struct LabGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prior: bool,
    }

    impl LabGuard {
        fn on() -> Self {
            let lock = crate::lab::lab_test_guard();
            let prior = zug_platform::lab_mode();
            zug_platform::set_lab_mode(true);
            Self { _lock: lock, prior }
        }
    }

    impl Drop for LabGuard {
        fn drop(&mut self) {
            zug_platform::set_lab_mode(self.prior);
        }
    }

    /// Unwraps a view outcome, failing the test (with the toast text) otherwise.
    fn into_view(outcome: ExtensionCommandOutcome) -> ExtensionViewState {
        match outcome {
            ExtensionCommandOutcome::OpenView(state) => state,
            ExtensionCommandOutcome::Toast(message) => {
                panic!("expected a view outcome, got the toast {message:?}")
            }
        }
    }

    fn sample_list() -> ExtensionView {
        ExtensionView::List(ListView {
            placeholder: "Search issues…".to_owned(),
            sections: vec![
                ListSection::new("Open")
                    .item(
                        ListItem::new("Fix HDR toggle")
                            .subtitle("zug/launcher#42")
                            .keywords(["display".to_owned()]),
                    )
                    .item(ListItem::new("Add blur slider")),
                ListSection::new("Closed")
                    .item(ListItem::new("Recycle bin empty").subtitle("zug/launcher#7")),
            ],
        })
    }

    #[test]
    fn missing_directories_discover_nothing_without_warnings() {
        let scratch = Scratch::new("missing");
        let catalog = ExtensionsCatalog::discover(
            scratch.path().join("no-extensions"),
            scratch.path().join("no-scripts"),
        );
        assert!(catalog.is_empty());
        assert!(catalog.extensions().is_empty());
        assert!(catalog.scripts().is_empty());
        assert!(catalog.search_items().is_empty());
        assert!(catalog.installed_extensions().is_empty());
        assert!(
            catalog.warnings().is_empty(),
            "missing folders are not errors: {:?}",
            catalog.warnings()
        );
        assert_eq!(
            catalog.extensions_dir(),
            Some(scratch.path().join("no-extensions").as_path())
        );
        assert_eq!(catalog.scripts_dir(), scratch.path().join("no-scripts"));
        assert!(ExtensionsCatalog::empty().is_empty());
    }

    #[test]
    fn empty_folders_and_stray_files_are_tolerated() {
        let scratch = Scratch::new("junk");
        scratch.write("extensions/stray.txt", "not an extension");
        scratch.write("scripts/README.md", "# Notes\n\nNothing to run here.\n");
        let catalog = ExtensionsCatalog::discover(
            scratch.path().join("extensions"),
            scratch.path().join("scripts"),
        );
        assert!(catalog.is_empty());
        assert!(
            catalog.warnings().is_empty(),
            "plain files are skipped quietly: {:?}",
            catalog.warnings()
        );
    }

    #[test]
    fn script_commands_are_discovered_and_planned() {
        let scratch = Scratch::new("scripts");
        scratch.write("scripts/toggle-dark-mode.ps1", SILENT_SCRIPT);
        scratch.write("scripts/report.ps1", FULL_SCRIPT);
        scratch.write("scripts/nested/deep.py", "# @zug.title Nested\nprint(1)\n");
        scratch.write("scripts/broken.py", "print('no header block')\n");
        let host = ExtensionsHost::discover(
            scratch.path().join("no-extensions"),
            scratch.path().join("scripts"),
        );
        let catalog = host.catalog();
        assert_eq!(catalog.scripts().len(), 3, "{:?}", catalog.warnings());
        let ids: Vec<&str> = catalog
            .scripts()
            .iter()
            .map(|script| script.id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec!["script:deep", "script:report", "script:toggle-dark-mode"],
            "ids are stable and sorted (the nested script keeps its file stem)"
        );
        let silent = catalog
            .script_by_item_id("script:toggle-dark-mode")
            .expect("silent script");
        assert_eq!(silent.title(), "Toggle Dark Mode");
        assert_eq!(silent.mode(), &ScriptMode::Silent);
        assert_eq!(silent.description(), "Flips the Windows theme");
        assert_eq!(
            catalog
                .script_by_slug("toggle-dark-mode")
                .map(|s| s.id.as_str()),
            Some("script:toggle-dark-mode")
        );
        let plan = host.script_plan(silent, "hdr on");
        assert_eq!(plan.program, "powershell");
        assert_eq!(
            plan.args,
            vec![silent.path.to_string_lossy().into_owned()],
            "a script without declared arguments never receives the query"
        );
        assert_eq!(plan.timeout, Duration::from_secs(30));
        let report = catalog
            .script_by_item_id("script:report")
            .expect("full output script");
        let plan = host.script_plan(report, "cpu load right now");
        assert_eq!(
            plan.args,
            vec![
                report.path.to_string_lossy().into_owned(),
                "cpu load right now".to_owned()
            ],
            "the last declared argument takes the rest of the query"
        );
        assert!(
            catalog
                .warnings()
                .iter()
                .any(|warning| warning.contains("broken.py")),
            "a script-looking file with broken headers is reported: {:?}",
            catalog.warnings()
        );
    }

    #[test]
    fn duplicate_script_stems_keep_distinct_rows() {
        let scratch = Scratch::new("duplicates");
        scratch.write("scripts/dup.py", "# @zug.title First Dup\nprint(1)\n");
        scratch.write(
            "scripts/other/dup.py",
            "# @zug.title Second Dup\nprint(2)\n",
        );
        let host =
            ExtensionsHost::discover(scratch.path().join("ext"), scratch.path().join("scripts"));
        let ids: Vec<&str> = host
            .catalog()
            .scripts()
            .iter()
            .map(|script| script.id.as_str())
            .collect();
        assert_eq!(ids, vec!["script:dup", "script:dup-2"]);
        assert_eq!(
            host.catalog()
                .script_by_item_id("script:dup-2")
                .map(|script| script.title().to_owned()),
            Some("Second Dup".to_owned())
        );
    }

    #[test]
    fn a_derived_slug_never_collides_with_a_real_file_name() {
        // Regression (EXT audit F6): files `a.py`, `a-2.py`, `a.py` (different
        // folders) used to yield ids `a`, `a-2`, `a-2`, so selecting the last
        // row ran the second file.
        let scratch = Scratch::new("slug-collision");
        scratch.write("scripts/a.py", "# @zug.title First A\nprint(1)\n");
        scratch.write(
            "scripts/one/a-2.py",
            "# @zug.title Literal A Two\nprint(2)\n",
        );
        scratch.write("scripts/two/a.py", "# @zug.title Third A\nprint(3)\n");
        let host =
            ExtensionsHost::discover(scratch.path().join("ext"), scratch.path().join("scripts"));
        let ids: Vec<&str> = host
            .catalog()
            .scripts()
            .iter()
            .map(|script| script.id.as_str())
            .collect();
        assert_eq!(ids, vec!["script:a", "script:a-2", "script:a-3"]);
        let titles: Vec<String> = ids
            .iter()
            .map(|id| {
                host.catalog()
                    .script_by_item_id(id)
                    .unwrap_or_else(|| panic!("{id} resolves to a script"))
                    .title()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            titles,
            vec!["First A", "Literal A Two", "Third A"],
            "each row keeps its own file"
        );
    }

    #[test]
    fn installed_extensions_expose_commands_and_capabilities() {
        let scratch = Scratch::new("extensions");
        write_extension(
            &scratch,
            "gh-prs",
            "gh-prs",
            &["open-issues.wat", "review_prs.wasm"],
        );
        write_extension(&scratch, "walls", "walls", &[]);
        let catalog = ExtensionsCatalog::discover(
            scratch.path().join("extensions"),
            scratch.path().join("no-scripts"),
        );
        assert_eq!(catalog.extensions().len(), 2);
        assert!(catalog.warnings().is_empty(), "{:?}", catalog.warnings());
        let gh = catalog.extension("gh-prs").expect("gh-prs installed");
        let command_ids: Vec<&str> = gh.commands.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(command_ids, vec!["open-issues", "review_prs"]);
        assert_eq!(gh.commands[0].title, "Open Issues");
        assert_eq!(gh.commands[1].title, "Review Prs");
        assert_eq!(gh.commands[0].item_id("gh-prs"), "ext:gh-prs:open-issues");
        assert_eq!(gh.commands[0].subtitle, "open-issues.wat");
        assert_eq!(gh.tag, FOLDER_TAG);
        let capabilities = gh.capabilities();
        assert!(capabilities.contains(&"net:api.github.com".to_owned()));
        assert!(capabilities.contains(&"clipboard".to_owned()));
        assert!(!capabilities.iter().any(|entry| entry == "shell"));
        let walls = catalog.extension("walls").expect("walls installed");
        assert!(walls.commands.is_empty(), "no module, no command rows");
        let summaries = catalog.installed_extensions();
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].id, "gh-prs");
        assert_eq!(summaries[0].version, "1.2.0");
        assert_eq!(summaries[0].command_count(), 2);
        assert_eq!(summaries[0].commands[0].id, "open-issues");
        assert_eq!(summaries[1].id, "walls");
        assert_eq!(summaries[1].command_count(), 0);
    }

    #[test]
    fn invalid_manifests_are_reported_and_skipped() {
        let scratch = Scratch::new("bad-manifest");
        scratch.write("extensions/broken/manifest.toml", "version = \"1.0.0\"\n");
        scratch.write("extensions/no-manifest/module.wat", "(module)\n");
        let catalog = ExtensionsCatalog::discover(
            scratch.path().join("extensions"),
            scratch.path().join("no-scripts"),
        );
        assert!(catalog.extensions().is_empty());
        assert_eq!(catalog.warnings().len(), 2, "{:?}", catalog.warnings());
        assert!(
            catalog.warnings()[0].contains("required"),
            "the missing id is named: {:?}",
            catalog.warnings()
        );
        assert!(
            catalog.warnings()[1].contains("manifest.toml"),
            "the missing manifest is named: {:?}",
            catalog.warnings()
        );
    }

    #[test]
    fn a_store_install_is_read_through_its_verified_manifest() {
        let scratch = Scratch::new("store");
        let source = scratch.dir("source-extension");
        let manifest =
            "id = \"walls\"\nversion = \"2.0.0\"\nnet_domains = [\"images.example.com\"]\n";
        fs::write(source.join("manifest.toml"), manifest).expect("manifest");
        fs::write(source.join("module.wat"), "(module)\n").expect("artifact");
        let mut store = ExtensionStore::new();
        let signature = manifest_signature(manifest.as_bytes());
        store
            .install(
                source.to_str().expect("utf-8 scratch path"),
                "2.0.0",
                Some(&signature),
                &LocalFolderTransport,
            )
            .expect("offline folder install");
        let catalog = ExtensionsCatalog::from_store(&store, scratch.path().join("scripts"));
        assert_eq!(catalog.extensions().len(), 1);
        assert_eq!(
            catalog.extensions_dir(),
            None,
            "a store catalog scans no folder"
        );
        let walls = catalog.extension("walls").expect("installed walls");
        assert_eq!(walls.tag, "2.0.0");
        assert_eq!(walls.source, source.display().to_string());
        let command_ids: Vec<&str> = walls.commands.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            command_ids,
            vec!["main"],
            "the store layout ships one root module"
        );
        assert_eq!(walls.commands[0].title, "Main");
        assert_eq!(
            catalog.search_items()[0].id,
            "ext:walls:main",
            "store installs become root-search rows too"
        );
    }

    #[test]
    fn duplicate_extension_ids_keep_the_first_folder() {
        let scratch = Scratch::new("duplicate-extensions");
        write_extension(&scratch, "a-first", "walls", &["pick.wat"]);
        write_extension(&scratch, "b-second", "walls", &["other.wat"]);
        let catalog = ExtensionsCatalog::discover(
            scratch.path().join("extensions"),
            scratch.path().join("no-scripts"),
        );
        assert_eq!(catalog.extensions().len(), 1);
        assert_eq!(catalog.extensions()[0].commands[0].id, "pick");
        assert!(
            catalog
                .warnings()
                .iter()
                .any(|warning| warning.contains("duplicate extension id")),
            "{:?}",
            catalog.warnings()
        );
    }

    #[test]
    fn search_items_use_stable_ids_and_lowercase_keywords() {
        let scratch = Scratch::new("search-items");
        write_extension(&scratch, "gh-prs", "gh-prs", &["open-issues.wat"]);
        scratch.write("scripts/toggle-dark-mode.ps1", SILENT_SCRIPT);
        scratch.write("scripts/report.ps1", FULL_SCRIPT);
        let host = ExtensionsHost::discover(
            scratch.path().join("extensions"),
            scratch.path().join("scripts"),
        );
        let items = host.search_items();
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "ext:gh-prs:open-issues",
                "script:report",
                "script:toggle-dark-mode"
            ],
            "extension rows come first, then scripts, both in stable order"
        );
        for item in &items {
            assert_eq!(item.kind, ItemKind::Command);
            assert!(
                !item.title.trim().is_empty(),
                "every row has a title: {item:?}"
            );
            assert!(
                item.keywords
                    .iter()
                    .all(|keyword| *keyword == keyword.to_ascii_lowercase()),
                "keywords are lowercase: {item:?}"
            );
        }
        assert_eq!(items[0].subtitle, "Extension · gh-prs");
        assert_eq!(items[1].subtitle, "Script · fullOutput");
        assert!(items[1].keywords.iter().any(|keyword| keyword == "filter"));
        assert!(items[1].keywords.iter().any(|keyword| keyword == "script"));
        assert_eq!(items[2].aliases, vec!["toggle-dark-mode".to_owned()]);
        assert_eq!(host.installed_extensions().len(), 1);
    }

    #[test]
    fn list_views_filter_sections_and_keep_the_selection_in_range() {
        let mut state =
            ExtensionViewState::from_view("ext:gh-prs:open-issues", "Open Issues", sample_list());
        assert_eq!(state.kind(), "list");
        assert_eq!(state.title(), "Open Issues");
        assert_eq!(state.id(), "ext:gh-prs:open-issues");
        assert_eq!(state.rows().len(), 3, "all sections flatten into one list");
        assert_eq!(state.visible_count(), 3);
        assert_eq!(state.selection(), 0);
        assert_eq!(
            state.selected_row().map(|row| row.title.as_str()),
            Some("Fix HDR toggle")
        );
        state.move_selection(1);
        assert_eq!(
            state.selected_row().map(|row| row.title.as_str()),
            Some("Add blur slider")
        );
        state.move_selection(99);
        assert_eq!(state.selection(), 2, "the selection clamps at the last row");
        state.move_selection(-99);
        assert_eq!(
            state.selection(),
            0,
            "the selection clamps at the first row"
        );
        state.set_selection(2);
        assert_eq!(state.selection(), 2);
        state.set_selection(99);
        assert_eq!(state.selection(), 2, "set_selection clamps too");

        state.set_query("DISPLAY");
        assert_eq!(state.rows().len(), 1, "keywords match case-insensitively");
        assert_eq!(state.selection(), 0, "a new query resets the selection");
        assert_eq!(
            state.selected_row().map(|row| row.title.as_str()),
            Some("Fix HDR toggle")
        );
        state.set_query("recycle #7");
        assert_eq!(state.rows().len(), 1, "every token must match");
        assert_eq!(
            state.selected_row().map(|row| row.title.as_str()),
            Some("Recycle bin empty")
        );
        state.set_query("nothing matches this");
        assert!(state.rows().is_empty());
        assert_eq!(state.visible_count(), 0);
        assert!(state.selected_row().is_none());
        assert_eq!(state.activate_selected(), None);
        state.move_selection(1);
        assert_eq!(state.selection(), 0, "an empty list cannot select anything");
        state.set_query("");
        assert_eq!(
            state.rows().len(),
            3,
            "clearing the query restores the list"
        );
        assert_eq!(state.all_rows().count(), 3);
    }

    #[test]
    fn detail_views_expose_metadata_rows_and_filter_them() {
        let view = ExtensionView::Detail(DetailView {
            title: "PR 42".to_owned(),
            markdown: "# PR 42\n\nFixes the HDR flicker.".to_owned(),
            metadata: vec![
                DetailMetadata {
                    label: "Status".to_owned(),
                    value: "Open".to_owned(),
                },
                DetailMetadata {
                    label: "Author".to_owned(),
                    value: "ada".to_owned(),
                },
            ],
        });
        let mut state = ExtensionViewState::from_view("ext:gh-prs:review-prs", "Review PRs", view);
        assert_eq!(state.kind(), "detail");
        assert_eq!(state.title(), "Review PRs");
        assert_eq!(state.rows().len(), 2);
        assert_eq!(state.rows()[0].title, "Status");
        assert_eq!(state.rows()[0].subtitle, "Open");
        state.set_query("ada");
        assert_eq!(state.rows().len(), 1);
        assert_eq!(
            state.selected_row().map(|row| row.title.as_str()),
            Some("Author")
        );
        assert_eq!(
            state.activate_selected(),
            Some(ExtensionActivation::Run {
                title: "Author".to_owned(),
                detail: "ada".to_owned()
            })
        );

        // A detail without metadata still shows one row (the markdown body).
        let bare = ExtensionViewState::from_view(
            "ext:gh-prs:about",
            "About",
            ExtensionView::Detail(DetailView {
                title: "About".to_owned(),
                markdown: "A tiny extension.".to_owned(),
                metadata: Vec::new(),
            }),
        );
        assert_eq!(bare.rows().len(), 1);
        assert_eq!(bare.rows()[0].title, "About");
        assert_eq!(
            bare.activate_selected(),
            Some(ExtensionActivation::Run {
                title: "About".to_owned(),
                detail: "A tiny extension.".to_owned()
            })
        );
    }

    #[test]
    fn every_view_family_derives_navigable_rows() {
        let form = FormView {
            title: "New Issue".to_owned(),
            fields: vec![
                FormField::text("repo", "Repository").required(),
                FormField {
                    id: "priority".to_owned(),
                    label: "Priority".to_owned(),
                    kind: FormFieldKind::Dropdown,
                    placeholder: String::new(),
                    required: true,
                    options: vec!["low".to_owned(), "high".to_owned()],
                },
            ],
            submit_title: "Create".to_owned(),
        };
        let mut form_state = ExtensionViewState::from_view(
            "ext:gh-prs:new-issue",
            "New Issue",
            ExtensionView::Form(form),
        );
        assert_eq!(form_state.rows().len(), 2);
        assert_eq!(form_state.rows()[0].title, "Repository");
        assert!(form_state.rows()[0].subtitle.contains("required"));
        assert!(form_state.rows()[1].subtitle.contains("low, high"));
        assert_eq!(
            form_state.activate_selected(),
            Some(ExtensionActivation::Submit {
                title: "Create".to_owned(),
                fields: vec!["repo".to_owned(), "priority".to_owned()]
            })
        );
        form_state.set_query("priority");
        assert_eq!(form_state.rows().len(), 1);
        assert_eq!(form_state.rows()[0].title, "Priority");

        let mut grid_state = ExtensionViewState::from_view(
            "ext:walls:pick",
            "Pick Wallpaper",
            ExtensionView::Grid(GridView {
                title: "Walls".to_owned(),
                columns: 3,
                items: vec![GridItem {
                    title: "Aurora".to_owned(),
                    subtitle: "1920×1080".to_owned(),
                    icon: "pic".to_owned(),
                    keywords: vec!["northern lights".to_owned()],
                }],
            }),
        );
        assert_eq!(grid_state.kind(), "grid");
        assert_eq!(grid_state.rows().len(), 1);
        assert_eq!(grid_state.rows()[0].accessories[0].value, "pic");
        grid_state.set_query("northern");
        assert_eq!(grid_state.rows().len(), 1, "grid keywords are searchable");
        grid_state.set_query("desert");
        assert!(grid_state.rows().is_empty());

        let table_state = ExtensionViewState::from_view(
            "ext:file:list",
            "Files",
            ExtensionView::Table(TableView {
                columns: vec!["Name".to_owned(), "Size".to_owned()],
                rows: vec![vec!["a.txt".to_owned(), "4 KB".to_owned()]],
            }),
        );
        assert_eq!(table_state.rows()[0].title, "a.txt");
        assert_eq!(table_state.rows()[0].subtitle, "4 KB");

        let others = vec![
            ExtensionView::SearchList(SearchListView {
                placeholder: "Search…".to_owned(),
                sections: vec![ListSection::new("Results").item(ListItem::new("One"))],
                footer_hint: "↵ Open".to_owned(),
            }),
            ExtensionView::ActionPanel(zug_ext::ui::ActionPanel {
                title: "Actions".to_owned(),
                actions: vec![UiAction::new("Open").shortcut("⌘O").default_action()],
            }),
            ExtensionView::MenuBarExtra(MenuBarExtra {
                title: "Zug".to_owned(),
                tooltip: "Zug".to_owned(),
                items: vec!["Quit".to_owned()],
                default_action: "quit".to_owned(),
            }),
            ExtensionView::Chart(zug_ext::ui::ChartView {
                kind: ChartKind::Bar,
                title: "Load".to_owned(),
                data: vec![1.0, 2.0, 3.0],
            }),
            ExtensionView::Kanban(KanbanLite {
                title: "Board".to_owned(),
                columns: vec![KanbanColumn {
                    name: "To Do".to_owned(),
                    cards: vec!["Ship it".to_owned()],
                }],
            }),
        ];
        for view in others {
            let kind = view.kind();
            let state = ExtensionViewState::from_view("ext:x:y", "View", view);
            assert!(
                !state.rows().is_empty(),
                "every view family renders rows: {kind}"
            );
        }
    }

    #[test]
    fn copy_accessories_turn_enter_into_a_copy() {
        let view = ExtensionView::List(ListView {
            placeholder: String::new(),
            sections: vec![ListSection::new("Results")
                .item(
                    ListItem::new("PR 42")
                        .accessory(Accessory::copy("Copy", "https://github.com/zug/42")),
                )
                .item(ListItem::new("PR 7"))],
        });
        let mut state = ExtensionViewState::from_view("ext:gh:prs", "PRs", view);
        assert_eq!(
            state.activate_selected(),
            Some(ExtensionActivation::Copy {
                title: "PR 42".to_owned(),
                text: "https://github.com/zug/42".to_owned()
            })
        );
        state.move_selection(1);
        assert_eq!(
            state.activate_selected(),
            Some(ExtensionActivation::Run {
                title: "PR 7".to_owned(),
                detail: String::new()
            })
        );
    }

    fn modes_host() -> (Scratch, ExtensionsHost, Arc<FakeRunner>) {
        let scratch = Scratch::new("modes");
        scratch.write(
            "scripts/silent.ps1",
            "# @zug.title Silent Run\n# @zug.mode silent\n",
        );
        scratch.write(
            "scripts/compact.ps1",
            "# @zug.title Compact Run\n# @zug.mode compact\n",
        );
        scratch.write(
            "scripts/full.ps1",
            "# @zug.title Full Run\n# @zug.mode fullOutput\n",
        );
        scratch.write(
            "scripts/inline.ps1",
            "# @zug.title Inline Run\n# @zug.mode inline\n# @zug.refreshInterval 2000\n",
        );
        let runner = FakeRunner::ok("line one\nline two\n", "warn\n", 0);
        let injected: Arc<dyn ScriptRunner> = runner.clone();
        let host = ExtensionsHost::discover(
            scratch.path().join("no-extensions"),
            scratch.path().join("scripts"),
        )
        .with_mode(ExecutionMode::Live)
        .with_runner(injected);
        (scratch, host, runner)
    }

    #[test]
    fn script_modes_map_to_toasts_and_views() {
        let (_scratch, host, runner) = modes_host();
        let silent = execute_extension_or_script("script:silent", "", &host).expect("known script");
        assert_eq!(silent.toast(), Some("line one"));
        let compact =
            execute_extension_or_script("script:compact", "", &host).expect("known script");
        assert_eq!(compact.toast(), Some("line one"));
        let full = execute_extension_or_script("script:full", "", &host).expect("known script");
        let view = full.view().expect("fullOutput opens a view");
        assert_eq!(view.kind(), "script");
        assert_eq!(view.title(), "Full Run");
        assert_eq!(view.refresh_ms(), None);
        assert_eq!(view.rows()[0].title, "line one");
        assert_eq!(view.rows()[1].title, "line two");
        assert_eq!(view.rows()[2].title, "warn");
        assert_eq!(view.rows()[2].subtitle, "stderr", "stderr is flagged");
        assert_eq!(
            view.activate_selected(),
            Some(ExtensionActivation::Copy {
                title: "Full Run".to_owned(),
                text: "line one\nline two\nwarn\n".to_owned()
            })
        );
        let inline = execute_extension_or_script("script:inline", "", &host).expect("known script");
        let view = inline.view().expect("inline opens a view");
        assert_eq!(view.refresh_ms(), Some(2000));
        assert_eq!(runner.call_count(), 4, "every live script launch runs");
    }

    #[test]
    fn a_failing_runner_reports_a_toast() {
        let scratch = Scratch::new("failing-runner");
        scratch.write(
            "scripts/full.ps1",
            "# @zug.title Full Run\n# @zug.mode fullOutput\n",
        );
        let host = ExtensionsHost::discover(
            scratch.path().join("no-extensions"),
            scratch.path().join("scripts"),
        )
        .with_mode(ExecutionMode::Live)
        .with_runner(FakeRunner::failing("interpreter is missing"));
        let outcome = execute_extension_or_script("script:full", "", &host).expect("known script");
        assert_eq!(
            outcome.toast(),
            Some("Full Run failed: interpreter is missing")
        );
    }

    #[test]
    fn the_default_runner_never_spawns_and_says_so() {
        let scratch = Scratch::new("unattached");
        scratch.write(
            "scripts/full.ps1",
            "# @zug.title Full Run\n# @zug.mode fullOutput\n",
        );
        let host = ExtensionsHost::discover(
            scratch.path().join("no-extensions"),
            scratch.path().join("scripts"),
        )
        .with_mode(ExecutionMode::Live);
        let outcome = execute_extension_or_script("script:full", "", &host).expect("known script");
        let toast = outcome.toast().expect("an unattached runner cannot run");
        assert!(
            toast.contains("no script process runner is attached"),
            "{toast}"
        );
    }

    #[test]
    fn declared_arguments_are_filled_from_the_query() {
        let scratch = Scratch::new("arguments");
        scratch.write(
            "scripts/issue.ps1",
            "# @zug.title Open Issue\n\
             # @zug.mode fullOutput\n\
             # @zug.argument1 \"owner\"\n\
             # @zug.argument2 \"title\"\n",
        );
        let host = ExtensionsHost::discover(
            scratch.path().join("no-extensions"),
            scratch.path().join("scripts"),
        );
        let script = host
            .catalog()
            .script_by_item_id("script:issue")
            .expect("issue script");
        let plan = host.script_plan(script, "zug liquid glass launcher");
        assert_eq!(
            plan.args,
            vec![
                script.path.to_string_lossy().into_owned(),
                "zug".to_owned(),
                "liquid glass launcher".to_owned()
            ]
        );
        let plan = host.script_plan(script, "  ");
        assert_eq!(
            plan.args,
            vec![script.path.to_string_lossy().into_owned()],
            "an empty query passes no argument"
        );
    }

    #[test]
    fn script_output_rows_drop_ansi_escapes() {
        let output = ScriptOutput::new("\u{1b}[31mred\u{1b}[0m\n", "warn\n", 0);
        let state = ExtensionViewState::from_output("script:color", "Color", output, None);
        assert_eq!(state.rows()[0].title, "red");
        assert!(!state.rows()[0].title.contains('\u{1b}'));
        assert_eq!(
            state.activate_selected(),
            Some(ExtensionActivation::Copy {
                title: "Color".to_owned(),
                text: "red\nwarn\n".to_owned()
            })
        );
        let empty = ExtensionViewState::from_output(
            "script:none",
            "Nothing",
            ScriptOutput::default(),
            None,
        );
        assert_eq!(empty.rows()[0].title, "No output");
    }

    #[test]
    fn dry_run_never_touches_the_runner_or_the_view_provider() {
        let scratch = Scratch::new("dry-run");
        scratch.write(
            "scripts/full.ps1",
            "# @zug.title Full Run\n# @zug.mode fullOutput\n",
        );
        write_extension(&scratch, "gh-prs", "gh-prs", &["open-issues.wat"]);
        let runner = FakeRunner::ok("spawned!", "", 0);
        let injected: Arc<dyn ScriptRunner> = runner.clone();
        let host = ExtensionsHost::discover(
            scratch.path().join("extensions"),
            scratch.path().join("scripts"),
        )
        .with_mode(ExecutionMode::DryRun)
        .with_runner(injected)
        .with_views(Arc::new(FailingViews("the provider must not be called")));

        let script =
            execute_extension_or_script("script:full", "cpu", &host).expect("known script");
        let view = script.view().expect("fullOutput still opens a view");
        assert!(
            view.rows()[0].title.starts_with("Dry run: powershell"),
            "the plan is the output: {:?}",
            view.rows()[0].title
        );
        let extension =
            execute_extension_or_script("ext:gh-prs:open-issues", "hdr", &host).expect("known");
        let view = extension.view().expect("a dry run shows a detail view");
        assert_eq!(view.view().map(ExtensionView::kind), Some("detail"));
        assert_eq!(view.title(), "Open Issues");
        assert!(
            view.rows()
                .iter()
                .any(|row| row.title == "Extension" && row.subtitle == "gh-prs"),
            "the plan names the extension: {:?}",
            view.rows()
        );
        assert!(view
            .rows()
            .iter()
            .any(|row| row.title == "Command" && row.subtitle == "open-issues"));
        assert_eq!(runner.call_count(), 0, "dry-run never calls the runner");
    }

    #[test]
    fn lab_mode_forces_dry_run_and_records_the_plan() {
        let scratch = Scratch::new("lab");
        scratch.write(
            "scripts/full.ps1",
            "# @zug.title Full Run\n# @zug.mode fullOutput\n",
        );
        let _guard = LabGuard::on();
        zug_platform::log().clear();
        let runner = FakeRunner::ok("spawned!", "", 0);
        let injected: Arc<dyn ScriptRunner> = runner.clone();
        let host = ExtensionsHost::discover(
            scratch.path().join("no-extensions"),
            scratch.path().join("scripts"),
        )
        .with_runner(injected);
        assert_eq!(
            host.mode(),
            ExecutionMode::DryRun,
            "a host built in lab mode is dry-run for its whole life"
        );
        let outcome = execute_extension_or_script("script:full", "", &host).expect("known script");
        assert!(outcome.view().is_some());
        assert_eq!(runner.call_count(), 0);
        let entries = zug_platform::log().entries();
        assert!(
            entries.iter().any(|entry| entry.api == "CreateProcessW"),
            "the spawn intent is recorded: {entries:?}"
        );
        zug_platform::log().clear();
    }

    #[test]
    fn a_live_extension_command_is_wrapped_in_view_state() {
        let scratch = Scratch::new("live-extension");
        write_extension(&scratch, "gh-prs", "gh-prs", &["open-issues.wat"]);
        let host = ExtensionsHost::discover(
            scratch.path().join("extensions"),
            scratch.path().join("no-scripts"),
        )
        .with_mode(ExecutionMode::Live)
        .with_views(Arc::new(FakeViews {
            view: sample_list(),
        }));
        let outcome = execute_extension_or_script("ext:gh-prs:open-issues", "", &host)
            .expect("known command");
        let mut view = into_view(outcome);
        assert_eq!(view.id(), "ext:gh-prs:open-issues");
        assert_eq!(view.title(), "Open Issues");
        assert_eq!(view.rows().len(), 3);
        view.set_query("hdr");
        assert_eq!(view.rows().len(), 1);
        assert_eq!(view.kind(), "list");

        let failing = host.with_views(Arc::new(FailingViews("the module trapped")));
        let outcome = execute_extension_or_script("ext:gh-prs:open-issues", "", &failing)
            .expect("known command");
        assert_eq!(
            outcome.toast(),
            Some("Open Issues failed: the module trapped")
        );
    }

    #[test]
    fn the_default_view_provider_reports_that_no_host_is_attached() {
        let scratch = Scratch::new("unattached-views");
        write_extension(&scratch, "gh-prs", "gh-prs", &["open-issues.wat"]);
        let host = ExtensionsHost::discover(
            scratch.path().join("extensions"),
            scratch.path().join("no-scripts"),
        )
        .with_mode(ExecutionMode::Live);
        let outcome =
            execute_extension_or_script("ext:gh-prs:open-issues", "", &host).expect("known");
        let toast = outcome.toast().expect("no host attached");
        assert!(
            toast.contains("extension runtime is not attached"),
            "{toast}"
        );
    }

    #[test]
    fn unknown_ids_return_none() {
        let scratch = Scratch::new("unknown");
        scratch.write(
            "scripts/full.ps1",
            "# @zug.title Full Run\n# @zug.mode fullOutput\n",
        );
        write_extension(&scratch, "gh-prs", "gh-prs", &["open-issues.wat"]);
        let host = ExtensionsHost::discover(
            scratch.path().join("extensions"),
            scratch.path().join("scripts"),
        );
        assert!(execute_extension_or_script("ext:gh-prs:nope", "", &host).is_none());
        assert!(execute_extension_or_script("ext:nope:open-issues", "", &host).is_none());
        assert!(execute_extension_or_script("script:nope", "", &host).is_none());
        assert!(execute_extension_or_script("  ", "", &host).is_none());
        assert!(
            execute_extension_or_script("gh-prs", "", &host).is_none(),
            "ids must carry their prefix"
        );
        assert!(execute_extension_or_script("ext:gh-prs:open-issues", "", &host).is_some());
    }

    #[test]
    fn helpers_humanize_and_slugify_deterministically() {
        assert_eq!(humanize("toggle-hdr"), "Toggle Hdr");
        assert_eq!(humanize("review_prs"), "Review Prs");
        assert_eq!(humanize("main"), "Main");
        assert_eq!(humanize("--"), "--");
        assert_eq!(slugify("Toggle Dark Mode.ps1"), "toggle-dark-mode-ps1");
        assert_eq!(slugify("  "), "script");
        assert_eq!(
            plan_line(&RunPlan {
                program: "powershell".to_owned(),
                args: vec!["C:\\a b\\c.ps1".to_owned(), "x".to_owned()],
                sandbox_dir: PathBuf::from("C:\\tmp"),
                timeout: Duration::from_secs(5),
            }),
            "Dry run: powershell \"C:\\a b\\c.ps1\" x (timeout 5000 ms)"
        );
    }
}
