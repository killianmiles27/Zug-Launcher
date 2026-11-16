//! WINT-14 - Script Commands (Raycast-compatible). Pure logic:
//! @raycast / @zug header parsing, modes, ANSI stripping and
//! dry-run run plans. The host spawns real processes from the
//! plan (tokio); this crate never spawns one itself.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zug_search::{ItemKind, SearchItem};

/// How a script's output is shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptMode {
    Silent,
    Compact,
    FullOutput,
    Inline { refresh_ms: u64 },
}

impl ScriptMode {
    /// Stable lowercase form.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::Compact => "compact",
            Self::FullOutput => "fullOutput",
            Self::Inline { .. } => "inline",
        }
    }

    /// Parses a header value.
    pub fn parse(text: &str) -> Result<Self, ScriptHeaderError> {
        match text.trim().to_ascii_lowercase().as_str() {
            "silent" => Ok(Self::Silent),
            "compact" => Ok(Self::Compact),
            "fulloutput" => Ok(Self::FullOutput),
            "inline" => Ok(Self::Inline { refresh_ms: 1000 }),
            other => Err(ScriptHeaderError::UnknownMode(other.to_owned())),
        }
    }

    /// The refresh interval for inline mode.
    pub fn refresh_ms(&self) -> Option<u64> {
        match self {
            Self::Inline { refresh_ms } => Some(*refresh_ms),
            _ => None,
        }
    }
}

/// One script argument declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptArgument {
    pub name: String,
    pub required: bool,
    pub index: u8,
}

/// One script's parsed headers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptMetadata {
    pub title: String,
    pub description: String,
    pub package_name: String,
    pub mode: ScriptMode,
    pub refresh_interval_ms: Option<u64>,
    pub arguments: Vec<ScriptArgument>,
    pub file_name: String,
}

/// Header parse failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptHeaderError {
    MissingTitle,
    UnknownMode(String),
    BadRefresh(String),
}

impl std::fmt::Display for ScriptHeaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingTitle => f.write_str("script is missing @raycast.title / @zug.title"),
            Self::UnknownMode(mode) => f.write_str(&format!("unknown script mode: {mode}")),
            Self::BadRefresh(value) => f.write_str(&format!("bad refresh interval: {value}")),
        }
    }
}

impl std::error::Error for ScriptHeaderError {}

/// Parses @raycast.* / @zug.* headers from script source.
/// Headers are comment lines (# or //) like `@raycast.title Title`.
/// Only the leading header block is scanned.
pub fn parse_script_headers(
    file_name: &str,
    source: &str,
) -> Result<ScriptMetadata, ScriptHeaderError> {
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut arguments: Vec<(u8, ScriptArgument)> = Vec::new();
    for raw_line in source.lines() {
        let line = raw_line.trim_start();
        if line.is_empty() || line.starts_with("#!") {
            continue;
        }
        let stripped = line
            .strip_prefix('#')
            .or_else(|| line.strip_prefix("//"))
            .map(str::trim_start)
            .unwrap_or(line);
        if !stripped.starts_with('@') {
            if !fields.is_empty() {
                break;
            }
            continue;
        }
        let content = stripped.trim_start_matches('@');
        let mut parts = content.splitn(2, |c: char| c.is_whitespace());
        let key = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let value = parts.next().unwrap_or("").trim().to_owned();
        let key = key
            .strip_prefix("raycast.")
            .or_else(|| key.strip_prefix("zug."))
            .unwrap_or(&key)
            .to_owned();
        if let Some(index) = key.strip_prefix("argument") {
            if let Ok(position) = index.parse::<u8>() {
                if (1..=10).contains(&position) {
                    arguments.push((
                        position,
                        ScriptArgument {
                            name: value.clone(),
                            required: true,
                            index: position,
                        },
                    ));
                    continue;
                }
            }
        }
        fields.insert(key, value);
    }
    let title = fields.get("title").cloned().unwrap_or_default();
    if title.trim().is_empty() {
        return Err(ScriptHeaderError::MissingTitle);
    }
    let mode = match fields.get("mode") {
        Some(raw) => ScriptMode::parse(raw)?,
        None => ScriptMode::FullOutput,
    };
    let refresh_interval_ms = match fields.get("refreshinterval") {
        Some(raw) => {
            let millis: u64 = raw
                .trim()
                .parse()
                .map_err(|_| ScriptHeaderError::BadRefresh(raw.clone()))?;
            if millis == 0 {
                return Err(ScriptHeaderError::BadRefresh(raw.clone()));
            }
            Some(millis)
        }
        None => None,
    };
    let mode = match (mode, refresh_interval_ms) {
        (ScriptMode::Inline { .. }, Some(millis)) => ScriptMode::Inline { refresh_ms: millis },
        (other, _) => other,
    };
    arguments.sort_by_key(|(index, _)| *index);
    Ok(ScriptMetadata {
        title: title.trim().to_owned(),
        description: fields.get("description").cloned().unwrap_or_default(),
        package_name: fields.get("packagename").cloned().unwrap_or_default(),
        mode,
        refresh_interval_ms,
        arguments: arguments.into_iter().map(|(_, arg)| arg).collect(),
        file_name: file_name.to_owned(),
    })
}

/// Strips ANSI escape sequences from script output.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next.is_ascii_alphabetic() || next == '~' {
                            break;
                        }
                    }
                    continue;
                }
                Some(']') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\u{7}' {
                            break;
                        }
                    }
                    continue;
                }
                _ => continue,
            }
        }
        out.push(c);
    }
    out
}

/// The interpreter that runs a script file (by extension).
pub fn interpreter_for(file_name: &str) -> Option<String> {
    match file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "ps1" | "powershell" => Some("powershell".to_owned()),
        "py" | "python" => Some("python".to_owned()),
        "js" | "mjs" | "cjs" | "ts" | "node" => Some("node".to_owned()),
        "sh" | "bash" => Some("bash".to_owned()),
        "cs" | "csharp" => Some("dotnet".to_owned()),
        "cmd" | "bat" => Some("cmd".to_owned()),
        _ => None,
    }
}

/// One executable plan: interpreter + argv + sandbox + timeout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPlan {
    pub program: String,
    pub args: Vec<String>,
    pub sandbox_dir: PathBuf,
    pub timeout: Duration,
}

/// Builds the run plan for one script invocation (pure data).
pub fn run_script_plan(
    metadata: &ScriptMetadata,
    script_path: &str,
    user_args: &[String],
    timeout: Duration,
    sandbox_dir: PathBuf,
) -> RunPlan {
    let program = interpreter_for(&metadata.file_name).unwrap_or_else(|| script_path.to_owned());
    let mut args = if program == script_path {
        Vec::new()
    } else {
        vec![script_path.to_owned()]
    };
    args.extend(user_args.iter().cloned());
    RunPlan {
        program,
        args,
        sandbox_dir,
        timeout,
    }
}

/// Dry-run execution of one plan: records the spawn intent through
/// the dry-run log and returns Ok without spawning. Real runs are
/// performed by the host from the plan (tokio + Job Object).
pub fn run_script(plan: &RunPlan) -> Result<String, String> {
    let _recorded = zug_platform::skip_if_dry_run(
        "CreateProcessW",
        format!(
            "program={:?} args={:?} cwd={:?} timeout_ms={}",
            plan.program,
            plan.args,
            plan.sandbox_dir,
            plan.timeout.as_millis()
        ),
    );
    Ok(String::new())
}

/// Timeout policy for one script child (the host enforces it with
/// a Win32 Job Object + wall-clock timeout around the spawn).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobTimeout {
    pub timeout: Duration,
    pub kill_on_close: bool,
}

impl JobTimeout {
    /// A 30-second default bound.
    pub fn default_timeout() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            kill_on_close: true,
        }
    }

    /// Creates the policy (dry-run records the job intent).
    pub fn create(timeout: Duration) -> Self {
        let _ = zug_platform::skip_if_dry_run(
            "CreateJobObjectW",
            format!("timeout_ms={} killOnJobClose=true", timeout.as_millis()),
        );
        Self {
            timeout,
            kill_on_close: true,
        }
    }
}

/// Every script as a searchable row (Command kind).
pub fn search_items_for(scripts: &[ScriptMetadata]) -> Vec<SearchItem> {
    scripts
        .iter()
        .map(|script| {
            let mut keywords = vec![
                "script".to_owned(),
                script.mode.as_str().to_ascii_lowercase(),
            ];
            if !script.package_name.is_empty() {
                keywords.push(script.package_name.clone());
            }
            for arg in &script.arguments {
                keywords.push(arg.name.clone());
            }
            if !script.description.is_empty() {
                keywords.push(script.description.to_ascii_lowercase());
            }
            SearchItem::new(
                format!("script:{}", script.file_name),
                script.title.clone(),
                ItemKind::Command,
            )
            .subtitle(script.mode.as_str())
            .keywords(keywords)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAYCAST_SCRIPT: &str = "// @raycast.title Toggle Dark Mode\n// @raycast.mode silent\n// @raycast.packageName zug\n// @raycast.argument1 \"target\"\n// @raycast.refreshInterval 30\nimport Foundation\n";
    const ZUG_SCRIPT: &str =
        "# @zug.title Say Hello\n# @zug.description Prints a greeting\n# @zug.mode inline\n# @zug.refreshInterval 5000\nWrite-Output \"hello\"\n";

    #[test]
    fn headers_parse_raycast_and_zug_prefixes() {
        let script =
            parse_script_headers("toggle-dark-mode.swift", RAYCAST_SCRIPT).expect("raycast parses");
        assert_eq!(script.title, "Toggle Dark Mode");
        assert_eq!(script.mode, ScriptMode::Silent);
        assert_eq!(script.package_name, "zug");
        assert_eq!(script.refresh_interval_ms, Some(30));
        assert_eq!(script.arguments.len(), 1);
        let zug = parse_script_headers("hello.ps1", ZUG_SCRIPT).expect("zug parses");
        assert_eq!(zug.title, "Say Hello");
        assert_eq!(zug.refresh_interval_ms, Some(5000));
        assert_eq!(zug.mode.refresh_ms(), Some(5000));
        assert!(parse_script_headers("x.ps1", "# @zug.mode silent\n").is_err());
        assert!(parse_script_headers("x.ps1", "# @zug.title X\n# @zug.mode bogus\n").is_err());
        assert!(
            parse_script_headers("x.ps1", "# @zug.title X\n# @zug.refreshInterval abc\n").is_err()
        );
        assert_eq!(ScriptMode::Silent.as_str(), "silent");
    }

    #[test]
    fn ansi_stripping_removes_colors_and_cursors() {
        let colored =
            "\u{1b}[31mred\u{1b}[0m plain\u{1b}[1K\u{1b}]8;;https://example.com\u{7} link";
        let stripped = strip_ansi(colored);
        assert!(stripped.contains("red plain"));
        assert!(stripped.contains("link"));
        assert!(!stripped.contains('\u{1b}'), "{stripped:?}");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn run_plans_and_dry_run_execution_are_deterministic() {
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        assert_eq!(interpreter_for("hello.ps1").as_deref(), Some("powershell"));
        assert_eq!(interpreter_for("app.py").as_deref(), Some("python"));
        assert!(interpreter_for("tool.exe").is_none());
        let metadata = parse_script_headers("hello.ps1", ZUG_SCRIPT).expect("parses");
        let plan = run_script_plan(
            &metadata,
            r"C:\Scripts\hello.ps1",
            &["arg1".to_owned()],
            Duration::from_secs(5),
            PathBuf::from(r"C:\Temp\zug-sandbox"),
        );
        assert_eq!(plan.program, "powershell");
        assert_eq!(plan.args, [r"C:\Scripts\hello.ps1", "arg1"]);
        assert_eq!(plan.timeout, Duration::from_secs(5));
        let output = run_script(&plan).expect("dry-run run");
        assert_eq!(output, "");
        let job = JobTimeout::create(Duration::from_secs(5));
        assert_eq!(job.timeout, Duration::from_secs(5));
        assert!(job.kill_on_close);
        assert_eq!(
            JobTimeout::default_timeout().timeout,
            Duration::from_secs(30)
        );
        let entries = zug_platform::log().entries();
        let apis: Vec<&str> = entries.iter().map(|e| e.api.as_str()).collect();
        assert!(apis.contains(&"CreateProcessW"), "{entries:?}");
        assert!(apis.contains(&"CreateJobObjectW"), "{entries:?}");
        let items = search_items_for(&[metadata]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, ItemKind::Command);
        assert_eq!(items[0].title, "Say Hello");
        assert_eq!(items[0].subtitle, "inline");
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }
}
