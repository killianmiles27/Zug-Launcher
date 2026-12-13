//! WINT-02 — Run (Win+R replacement).
//!
//! * [`parse_run_mru`] — the RunMRU value list (`MRUList` + numbered
//!   values) in the order Windows shows it (most recent first).
//! * [`expand_env_vars`] — `%VAR%` expansion against an injectable
//!   environment map, so [`expansion_preview`] is a pure function the
//!   UI can show before execution.
//! * [`autocomplete`] — history + catalog prefix suggestions.
//! * [`execute`] / [`execute_as_admin`] — dry-run-gated `ShellExecuteExW`
//!   launches (`runas` verb for elevation). Every side effect goes
//!   through [`zug_platform::skip_if_dry_run`] and real executions are
//!   also recorded in [`zug_platform::applied`].
//! * [`delete_history_entry`] / [`clear_history`] — remove RunMRU rows
//!   (dry-run gated; only the RunMRU key is touched, per the HKCU rule).
//! * [`CustomRunCommand`] — user-defined Run Commands with an optional
//!   shell and admin flag, with JSON round-trip for config storage.

/// Test-only lock serializing lab-mode toggles in this crate (lab mode
/// is process-wide; see `zug-platform`'s own `LAB_SWITCH`).
#[cfg(test)]
pub(crate) static RUN_SWITCH: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Registry key for the Windows RunMRU list.
pub const RUN_MRU_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\RunMRU";

/// A single Run MRU row (most-recent-first order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunHistory {
    /// MRU entries, most recent first.
    pub entries: Vec<String>,
}

impl RunHistory {
    /// Parses `MRUList` + numbered values as written by Windows.
    ///
    /// `list` is the `MRUList` value (`"a\x00b\x00\x00"`) and `values`
    /// maps each numeric name (`"1"`, `"2"`, …) to its command string.
    /// Missing slots are skipped; the list order is the display order.
    pub fn from_mru_parts(list: &str, values: &[(String, String)]) -> Self {
        let mut entries: Vec<String> = Vec::new();
        for token in list.split('\0') {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            // Windows stores value names ("1", "2", …); some dumps carry
            // the command strings directly, so match either.
            if let Some((_, value)) = values.iter().find(|(name, _)| name == token) {
                entries.push(value.clone());
            } else if values.iter().any(|(_, value)| value == token) {
                entries.push(token.to_owned());
            }
        }
        Self { entries }
    }

    /// Parses the numbers found in a registry dump (`1`, `2`, …),
    /// in numeric order.
    pub fn from_numbered_values(mut values: Vec<(String, String)>) -> Self {
        values.sort_by_key(|(name, _)| name.parse::<u32>().unwrap_or(u32::MAX));
        let entries = values
            .into_iter()
            .map(|(_, value)| value)
            .filter(|value| !value.is_empty())
            .collect();
        Self { entries }
    }

    /// Removes one entry (case-insensitive whole-string match). Returns
    /// whether something was removed.
    pub fn delete(&mut self, command: &str) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|entry| !entry.eq_ignore_ascii_case(command.trim()));
        self.entries.len() != before
    }
}

/// Parses the RunMRU list into most-recent-first entries.
pub fn parse_run_mru(list: &str, values: &[(String, String)]) -> Vec<String> {
    RunHistory::from_mru_parts(list, values).entries
}

/// Reads the live RunMRU history from HKCU.
///
/// Reading the registry is a pure query; nothing is mutated. On
/// non-Windows hosts this returns an empty history.
pub fn read_run_mru() -> Vec<String> {
    #[cfg(windows)]
    {
        read_run_mru_windows()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn read_run_mru_windows() -> Vec<String> {
    use windows::{
        core::PCWSTR,
        Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ,
            REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
        },
    };
    let key_wide: Vec<u16> = RUN_MRU_KEY.encode_utf16().chain(Some(0)).collect();
    let mut key = windows::Win32::System::Registry::HKEY::default();
    // SAFETY: key_wide is terminated and key points at valid output storage.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_wide.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if opened.is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 1..=64u32 {
        let name = i.to_string();
        let name_wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let mut buf = vec![0u8; 8192];
        let mut bytes = buf.len() as u32;
        let mut value_type = REG_VALUE_TYPE(0);
        // SAFETY: buf is sized for the data; bytes/value_type are valid pointers.
        let result = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name_wide.as_ptr()),
                None,
                Some(&mut value_type as *mut REG_VALUE_TYPE),
                Some(buf.as_mut_ptr()),
                Some(&mut bytes as *mut u32),
            )
        };
        if result.is_err() || (value_type != REG_SZ && value_type != REG_EXPAND_SZ) {
            break;
        }
        let units = (bytes / 2) as usize;
        let decoded = &buf[..units.saturating_mul(2).min(buf.len())];
        let units16: Vec<u16> = decoded
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let text = String::from_utf16_lossy(&units16);
        let text = text.trim_matches('\0').to_owned();
        if text.is_empty() {
            break;
        }
        out.push(text);
    }
    // SAFETY: key was opened by RegOpenKeyExW and is closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    out
}

/// Expands `%VAR%` references against `env` (case-insensitive names).
/// Unknown variables are left verbatim, so the preview shows exactly
/// what Windows would expand and what it would not.
pub fn expand_env_vars(input: &str, env: &[(String, String)]) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let Some(open) = rest.find('%') else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('%') else {
            out.push_str(&rest[open..]);
            break;
        };
        let name = &after[..close];
        match env.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
            Some((_, value)) => out.push_str(value),
            None => {
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
        }
        rest = &after[close + 1..];
    }
    out
}

/// The expansion preview shown before execution: the command after
/// environment-variable expansion, using the live process environment.
pub fn expansion_preview(command: &str) -> String {
    let env: Vec<(String, String)> = std::env::vars().collect();
    expand_env_vars(command, &env)
}

/// Prefix autocomplete over RunMRU history + candidate paths.
pub fn autocomplete(prefix: &str, history: &[String], candidates: &[String]) -> Vec<String> {
    let needle = prefix.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for source in [history, candidates] {
        for entry in source {
            if entry.to_ascii_lowercase().starts_with(&needle)
                && !out.iter().any(|e| e.eq_ignore_ascii_case(entry))
            {
                out.push(entry.clone());
            }
        }
    }
    // Shortest first: `notepad.exe` beats `notepad++.exe` for `note`.
    out.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    out
}

/// A user-defined Run Command (custom Run Commands with shell).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CustomRunCommand {
    /// Display name (`Disk Cleanup`).
    pub name: String,
    /// Command to run (`cleanmgr.exe` or a shell URI).
    pub command: String,
    /// Optional shell that wraps the command (`cmd.exe`, `powershell`).
    pub shell: Option<String>,
    /// Run elevated (UAC prompt on real runs).
    pub requires_admin: bool,
}

impl CustomRunCommand {
    /// The full command line, with the shell wrapper if any.
    pub fn full_command(&self) -> String {
        match &self.shell {
            Some(shell) => format!("{shell} {}", self.command),
            None => self.command.clone(),
        }
    }
}

/// The result of a pre-flight check before executing a Run command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunPreflight {
    /// Ready to execute (carries the expanded command).
    Ready { expanded: String },
    /// The command is blank.
    Empty,
    /// The command contains a NUL (rejected before any Win32 call).
    ContainsNul,
}

/// Pre-flight validation + expansion preview.
pub fn preflight(command: &str, env: &[(String, String)]) -> RunPreflight {
    if command.trim().is_empty() {
        return RunPreflight::Empty;
    }
    if command.contains('\0') {
        return RunPreflight::ContainsNul;
    }
    RunPreflight::Ready {
        expanded: expand_env_vars(command.trim(), env),
    }
}

/// Executes `command` through the shell (dry-run gated).
pub fn execute(command: &str) -> std::io::Result<()> {
    execute_inner(command, false)
}

/// Executes `command` elevated (dry-run gated; `runas` verb).
pub fn execute_as_admin(command: &str) -> std::io::Result<()> {
    execute_inner(command, true)
}

fn execute_inner(command: &str, admin: bool) -> std::io::Result<()> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty run command",
        ));
    }
    if trimmed.contains('\0') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "NUL in run command",
        ));
    }
    // Expand %VAR% before the shell sees it, exactly like Win+R does.
    let expanded = expansion_preview(trimmed);
    let (file, parameters) = split_command_line(&expanded);
    let detail = format!(
        "file={file:?} parameters={parameters:?} verb={}",
        if admin { "runas" } else { "open" }
    );
    if zug_platform::skip_if_dry_run("ShellExecuteExW", detail) {
        return Ok(());
    }
    shell_execute(&file, &parameters, admin)
}

/// Splits an expanded Run command line into the executable (or document /
/// URI) and its argument tail. The tail becomes `ShellExecuteW`'s
/// `lpParameters`, so `notepad file.txt`, `cmd /c dir` and
/// `"C:\Program Files\App\app.exe" --flag` launch what the user typed
/// instead of dropping everything after the first token.
///
/// A quoted first token ends at the closing quote (`""` inside it is one
/// literal quote, per the Windows command line). An unquoted path with
/// spaces is still recovered: the longest prefix that exists on disk wins,
/// and when nothing exists the first token is used.
pub fn split_command_line(line: &str) -> (String, String) {
    split_command_line_with(line, |candidate| std::path::Path::new(candidate).exists())
}

/// Testable core of [`split_command_line`]: `exists` decides whether a
/// candidate prefix is a real path (injected so tests need no files).
fn split_command_line_with(line: &str, exists: impl Fn(&str) -> bool) -> (String, String) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    // The whole line may be one path with spaces and no arguments.
    if exists(trimmed) {
        return (trimmed.to_owned(), String::new());
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut file = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((index, ch)) = chars.next() {
            if ch != '"' {
                file.push(ch);
                continue;
            }
            if let Some((_, '"')) = chars.peek() {
                // `""` inside a quoted path is one literal quote.
                chars.next();
                file.push('"');
                continue;
            }
            let tail = rest[index + 1..].trim();
            return (file, tail.to_owned());
        }
        // Unterminated quote: keep the text rather than drop it.
        return (file, String::new());
    }
    // Unquoted: prefer the longest whitespace boundary that names a real
    // file (`C:\Program Files\App\app.exe -x`), else the first token.
    let boundaries: Vec<usize> = trimmed
        .char_indices()
        .filter(|(_, ch)| ch.is_whitespace())
        .map(|(index, _)| index)
        .collect();
    for &boundary in boundaries.iter().rev() {
        let candidate = &trimmed[..boundary];
        if exists(candidate) {
            return (candidate.to_owned(), trimmed[boundary..].trim().to_owned());
        }
    }
    match boundaries.first() {
        Some(&boundary) => (
            trimmed[..boundary].to_owned(),
            trimmed[boundary..].trim().to_owned(),
        ),
        None => (trimmed.to_owned(), String::new()),
    }
}

#[cfg(windows)]
fn shell_execute(file: &str, parameters: &str, admin: bool) -> std::io::Result<()> {
    use windows::{
        core::PCWSTR,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };
    let file_wide: Vec<u16> = file.encode_utf16().chain(Some(0)).collect();
    let params_wide: Vec<u16> = parameters.encode_utf16().chain(Some(0)).collect();
    let verb = if admin {
        windows::core::w!("runas")
    } else {
        windows::core::w!("open")
    };
    // SAFETY: both buffers are terminated; verb is a static literal.
    let result = unsafe {
        ShellExecuteW(
            None,
            verb,
            PCWSTR(file_wide.as_ptr()),
            if parameters.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(params_wide.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result.0 as isize) <= 32 {
        return Err(std::io::Error::other(format!(
            "ShellExecuteW failed: {}",
            result.0 as isize
        )));
    }
    zug_platform::applied().record(
        "ShellExecuteExW",
        format!(
            "file={file:?} parameters={parameters:?} verb={}",
            if admin { "runas" } else { "open" }
        ),
    );
    Ok(())
}

#[cfg(not(windows))]
fn shell_execute(_file: &str, _parameters: &str, _admin: bool) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// Deletes one entry from the RunMRU history (dry-run gated).
pub fn delete_history_entry(command: &str) -> std::io::Result<bool> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    if zug_platform::skip_if_dry_run(
        "RegDeleteValueW",
        format!("hKey=HKEY_CURRENT_USER subKey={RUN_MRU_KEY:?} valueName={trimmed:?}"),
    ) {
        return Ok(true);
    }
    delete_history_entry_real(trimmed)
}

#[cfg(windows)]
fn delete_history_entry_real(command: &str) -> std::io::Result<bool> {
    use windows::{
        core::PCWSTR,
        Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY_CURRENT_USER, KEY_SET_VALUE,
        },
    };
    let key_wide: Vec<u16> = RUN_MRU_KEY.encode_utf16().chain(Some(0)).collect();
    let mut key = windows::Win32::System::Registry::HKEY::default();
    // SAFETY: key_wide is terminated and key points at valid output storage.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_wide.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut key,
        )
    }
    .is_err()
    {
        return Ok(false);
    }
    let name_wide: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
    // SAFETY: key is open; name_wide is terminated.
    let result = unsafe { RegDeleteValueW(key, PCWSTR(name_wide.as_ptr())) };
    // SAFETY: key was opened above and is closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    zug_platform::applied().record(
        "RegDeleteValueW",
        format!("valueName={command:?} deleted={}", result.is_ok()),
    );
    Ok(result.is_ok())
}

#[cfg(not(windows))]
fn delete_history_entry_real(_command: &str) -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

/// Clears the whole RunMRU history (dry-run gated).
pub fn clear_history() -> std::io::Result<()> {
    if zug_platform::skip_if_dry_run(
        "RegDeleteTreeW",
        format!("hKey=HKEY_CURRENT_USER subKey={RUN_MRU_KEY:?}"),
    ) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows::{
            core::PCWSTR,
            Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER},
        };
        let key_wide: Vec<u16> = RUN_MRU_KEY.encode_utf16().chain(Some(0)).collect();
        // SAFETY: key_wide is terminated.
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key_wide.as_ptr()))
                .ok()
                .map_err(std::io::Error::other)?;
        }
        zug_platform::applied().record("RegDeleteTreeW", format!("subKey={RUN_MRU_KEY:?}"));
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Windows only",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Vec<(String, String)> {
        vec![
            (
                "APPDATA".to_owned(),
                r"C:\Users\dev\AppData\Roaming".to_owned(),
            ),
            ("USERPROFILE".to_owned(), r"C:\Users\dev".to_owned()),
        ]
    }

    #[test]
    fn mru_parses_in_display_order() {
        let list = "1\x002\x00\x00";
        let values = vec![
            ("1".to_owned(), "notepad.exe".to_owned()),
            ("2".to_owned(), "cleanmgr.exe".to_owned()),
        ];
        // Some dumps carry the command strings directly in MRUList.
        assert_eq!(
            parse_run_mru("notepad.exe\0cleanmgr.exe\0\0", &values),
            ["notepad.exe", "cleanmgr.exe"]
        );
        assert_eq!(
            parse_run_mru(list, &values),
            ["notepad.exe", "cleanmgr.exe"]
        );
        let history = RunHistory::from_numbered_values(values);
        assert_eq!(history.entries, ["notepad.exe", "cleanmgr.exe"]);
    }

    #[test]
    fn delete_removes_exact_entry_case_insensitively() {
        let mut history = RunHistory {
            entries: vec!["notepad.exe".to_owned(), "cleanmgr.exe".to_owned()],
        };
        assert!(history.delete("NOTEPAD.EXE"));
        assert!(!history.delete("missing.exe"));
        assert_eq!(history.entries, ["cleanmgr.exe"]);
    }

    #[test]
    fn env_expansion_preview_matches_windows() {
        let env = env();
        assert_eq!(
            expand_env_vars(r"%APPDATA%\App", &env),
            r"C:\Users\dev\AppData\Roaming\App"
        );
        assert_eq!(
            expand_env_vars(r"%appdata%", &env),
            r"C:\Users\dev\AppData\Roaming"
        );
        assert_eq!(expand_env_vars(r"%UNKNOWN%\App", &env), r"%UNKNOWN%\App");
        assert_eq!(expand_env_vars("notepad.exe", &env), "notepad.exe");
        assert!(matches!(preflight("   ", &env), RunPreflight::Empty));
        assert!(matches!(
            preflight("bad\0cmd", &env),
            RunPreflight::ContainsNul
        ));
        match preflight("%USERPROFILE%\\notepad.exe", &env) {
            RunPreflight::Ready { expanded } => {
                assert_eq!(expanded, r"C:\Users\dev\notepad.exe")
            }
            other => panic!("expected Ready, got {other:?}"),
        }
    }

    #[test]
    fn autocomplete_is_prefix_ranked_and_deduped() {
        let history = vec!["notepad.exe".to_owned(), "notepad++.exe".to_owned()];
        let candidates = vec![r"C:\Windows\notepad.exe".to_owned()];
        assert_eq!(
            autocomplete("note", &history, &candidates),
            ["notepad.exe", "notepad++.exe"]
        );
        assert!(autocomplete("", &history, &candidates).is_empty());
        assert_eq!(
            autocomplete("   ", &history, &candidates),
            Vec::<String>::new()
        );
    }

    #[test]
    fn custom_commands_round_trip_through_json() {
        let command = CustomRunCommand {
            name: "Disk Cleanup".to_owned(),
            command: "cleanmgr.exe".to_owned(),
            shell: Some("cmd.exe".to_owned()),
            requires_admin: false,
        };
        assert_eq!(command.full_command(), "cmd.exe cleanmgr.exe");
        let json = serde_json::to_string(&command).expect("serialize");
        let back: CustomRunCommand = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, command);
    }

    #[test]
    fn run_command_lines_split_into_file_and_argument_tail() {
        // No arguments at all.
        assert_eq!(
            split_command_line("calc.exe"),
            ("calc.exe".to_owned(), String::new())
        );
        // Arguments survive (`notepad file.txt` used to launch bare notepad).
        assert_eq!(
            split_command_line("notepad.exe  C:\\notes.txt"),
            ("notepad.exe".to_owned(), "C:\\notes.txt".to_owned())
        );
        assert_eq!(
            split_command_line("cmd /c dir /b"),
            ("cmd".to_owned(), "/c dir /b".to_owned())
        );
        assert_eq!(split_command_line("   "), (String::new(), String::new()));
        // A quoted first token keeps its spaces and loses the quotes.
        assert_eq!(
            split_command_line(r#""C:\Program Files\App\app.exe" --flag "x y""#),
            (
                r"C:\Program Files\App\app.exe".to_owned(),
                r#"--flag "x y""#.to_owned()
            )
        );
        // `""` inside the quoted token is one literal quote.
        assert_eq!(
            split_command_line(r#""C:\a""b\app.exe" tail"#),
            (r#"C:\a"b\app.exe"#.to_owned(), "tail".to_owned())
        );
        // Unterminated quote: keep everything rather than drop the tail.
        assert_eq!(
            split_command_line(r#""C:\Program Files\app.exe"#),
            (r"C:\Program Files\app.exe".to_owned(), String::new())
        );
    }

    #[test]
    fn unquoted_paths_with_spaces_split_on_the_longest_real_prefix() {
        let real = r"C:\Program Files\App\app.exe";
        let exists = |candidate: &str| candidate == real;
        // The whole line is one real path: no arguments.
        assert_eq!(
            split_command_line_with(real, exists),
            (real.to_owned(), String::new())
        );
        // Path plus arguments: the longest existing prefix wins.
        let with_args = format!("{real} --flag value");
        assert_eq!(
            split_command_line_with(&with_args, exists),
            (real.to_owned(), "--flag value".to_owned())
        );
        // Nothing exists on disk: fall back to the first token.
        assert_eq!(
            split_command_line_with("missing app.exe -x", |_| false),
            ("missing".to_owned(), "app.exe -x".to_owned())
        );
    }

    #[test]
    fn execute_and_admin_record_dry_run_shell_calls_with_expansion() {
        let _guard = RUN_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        execute("%USERPROFILE%\\notepad.exe").expect("dry-run execute");
        execute_as_admin("cleanmgr.exe").expect("dry-run admin execute");
        execute("notepad.exe %USERPROFILE%\\a.txt").expect("dry-run execute with args");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert_eq!(entries[0].api, "ShellExecuteExW");
        assert!(entries[0].detail.contains("verb=open"), "{:?}", entries[0]);
        assert!(entries[1].detail.contains("verb=runas"), "{:?}", entries[1]);
        assert!(
            entries[1].detail.contains("cleanmgr.exe"),
            "{:?}",
            entries[1]
        );
        // Arguments are kept in the recorded intent: `notepad a.txt`
        // used to lose everything after the file.
        assert!(
            entries[2].detail.contains("file=\"notepad.exe\""),
            "{:?}",
            entries[2].detail
        );
        assert!(
            entries[2].detail.contains("parameters=\"") && entries[2].detail.contains("a.txt"),
            "{:?}",
            entries[2].detail
        );
        assert!(execute("   ").is_err());
        assert!(execute("bad\0cmd").is_err());
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }

    #[test]
    fn delete_and_clear_record_dry_run_registry_calls() {
        let _guard = RUN_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        zug_platform::log().clear();
        zug_platform::set_lab_mode(true);
        assert!(delete_history_entry("notepad.exe").expect("dry-run delete"));
        assert!(!delete_history_entry("   ").expect("blank stays false"));
        clear_history().expect("dry-run clear");
        let entries = zug_platform::log().entries();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].api, "RegDeleteValueW");
        assert_eq!(entries[1].api, "RegDeleteTreeW");
        zug_platform::set_lab_mode(false);
        zug_platform::log().clear();
    }
}
