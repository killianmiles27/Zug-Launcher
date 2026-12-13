//! Safe launch execution for quicklinks (QL-01).
//!
//! Every launch funnels through [`CommandRunner`]: the production runner
//! is [`PlatformRunner`] (a thin call into
//! `zug_platform::run_system_command`, i.e. `ShellExecuteW` already gated
//! behind `skip_if_dry_run` with an exact log line, per AGENTS.md §2.4),
//! and tests use [`FakeRunner`], which records the command and never
//! touches the shell. This crate contains no `unsafe` and never calls
//! Win32 directly.
//!
//! Targets:
//!
//! * [`LaunchTarget::SystemUrl`] — open the URL with the default
//!   application (`ShellExecuteW open file=<url>`).
//! * [`LaunchTarget::BrowserProfile`] — the browser executable is launched
//!   with `--profile-directory=<profile>` (plus `--new-window` when set).
//!   The executable defaults to [`DEFAULT_BROWSER_EXE`] (`msedge.exe`,
//!   always present on Windows 11); callers needing Chrome configure
//!   their own executable through [`LaunchTarget::BrowserProfile`].
//! * [`LaunchTarget::OpenWithApp`] — the given app is launched with the
//!   URL as its single argument.

use crate::error::LinksError;
use std::sync::Mutex;

/// The default browser executable for profile launches.
pub const DEFAULT_BROWSER_EXE: &str = "msedge.exe";

/// Where a quicklink launches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchTarget {
    /// The system default application for the URL.
    SystemUrl,
    /// A browser executable with a profile (and optional new window).
    BrowserProfile {
        /// Browser executable name/path.
        executable: String,
        /// Profile directory name; empty means the browser default profile.
        profile: String,
        /// When `true`, add `--new-window`.
        new_window: bool,
    },
    /// The `Open With` app, launched with the URL as its argument.
    OpenWithApp {
        /// Executable for the app.
        app: String,
    },
}

impl LaunchTarget {
    /// A browser-profile target using the default browser executable.
    #[must_use]
    pub fn browser_profile(profile: impl Into<String>, new_window: bool) -> Self {
        Self::BrowserProfile {
            executable: DEFAULT_BROWSER_EXE.to_owned(),
            profile: profile.into(),
            new_window,
        }
    }

    /// An `Open With` app target.
    #[must_use]
    pub fn open_with(app: impl Into<String>) -> Self {
        Self::OpenWithApp { app: app.into() }
    }
}

/// The exact command [`launch_url`] executes (or, under dry-run, records).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchCommand {
    /// The file to open (executable, or the URL itself for `SystemUrl`).
    pub file: String,
    /// The parameters string, exactly as `ShellExecuteW` would receive it.
    pub parameters: String,
}

/// The outcome of a launch: under dry-run nothing executed and the intent
/// was recorded in the platform dry-run log instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// The dry-run log recorded what would have launched.
    DryRun,
    /// The OS was asked to launch (and, for `PlatformRunner`, did).
    Started,
}

/// Executes a file + parameters pair as an OS side effect.
pub trait CommandRunner {
    /// Runs `file` with `parameters`; the production runner gates dry-run.
    fn run(&self, file: &str, parameters: &str) -> Result<(), LinksError>;
}

/// The production runner: `zug_platform::run_system_command`, which is
/// `ShellExecuteW` and records the exact call instead of executing under
/// dry-run/lab (AGENTS.md §2.4). This is the only path that launches for
/// real, and it is unreachable in tests (they pass [`FakeRunner`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlatformRunner;

impl CommandRunner for PlatformRunner {
    fn run(&self, file: &str, parameters: &str) -> Result<(), LinksError> {
        zug_platform::run_system_command(file, parameters).map_err(LinksError::from)
    }
}

/// A runner that records commands and always succeeds — the test/lab seam.
///
/// Tests assert on [`FakeRunner::calls`]; the recorded pair is exactly
/// what `PlatformRunner` would hand to `ShellExecuteW`.
#[derive(Debug, Default)]
pub struct FakeRunner {
    /// Every command passed to `run`, in order.
    pub calls: Mutex<Vec<LaunchCommand>>,
}

impl FakeRunner {
    /// A fresh fake runner with no recorded calls.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every recorded command, in order.
    pub fn calls(&self) -> Vec<LaunchCommand> {
        self.calls
            .lock()
            .expect("fake runner mutex poisoned")
            .clone()
    }
}

impl CommandRunner for FakeRunner {
    fn run(&self, file: &str, parameters: &str) -> Result<(), LinksError> {
        self.calls
            .lock()
            .expect("fake runner mutex poisoned")
            .push(LaunchCommand {
                file: file.to_owned(),
                parameters: parameters.to_owned(),
            });
        Ok(())
    }
}

/// The command [`launch_url`] will execute for `url` under `target`.
///
/// Pure, so tests pin the exact `ShellExecuteW` arguments without any
/// side effect. A URL containing a space is double-quoted inside the
/// parameters string (the single-parameter contract of `ShellExecuteW`).
#[must_use]
pub fn build_launch_command(url: &str, target: &LaunchTarget) -> LaunchCommand {
    match target {
        LaunchTarget::SystemUrl => LaunchCommand {
            file: url.to_owned(),
            parameters: String::new(),
        },
        LaunchTarget::BrowserProfile {
            executable,
            profile,
            new_window,
        } => {
            let mut parameters = String::new();
            if !profile.trim().is_empty() {
                // Chromium profile directories are one argv token; quoting
                // keeps `Profile 1` a single argument instead of handing the
                // trailing word to the browser as an extra flag/URL.
                parameters.push_str("--profile-directory=");
                parameters.push_str(&quote_if_spaced(profile.trim()));
                parameters.push(' ');
            }
            if *new_window {
                parameters.push_str("--new-window ");
            }
            parameters.push_str(&quote_if_spaced(url));
            LaunchCommand {
                file: executable.clone(),
                parameters,
            }
        }
        LaunchTarget::OpenWithApp { app } => LaunchCommand {
            file: app.clone(),
            parameters: quote_if_spaced(url),
        },
    }
}

/// Double-quotes `value` when it contains a space or a quote, escaping any
/// embedded `"` so the value stays exactly one argv token.
fn quote_if_spaced(value: &str) -> String {
    if value.contains(' ') || value.contains('"') {
        format!("\"{}\"", escape_quotes(value))
    } else {
        value.to_owned()
    }
}

/// Escapes `"` for a quoted `ShellExecuteW` parameter following the
/// `CommandLineToArgvW` rules: a quote is literal when preceded by an odd
/// number of backslashes, so every existing backslash run is doubled before
/// the `\"` pair is emitted.
fn escape_quotes(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    let mut backslashes = 0usize;
    for ch in value.chars() {
        if ch == '\\' {
            backslashes += 1;
            out.push(ch);
            continue;
        }
        if ch == '"' {
            for _ in 0..=backslashes {
                out.push('\\');
            }
            out.push('"');
        } else {
            out.push(ch);
        }
        backslashes = 0;
    }
    out
}

/// Checks `target` is a launchable URL or file path.
///
/// Accepts `http://`, `https://` and `file://` URLs (via `url::Url`) plus
/// Windows paths (`C:\…`, `\\server\share\…`); anything else is rejected
/// before the runner ever sees it, so a typo can never reach the shell.
pub fn validate_launch_target(target: &str) -> Result<(), LinksError> {
    let target = target.trim();
    if target.is_empty() {
        return Err(LinksError::InvalidUrl("empty URL".to_owned()));
    }
    // `"` closes the quoted `ShellExecuteW` parameter, CR/LF split the
    // command line and NUL truncates the C string: a raw occurrence in the
    // target must never reach the shell. `url::Url` percent-encodes a raw
    // quote on parse, so the normalised form is accepted instead.
    if let Some(bad) = target.chars().find(|c| TARGET_FORBIDDEN.contains(c)) {
        return Err(LinksError::InvalidUrl(format!(
            "control character {bad:?} in launch target {target:?}"
        )));
    }
    // Windows drive paths (`C:\…`) would parse as the scheme `c`, so check
    // them (and UNC paths) before asking `url` to parse the target.
    if is_windows_path(target) {
        return Ok(());
    }
    if let Ok(parsed) = url::Url::parse(target) {
        return match parsed.scheme() {
            "http" | "https" | "file" => Ok(()),
            scheme => Err(LinksError::InvalidUrl(format!(
                "unsupported scheme {scheme:?} in {target:?}"
            ))),
        };
    }
    Err(LinksError::InvalidUrl(format!(
        "{target:?} is not an http(s)/file URL or a Windows path"
    )))
}

/// Whether `target` is a Windows drive path (`C:\…`) or a UNC path
/// (`\\server\share\…`), the two shapes `url::Url` cannot represent.
fn is_windows_path(target: &str) -> bool {
    let bytes = target.as_bytes();
    let drive_path = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    drive_path || target.starts_with(r"\\")
}

/// Characters a launch target (or an executable in one) may never contain.
const TARGET_FORBIDDEN: [char; 4] = ['"', '\r', '\n', '\0'];

/// Validates `target` and returns the exact string the shell will receive.
///
/// URLs are re-serialized through `url::Url`, so what was validated is what
/// the child process gets (`"` → `%22`, ` ` → `%20`). Windows paths are
/// opaque strings and are returned trimmed after the same metacharacter
/// check — they are never re-parsed.
fn normalized_launch_target(target: &str) -> Result<String, LinksError> {
    validate_launch_target(target)?;
    let trimmed = target.trim();
    if is_windows_path(trimmed) {
        return Ok(trimmed.to_owned());
    }
    Ok(url::Url::parse(trimmed)?.as_str().to_owned())
}

/// Validates a Chromium `--profile-directory` value.
///
/// The value is one argv token. `"` would escape the quoting
/// [`build_launch_command`] adds, CR/LF/NUL would split or truncate the
/// command line, `=`/`--` would turn it into a browser flag (the
/// `--disable-web-security` class of injection), and shell metacharacters
/// have no business in a profile directory. Ordinary Chrome directories
/// (`Default`, `Profile 1`, `Profile 2`) pass unchanged.
pub fn validate_browser_profile(profile: &str) -> Result<(), LinksError> {
    let profile = profile.trim();
    if profile.is_empty() {
        return Ok(());
    }
    if let Some(bad) = profile
        .chars()
        .find(|c| c.is_control() || matches!(c, '"' | '=' | '&' | '|' | '^' | '<' | '>'))
    {
        return Err(LinksError::Launch(format!(
            "invalid browser profile {profile:?}: illegal character {bad:?}"
        )));
    }
    if profile.starts_with('-') {
        return Err(LinksError::Launch(format!(
            "invalid browser profile {profile:?}: must not start with '-'"
        )));
    }
    Ok(())
}

/// Rejects an executable / app name that is empty or could break out of the
/// `ShellExecuteW` file + parameters pair.
fn validate_executable(file: &str) -> Result<(), LinksError> {
    if file.trim().is_empty() {
        return Err(LinksError::Launch(
            "empty executable in launch target".to_owned(),
        ));
    }
    if let Some(bad) = file.chars().find(|c| TARGET_FORBIDDEN.contains(c)) {
        return Err(LinksError::Launch(format!(
            "illegal character {bad:?} in launch executable {file:?}"
        )));
    }
    Ok(())
}

/// Validates a whole launch: the rendered target must be launchable and the
/// [`LaunchTarget`]'s own strings must not be able to inject browser flags
/// or a second command-line argument.
pub fn validate_launch_request(url: &str, target: &LaunchTarget) -> Result<(), LinksError> {
    normalized_launch_target(url)?;
    match target {
        LaunchTarget::SystemUrl => Ok(()),
        LaunchTarget::BrowserProfile {
            executable,
            profile,
            ..
        } => {
            validate_executable(executable)?;
            validate_browser_profile(profile)
        }
        LaunchTarget::OpenWithApp { app } => validate_executable(app),
    }
}

/// Launches a rendered quicklink URL under `target` through `runner`.
///
/// The target is validated and normalised first, so neither an invalid URL
/// nor a parameter-injecting profile/app can reach the shell, and the child
/// process receives exactly the string that was validated.
/// Returns [`LaunchOutcome::DryRun`] when the process is dry-running (lab
/// or `ZUG_DRY_RUN=1`); the production runner then only records the call.
pub fn launch_url(
    runner: &dyn CommandRunner,
    url: &str,
    target: &LaunchTarget,
) -> Result<LaunchOutcome, LinksError> {
    let target_url = normalized_launch_target(url)?;
    validate_launch_request(&target_url, target)?;
    let command = build_launch_command(&target_url, target);
    runner.run(&command.file, &command.parameters)?;
    Ok(if zug_platform::dry_run_enabled() {
        LaunchOutcome::DryRun
    } else {
        LaunchOutcome::Started
    })
}

/// Test-only lock serializing updates of process-wide platform dry-run state.
///
/// `zug_platform::set_lab_mode` is process-wide, so tests that toggle it
/// must take this lock (used by `launch`, `favicon` and `tabs` tests).
#[cfg(test)]
pub(crate) static PLATFORM_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Platform dry-run state is process-wide; serialize these tests.
    // Shared crate-wide (favicon and tabs tests take this lock too).
    use super::PLATFORM_TEST_LOCK;

    #[test]
    fn system_url_opens_the_url_with_no_parameters() {
        let command =
            build_launch_command("https://example.test/?q=a%20b", &LaunchTarget::SystemUrl);
        assert_eq!(
            command,
            LaunchCommand {
                file: "https://example.test/?q=a%20b".to_owned(),
                parameters: String::new()
            }
        );
    }

    #[test]
    fn profile_target_passes_profile_and_new_window_flags() {
        let target = LaunchTarget::browser_profile("work", true);
        let command = build_launch_command("https://example.test", &target);
        assert_eq!(command.file, "msedge.exe");
        assert_eq!(
            command.parameters,
            "--profile-directory=work --new-window https://example.test"
        );

        let default_profile = LaunchTarget::browser_profile("", false);
        let command = build_launch_command("https://example.test", &default_profile);
        assert_eq!(command.parameters, "https://example.test");

        let custom = LaunchTarget::BrowserProfile {
            executable: "chrome.exe".to_owned(),
            profile: "zug".to_owned(),
            new_window: false,
        };
        let command = build_launch_command("https://example.test", &custom);
        assert_eq!(command.file, "chrome.exe");
        assert_eq!(
            command.parameters,
            "--profile-directory=zug https://example.test"
        );
    }

    #[test]
    fn open_with_passes_the_url_as_the_argument() {
        let command =
            build_launch_command("https://example.test", &LaunchTarget::open_with("code.cmd"));
        assert_eq!(
            command,
            LaunchCommand {
                file: "code.cmd".to_owned(),
                parameters: "https://example.test".to_owned()
            }
        );
    }

    #[test]
    fn profile_names_with_spaces_are_quoted_and_injection_is_rejected() {
        // `Profile 1` is the real Chromium directory name: it must stay one
        // argv token for the browser.
        let command = build_launch_command(
            "https://example.test",
            &LaunchTarget::browser_profile("Profile 1", false),
        );
        assert_eq!(
            command.parameters,
            "--profile-directory=\"Profile 1\" https://example.test"
        );

        // A quote / `=` / leading `-` would turn the profile into a browser
        // flag, so it is refused before the shell sees it.
        for bad in [
            "work\" --disable-web-security",
            "work=--disable-web-security",
            "--new-window",
            "work\r\nX",
            "work\tX",
            "work; & calc",
        ] {
            assert!(
                validate_browser_profile(bad).is_err(),
                "{bad:?} must be rejected"
            );
        }
        for ok in ["", "Default", "Profile 1", "Profile-2"] {
            assert!(validate_browser_profile(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn launch_url_refuses_parameter_injection_and_launches_nothing() {
        let runner = FakeRunner::new();
        let bad_profile = LaunchTarget::browser_profile("work\" --headless", false);
        assert!(launch_url(&runner, "https://example.test", &bad_profile).is_err());
        // A raw quote/newline in the rendered URL is rejected before the
        // parser normalises it, and a quote-carrying app cannot be launched.
        for bad_url in [
            "https://example.test/?q=a\" --headless",
            "https://example.test/a\nb",
            "https://example.test/a\rb",
        ] {
            assert!(
                launch_url(&runner, bad_url, &LaunchTarget::SystemUrl).is_err(),
                "{bad_url:?} must be rejected"
            );
        }
        let bad_app = LaunchTarget::open_with("code.exe\" --headless");
        assert!(launch_url(&runner, "https://example.test", &bad_app).is_err());
        assert!(runner.calls().is_empty(), "{runner:#?}");
    }

    #[test]
    fn launch_url_hands_the_normalised_url_to_the_runner() {
        let runner = FakeRunner::new();
        launch_url(
            &runner,
            "  https://example.test/a b  ",
            &LaunchTarget::SystemUrl,
        )
        .unwrap();
        let calls = runner.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].file, "https://example.test/a%20b");
        // A drive path is opaque and passes through untrimmed metadata-free.
        let runner = FakeRunner::new();
        launch_url(&runner, r"C:\Docs\my file.txt", &LaunchTarget::SystemUrl).unwrap();
        assert_eq!(runner.calls()[0].file, r"C:\Docs\my file.txt");
    }

    #[test]
    fn quoting_escapes_embedded_quotes() {
        assert_eq!(quote_if_spaced("plain"), "plain");
        assert_eq!(quote_if_spaced("a b"), "\"a b\"");
        assert_eq!(quote_if_spaced("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_if_spaced("say \"hi\" now"), "\"say \\\"hi\\\" now\"");
    }

    #[test]
    fn fake_runner_records_without_any_side_effect() {
        let runner = FakeRunner::new();
        let outcome =
            launch_url(&runner, "https://example.test", &LaunchTarget::SystemUrl).unwrap();
        assert_eq!(
            runner.calls(),
            vec![LaunchCommand {
                // `url::Url` re-serializes the parsed form (trailing `/`).
                file: "https://example.test/".to_owned(),
                parameters: String::new()
            }]
        );
        // Outcome reflects the process dry-run flag (false in this test
        // process); the recorded calls are the test oracle either way.
        assert_eq!(
            outcome,
            if zug_platform::dry_run_enabled() {
                LaunchOutcome::DryRun
            } else {
                LaunchOutcome::Started
            }
        );
    }

    #[test]
    fn validation_accepts_urls_and_windows_paths_and_rejects_the_rest() {
        for valid in [
            "https://example.test/a?b=c",
            "http://localhost:8080/",
            "file:///C:/Docs/readme.txt",
            r"C:\Docs\readme.txt",
            r"\\server\share\file.txt",
        ] {
            assert!(validate_launch_target(valid).is_ok(), "{valid:?}");
        }
        for invalid in [
            "",
            "javascript:alert(1)",
            "ftp://example.test/file",
            "not a url",
            "relative/path",
            "with\0nul",
        ] {
            assert!(
                validate_launch_target(invalid).is_err(),
                "{invalid:?} must be rejected"
            );
        }
        // Rejection happens before the runner sees anything.
        let runner = FakeRunner::new();
        assert!(launch_url(&runner, "javascript:alert(1)", &LaunchTarget::SystemUrl).is_err());
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn platform_runner_records_the_exact_call_in_dry_run() {
        let _guard = PLATFORM_TEST_LOCK.lock().expect("platform lock poisoned");
        let prior_lab = zug_platform::lab_mode();
        let prior_env = std::env::var_os("ZUG_LAB").is_some();
        let captured = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&captured);
        zug_platform::register_dry_run_hook(move |entry| {
            if entry.detail.contains("https://example.test/ql") {
                sink.lock()
                    .expect("captured mutex poisoned")
                    .push(entry.clone());
            }
        });
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();

        let outcome = launch_url(
            &PlatformRunner,
            "https://example.test/ql",
            &LaunchTarget::SystemUrl,
        )
        .unwrap();
        assert_eq!(outcome, LaunchOutcome::DryRun);

        let entries = captured.lock().unwrap();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(
            entries[0],
            zug_platform::SideEffect::new(
                "ShellExecuteW",
                r#"hwnd=NULL operation=open file="https://example.test/ql" parameters="" directory=NULL show=SW_SHOWNORMAL"#
            )
        );
        drop(entries);
        zug_platform::clear_dry_run_hooks();
        zug_platform::log().clear();
        zug_platform::set_lab_mode(prior_lab && !prior_env);
    }
}
