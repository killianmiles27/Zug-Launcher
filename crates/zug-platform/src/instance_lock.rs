//! CORE-16 — single instance + `zug://` protocol handler.
//!
//! Three layers, deliberately separable like [`crate::hotkey`]:
//!
//! 1. **Pure naming / framing** (`[`mutex_name`]`, [`protocol_registry_subkey`],
//!    [`encode_forwarded_args`] / [`decode_forwarded_args`]): no Win32, no
//!    threads. Every OS-visible name embeds a lab suffix in lab mode, so a
//!    lab instance can never take the production mutex, pipe or registry key.
//! 2. **Single-instance guard** (`[`try_acquire_instance`] → [`InstanceLock`]):
//!    `CreateMutexW` on a `Local\ZugLauncher[-<lab>]` mutex. It is a *real*
//!    call even in lab mode (lab-isolated name, like `WS_EX_NOACTIVATE`): it is
//!    the guarantee second launches forward instead of opening a second
//!    window, so it is recorded through [`crate::applied`] rather than
//!    suppressed through the dry-run log. The guard is non-`Clone` and closes
//!    the handle on drop.
//! 3. **Second-instance forwarding + protocol registration**
//!    ([`forward_to_primary_named`], [`serve_forward_once`],
//!    [`register_protocol_handler`]): a second `zug.exe` encodes its argv as
//!    one framed message and `CallNamedPipeW`s it to the primary instance's
//!    `\\.\pipe\zug-instance[-<lab>]` pipe; no server means the caller *is* the
//!    primary. Protocol registration writes `HKCU\Software\Classes\zug` and is
//!    strictly dry-run in lab mode, where the dry-run detail names the
//!    `Software\ZugLab\Classes\zug` key instead (AGENTS.md §2.3/§2.4).
//!
//! No new crates: everything is `windows`-rs (`Win32_System_Threading`,
//! `Win32_System_Registry`, `Win32_System_Pipes`, `Win32_Storage_FileSystem`),
//! already in `Cargo.lock` via `zug-lab`.

use std::fmt;
use std::time::Duration;

// ── Naming ────────────────────────────────────────────────────────────────

/// URL scheme handled by the protocol registration below.
pub const PROTOCOL_SCHEME: &str = "zug";

/// Registry subkey for the protocol handler in a production run.
pub const PRODUCTION_REGISTRY_SUBKEY: &str = r"Software\Classes\zug";
/// Registry subkey for the protocol handler in a lab run (dry-run only;
/// `write_registry_hkcu` enforces the `Software\ZugLab` prefix).
pub const LAB_REGISTRY_SUBKEY: &str = r"Software\ZugLab\Classes\zug";

/// Default value under the protocol key (`(Default)` = friendly name).
pub const PROTOCOL_FRIENDLY_NAME: &str = "URL:Zug Launcher Protocol";
/// Extra value marking the key as a URL-protocol handler.
pub const PROTOCOL_VALUE_NAME: &str = "URL Protocol";
/// Suffix of the `shell\open\command` key holding the launch command line.
pub const COMMAND_SUBKEY_SUFFIX: &str = r"\shell\open\command";

/// Message header for forwarded argv (first line of every pipe message).
pub const FORWARD_HEADER: &str = "ZUG1";
/// Refusal of args that would corrupt the line-based framing.
pub const MAX_FORWARD_BYTES: usize = 64 * 1024;
/// Cap on forwarded argument count.
pub const MAX_FORWARDED_ARGS: usize = 1024;

/// Mutex name for the production instance.
pub const PRODUCTION_MUTEX_NAME: &str = r"Local\ZugLauncher";
/// Pipe name for the production instance.
pub const PRODUCTION_PIPE_NAME: &str = r"\\.\pipe\zug-instance";

/// How long one `CallNamedPipeW` attempt may block before the retry loop takes
/// over. Win32 treats `nTimeOut = 0` as *infinite*, so a pipe holder that
/// never reads (a squatter, or a primary that died between `CreateNamedPipeW`
/// and `ReadFile`) used to hang the second launch forever.
pub const FORWARD_CALL_TIMEOUT_MS: u32 = 250;
/// How many times [`forward_to_primary_named`] retries a busy/absent pipe.
pub const FORWARD_ATTEMPTS: u32 = 20;

/// Sanitizes a lab instance name into a name suffix (`Core_16` → `core-16`),
/// capped at 48 chars so mutex/pipe names stay well under Win32 limits.
/// The empty string means "production names" (no suffix).
pub fn sanitize_suffix(raw: &str) -> String {
    let lowered = raw.to_ascii_lowercase();
    let mut out = String::new();
    for ch in lowered.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' {
            out.push(ch);
        } else if ch == '_' || ch == '.' {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    while out.starts_with('-') {
        out.remove(0);
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Pure form of the lab suffix: `lab` + name → suffix, otherwise empty.
pub fn suffix_for(lab: bool, lab_name: Option<&str>) -> String {
    if lab {
        lab_name.map(sanitize_suffix).unwrap_or_default()
    } else {
        String::new()
    }
}

/// The lab name suffix for this process (`ZUG_LAB` / `--lab`), or empty for a
/// production run. Shared by [`mutex_name`] and [`pipe_name`].
pub fn lab_suffix() -> String {
    if !crate::lab_mode() {
        return String::new();
    }
    let name = std::env::var(crate::LAB_ENV)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "lab".to_owned());
    sanitize_suffix(&name)
}

/// Pure mutex name for a lab flag + lab name (test surface).
pub fn mutex_name_for(lab: bool, lab_name: Option<&str>) -> String {
    let suffix = suffix_for(lab, lab_name);
    if suffix.is_empty() {
        PRODUCTION_MUTEX_NAME.to_owned()
    } else {
        format!("{PRODUCTION_MUTEX_NAME}-{suffix}")
    }
}

/// Mutex name guarding this process's instance (lab-isolated in lab mode).
pub fn mutex_name() -> String {
    let suffix = lab_suffix();
    if suffix.is_empty() {
        PRODUCTION_MUTEX_NAME.to_owned()
    } else {
        format!("{PRODUCTION_MUTEX_NAME}-{suffix}")
    }
}

/// Pure pipe name for a lab flag + lab name (test surface).
pub fn pipe_name_for(lab: bool, lab_name: Option<&str>) -> String {
    let suffix = suffix_for(lab, lab_name);
    if suffix.is_empty() {
        PRODUCTION_PIPE_NAME.to_owned()
    } else {
        format!("{PRODUCTION_PIPE_NAME}-{suffix}")
    }
}

/// Forwarding pipe name for this process's instance (lab-isolated in lab mode).
pub fn pipe_name() -> String {
    let suffix = lab_suffix();
    if suffix.is_empty() {
        PRODUCTION_PIPE_NAME.to_owned()
    } else {
        format!("{PRODUCTION_PIPE_NAME}-{suffix}")
    }
}

/// Registry subkey for the `zug://` handler, lab-aware. In lab mode the
/// `Software\ZugLab` key is named (and written only via the dry-run path).
pub fn protocol_registry_subkey() -> &'static str {
    if crate::lab_mode() {
        LAB_REGISTRY_SUBKEY
    } else {
        PRODUCTION_REGISTRY_SUBKEY
    }
}

/// Pure form of [`protocol_registry_subkey`] for a lab flag.
pub fn protocol_registry_subkey_for(lab: bool) -> &'static str {
    if lab {
        LAB_REGISTRY_SUBKEY
    } else {
        PRODUCTION_REGISTRY_SUBKEY
    }
}

// ── Single-instance guard ─────────────────────────────────────────────────

/// `ERROR_ALREADY_EXISTS` from `CreateMutexW` (mirrors
/// `windows::Win32::Foundation::ERROR_ALREADY_EXISTS`, kept for the
/// non-Windows build).
pub const ERROR_ALREADY_EXISTS: u32 = 183;

/// Why acquiring the instance lock failed.
#[derive(Debug)]
pub enum InstanceError {
    /// Another instance already owns the mutex; the caller should forward its
    /// arguments to that instance (see [`forward_to_primary_named`]) and exit.
    AlreadyRunning { name: String },
    /// `CreateMutexW` failed (or the platform cannot provide a mutex).
    System(std::io::Error),
}

impl fmt::Display for InstanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning { name } => {
                write!(f, "another Zug instance is already running (mutex {name})")
            }
            Self::System(err) => write!(f, "cannot acquire instance lock: {err}"),
        }
    }
}

impl std::error::Error for InstanceError {}

impl InstanceError {
    /// Whether this failure means "an instance is already running".
    pub fn is_already_running(&self) -> bool {
        matches!(self, Self::AlreadyRunning { .. })
    }
}

/// Guard held for the whole lifetime of the primary instance. Dropping it
/// releases and closes the `CreateMutexW` handle. Deliberately not `Clone`:
/// the primary is unique by construction.
#[derive(Debug)]
pub struct InstanceLock {
    name: String,
    /// Mutex handle as `HANDLE as isize` (so the guard is `Send`/`Debug`
    /// everywhere); 0 on non-Windows or after a failed creation.
    handle: isize,
}

impl InstanceLock {
    /// The mutex name this guard owns.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the underlying handle is valid.
    pub fn held(&self) -> bool {
        self.handle != 0
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.handle != 0 {
            use windows::Win32::{
                Foundation::{CloseHandle, HANDLE},
                System::Threading::ReleaseMutex,
            };
            // SAFETY: the handle was created by `try_acquire_instance` and is
            // closed exactly once, here. We are the initial owner, so the
            // mutex is released before the handle goes away.
            unsafe {
                let _ = ReleaseMutex(HANDLE(self.handle as *mut _));
                let _ = CloseHandle(HANDLE(self.handle as *mut _));
            }
            self.handle = 0;
        }
    }
}

/// Tries to become the primary instance by creating the mutex from
/// [`mutex_name`] (lab-isolated in lab mode). Succeeds only for the first
/// instance; later ones get [`InstanceError::AlreadyRunning`].
pub fn try_acquire_instance() -> Result<InstanceLock, InstanceError> {
    try_acquire_named(&mutex_name())
}

/// Lowest-level guard: creates the mutex named `name` (tests use unique
/// names so parallel tests never fight over one mutex). An already-existing
/// mutex returns [`InstanceError::AlreadyRunning`].
pub fn try_acquire_named(name: &str) -> Result<InstanceLock, InstanceError> {
    if name.is_empty() || name.contains('\0') {
        return Err(InstanceError::System(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "mutex name must not be empty or contain NUL",
        )));
    }
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::{Foundation::GetLastError, System::Threading::CreateMutexW};
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated and alive for the call; the
        // mutex inherits the default (current-user) security descriptor.
        let handle = unsafe { CreateMutexW(None, true, PCWSTR(wide.as_ptr())) }
            .map_err(|err| InstanceError::System(std::io::Error::other(err)))?;
        if handle.is_invalid() {
            return Err(InstanceError::System(std::io::Error::last_os_error()));
        }
        let already = unsafe { GetLastError().0 } == ERROR_ALREADY_EXISTS;
        if already {
            // Not the primary: close the fresh handle at once so a long-lived
            // second instance never leaks it (and never tells the primary's
            // owner that someone else holds the guard).
            #[cfg(windows)]
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            return Err(InstanceError::AlreadyRunning {
                name: name.to_owned(),
            });
        }
        crate::applied().record(
            "CreateMutexW",
            format!("name={name} primary=true initial_owner=true"),
        );
        Ok(InstanceLock {
            name: name.to_owned(),
            handle: handle.0 as isize,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        Err(InstanceError::System(crate::unsupported()))
    }
}

// ── Protocol-handler registration ─────────────────────────────────────────

/// Command line stored under `shell\open\command` for `zug://` URLs:
/// `"<exe>" --deeplink "%1"`. `%1` is the exact substitution the shell
/// performs with the invoked URI.
pub fn protocol_command_value(exe_path: &str) -> Result<String, std::io::Error> {
    validate_exe_path(exe_path)?;
    Ok(format!("\"{exe_path}\" --deeplink \"%1\""))
}

fn validate_exe_path(exe_path: &str) -> Result<(), std::io::Error> {
    if exe_path.is_empty()
        || exe_path.contains('\0')
        || exe_path.contains('"')
        || exe_path.contains('\n')
        || exe_path.contains('\r')
        || exe_path.trim() != exe_path
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "exe path must be a plain path without quotes or line breaks",
        ));
    }
    Ok(())
}

/// Dry-run detail for [`register_protocol_handler`], naming the exact keys and
/// values the real call would write. Lab runs name the `ZugLab` key.
pub fn protocol_registration_detail(
    subkey: &str,
    exe_path: &str,
) -> Result<String, std::io::Error> {
    let command = protocol_command_value(exe_path)?;
    Ok(format!(
        "hKey=HKEY_CURRENT_USER subKey={subkey:?}; \
         RegSetValueExW (Default)={PROTOCOL_FRIENDLY_NAME:?} type=REG_SZ; \
         RegSetValueExW {PROTOCOL_VALUE_NAME:?}=\"\" type=REG_SZ; \
         RegSetValueExW {subkey:?}\\{COMMAND_SUBKEY_SUFFIX} (Default)={command:?} type=REG_SZ"
    ))
}

/// Registers the `zug://` protocol handler for `exe_path` under HKCU.
///
/// In lab mode (or any dry-run run, AGENTS.md §2.4) *nothing is written*: the
/// exact `RegCreateKeyW`/`RegSetValueExW` intent is recorded in the dry-run
/// log under [`LAB_REGISTRY_SUBKEY`] and [`Ok`] is returned. Outside lab
/// mode the `HKCU\Software\Classes\zug` keys are created for real, so the
/// failed-status guard in [`crate::write_registry_hkcu`] (ZugLab-only) is not
/// reused here: production registration must name the shell-association key.
pub fn register_protocol_handler(exe_path: &str) -> std::io::Result<()> {
    validate_exe_path(exe_path)?;
    let subkey = protocol_registry_subkey();
    let detail = protocol_registration_detail(subkey, exe_path)?;
    if crate::skip_if_dry_run("RegCreateKeyW", detail) {
        return Ok(());
    }
    write_protocol_keys(subkey, exe_path)
}

#[cfg(windows)]
fn write_protocol_keys(subkey: &str, exe_path: &str) -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_VALUE_TYPE,
    };

    const REG_SZ: u32 = 1;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn sz_bytes(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn create(subkey: &str) -> std::io::Result<HKEY> {
        let wide = wide(subkey);
        let mut key = HKEY::default();
        // SAFETY: `wide` is terminated and alive for the call; `key` points
        // at valid output storage.
        unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(wide.as_ptr()), &mut key) }
            .ok()
            .map_err(std::io::Error::other)?;
        Ok(key)
    }

    fn set(key: HKEY, name: Option<&str>, data: &[u8]) -> std::io::Result<()> {
        let wide_name = name.map(wide);
        let lp_name = match &wide_name {
            Some(wide) => PCWSTR(wide.as_ptr()),
            None => PCWSTR::null(),
        };
        // SAFETY: `key` is open, `wide_name` is terminated and alive for the
        // call, and `data` is valid for its length.
        unsafe { RegSetValueExW(key, lp_name, None, REG_VALUE_TYPE(REG_SZ), Some(data)) }
            .ok()
            .map_err(std::io::Error::other)
    }

    fn close(key: HKEY) {
        // SAFETY: `key` was returned by `RegCreateKeyW` and is closed once.
        unsafe {
            let _ = RegCloseKey(key);
        }
    }

    // Protocol key: friendly name + "URL Protocol" marker.
    let protocol = create(subkey)?;
    let result = set(protocol, None, &sz_bytes(PROTOCOL_FRIENDLY_NAME))
        .and_then(|()| set(protocol, Some(PROTOCOL_VALUE_NAME), &sz_bytes("")));
    close(protocol);
    result?;

    // Command key: `"<exe>" --deeplink "%1"`.
    let command = protocol_command_value(exe_path)?;
    let command_subkey = format!("{subkey}{COMMAND_SUBKEY_SUFFIX}");
    let command_key = create(&command_subkey)?;
    let result = set(command_key, None, &sz_bytes(&command));
    close(command_key);
    result
}

#[cfg(not(windows))]
fn write_protocol_keys(_subkey: &str, _exe_path: &str) -> std::io::Result<()> {
    Err(crate::unsupported())
}

// ── argv forwarding framing ───────────────────────────────────────────────

/// Outcome of [`forward_to_primary_named`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardOutcome {
    /// A primary instance accepted the arguments.
    Forwarded,
    /// No primary pipe answered, so this process *is* the primary instance.
    Primary,
}

/// Why forwarding failed.
#[derive(Debug)]
pub enum ForwardError {
    /// An argument cannot be framed (newline/NUL) or the frame is too large.
    InvalidArgs(String),
    /// The primary's reply frame cannot be decoded.
    InvalidMessage(String),
    /// The pipe call failed (Win32 code, or 0 for a generic error).
    Pipe { code: u32, context: String },
    /// Named pipes require Windows.
    Unsupported,
    /// Any other I/O failure.
    System(std::io::Error),
}

impl fmt::Display for ForwardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgs(why) => write!(f, "invalid forwarded arguments: {why}"),
            Self::InvalidMessage(why) => write!(f, "invalid forwarded message: {why}"),
            Self::Pipe { code, context } => {
                write!(f, "forwarding pipe failed ({context}, win32 {code})")
            }
            Self::Unsupported => write!(f, "named pipes require Windows"),
            Self::System(err) => write!(f, "forwarding failed: {err}"),
        }
    }
}

impl std::error::Error for ForwardError {}

/// Encodes forwarded argv as one pipe message:
///
/// ```text
/// ZUG1
/// <argc>
/// <arg0>
/// <arg1>
/// ...
/// ```
///
/// Every argument is a single line, so arguments containing `\n`, `\r` or a
/// NUL are rejected ([`ForwardError::InvalidArgs`]); empty argv is the
/// `argc = 0` message (a bare second launch: just open the window).
pub fn encode_forwarded_args(args: &[String]) -> Result<String, ForwardError> {
    if args.len() > MAX_FORWARDED_ARGS {
        return Err(ForwardError::InvalidArgs(format!(
            "too many arguments ({}, max {MAX_FORWARDED_ARGS})",
            args.len()
        )));
    }
    for arg in args {
        if arg.contains('\n') || arg.contains('\r') || arg.contains('\0') {
            return Err(ForwardError::InvalidArgs(
                "arguments must not contain line breaks or NUL".to_owned(),
            ));
        }
    }
    let mut out = String::with_capacity(
        FORWARD_HEADER.len() + 24 + args.iter().map(String::len).sum::<usize>() + args.len(),
    );
    out.push_str(FORWARD_HEADER);
    out.push('\n');
    out.push_str(&args.len().to_string());
    for arg in args {
        out.push('\n');
        out.push_str(arg);
    }
    if out.len() > MAX_FORWARD_BYTES {
        return Err(ForwardError::InvalidArgs(format!(
            "forwarded message is {} bytes (max {MAX_FORWARD_BYTES})",
            out.len()
        )));
    }
    Ok(out)
}

/// Decodes one pipe message back into argv. Strict: wrong header, non-numeric
/// argc, fewer/more argument lines than argc, or an oversized message are
/// all [`ForwardError::InvalidMessage`].
pub fn decode_forwarded_args(message: &str) -> Result<Vec<String>, ForwardError> {
    if message.len() > MAX_FORWARD_BYTES {
        return Err(ForwardError::InvalidMessage(format!(
            "message is {} bytes (max {MAX_FORWARD_BYTES})",
            message.len()
        )));
    }
    let mut lines = message.split('\n');
    let header = lines.next().unwrap_or_default();
    if header != FORWARD_HEADER {
        return Err(ForwardError::InvalidMessage(format!(
            "bad header {header:?} (expected {FORWARD_HEADER:?})"
        )));
    }
    let argc_line = lines
        .next()
        .ok_or_else(|| ForwardError::InvalidMessage("missing argument count".to_owned()))?;
    let argc: usize = argc_line
        .parse()
        .map_err(|_| ForwardError::InvalidMessage(format!("bad argument count {argc_line:?}")))?;
    if argc > MAX_FORWARDED_ARGS {
        return Err(ForwardError::InvalidMessage(format!(
            "argument count {argc} exceeds max {MAX_FORWARDED_ARGS}"
        )));
    }
    let rest: Vec<&str> = lines.collect();
    if rest.len() != argc {
        return Err(ForwardError::InvalidMessage(format!(
            "header says {argc} arguments but the message carries {}",
            rest.len()
        )));
    }
    if rest
        .iter()
        .any(|arg| arg.contains('\r') || arg.contains('\0'))
    {
        return Err(ForwardError::InvalidMessage(
            "argument lines must not contain CR or NUL".to_owned(),
        ));
    }
    Ok(rest.iter().map(ToString::to_string).collect())
}

// ── argv forwarding over the named pipe ───────────────────────────────────

/// Whether a forwarded-argv reply proves the primary accepted the arguments.
///
/// Only the exact `OK` frame counts: `ERR` is the primary rejecting a frame,
/// and an empty (or foreign) reply means something other than our primary
/// answered, so the caller must not treat the launch as delivered.
pub fn forward_reply_is_ok(reply: &[u8]) -> bool {
    reply == b"OK"
}

/// Forwards this process's `args` to the primary instance on [`pipe_name`].
/// `Ok(ForwardOutcome::Primary)` means "no server: you are the primary".
pub fn forward_to_primary(args: &[String]) -> Result<ForwardOutcome, ForwardError> {
    forward_to_primary_named(&pipe_name(), args)
}

/// [`forward_to_primary`] against an explicit pipe name (tests use a unique
/// pipe per case). Retries while the primary is starting (busy) but never
/// creates the pipe: absence of the pipe means "I am the primary".
pub fn forward_to_primary_named(
    pipe: &str,
    args: &[String],
) -> Result<ForwardOutcome, ForwardError> {
    let message = encode_forwarded_args(args)?;
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::{Foundation::GetLastError, System::Pipes::CallNamedPipeW};

        let wide: Vec<u16> = pipe.encode_utf16().chain(std::iter::once(0)).collect();
        let mut reply = vec![0_u8; 64];
        let mut last_code = 0_u32;
        // The primary may still be starting (it creates the pipe after its
        // mutex), so busy/not-found is retried briefly; a pipe that never
        // appears means there is no primary.
        for _ in 0..FORWARD_ATTEMPTS {
            let mut read = 0_u32;
            // SAFETY: `wide`, `message` and `reply` are alive for the call;
            // `read` is valid output storage. The timeout is finite on
            // purpose: `0` means "wait forever" to Win32.
            let ok = unsafe {
                CallNamedPipeW(
                    PCWSTR(wide.as_ptr()),
                    Some(message.as_ptr().cast::<std::ffi::c_void>()),
                    message.len() as u32,
                    Some(reply.as_mut_ptr().cast::<std::ffi::c_void>()),
                    reply.len() as u32,
                    &mut read,
                    FORWARD_CALL_TIMEOUT_MS,
                )
                .as_bool()
            };
            if ok {
                let answered = (read as usize).min(reply.len());
                let answer = &reply[..answered];
                // The primary replies `OK` for a frame it accepted and `ERR`
                // for one it rejected. Anything else came from something that
                // is not our primary, so this launch must not report success
                // and vanish.
                if forward_reply_is_ok(answer) {
                    return Ok(ForwardOutcome::Forwarded);
                }
                return Err(ForwardError::InvalidMessage(format!(
                    "unexpected reply {:?} on {pipe} (a foreign process may own the pipe)",
                    String::from_utf8_lossy(answer)
                )));
            }
            last_code = unsafe { GetLastError().0 };
            // 2/3 = not found, 121 = semaphore timeout, 231 = pipe busy,
            // 1460 = timeout: all "try again" while the primary comes up.
            if !matches!(last_code, 2 | 3 | 121 | 231 | 1460) {
                return Err(ForwardError::Pipe {
                    code: last_code,
                    context: format!("CallNamedPipeW on {pipe}"),
                });
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if matches!(last_code, 2 | 3) {
            Ok(ForwardOutcome::Primary)
        } else {
            Err(ForwardError::Pipe {
                code: last_code,
                context: format!("CallNamedPipeW on {pipe} (retries exhausted)"),
            })
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (pipe, message);
        Err(ForwardError::Unsupported)
    }
}

/// Serves exactly one forwarded message on `pipe`, decodes it, invokes
/// `handler` with the argv, and replies `OK` (or `ERR` when the frame is
/// invalid) before disconnecting. Blocking: the primary instance calls this
/// in a loop (see [`spawn_forward_server`]).
pub fn serve_forward_once<F>(pipe: &str, handler: F) -> Result<(), ForwardError>
where
    F: FnOnce(Vec<String>),
{
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
            Storage::FileSystem::{
                ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE,
            },
            System::Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
                PIPE_TYPE_MESSAGE, PIPE_WAIT,
            },
        };

        let wide: Vec<u16> = pipe.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is terminated and alive for the call. `0x3` is
        // PIPE_ACCESS_DUPLEX (same literal `zug-lab` uses); message mode so
        // one CallNamedPipeW is exactly one forwarded argv frame.
        //
        // `FILE_FLAG_FIRST_PIPE_INSTANCE` makes creation fail when the name is
        // already taken, so a same-session squatter that created
        // `\\.\pipe\zug-instance` first cannot be mistaken for (or fed the
        // argv of) the real primary: this side fails fast instead.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(0x3) | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                1,
                65_536,
                65_536,
                0,
                None,
            )
        };
        if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
            return Err(ForwardError::System(std::io::Error::last_os_error()));
        }
        // SAFETY: `handle` is a valid fresh pipe handle until closed below.
        if unsafe { ConnectNamedPipe(handle, None) }.is_err() {
            unsafe {
                let _ = DisconnectNamedPipe(handle);
                let _ = CloseHandle(handle);
            }
            return Err(ForwardError::Pipe {
                code: 0,
                context: format!("ConnectNamedPipe on {pipe}"),
            });
        }
        let mut buffer = vec![0_u8; 65_536];
        let mut read = 0_u32;
        // SAFETY: `buffer` outlives the call; the handle is connected.
        let read_ok = unsafe { ReadFile(handle, Some(&mut buffer), Some(&mut read), None) }.is_ok();
        if !read_ok {
            unsafe {
                let _ = DisconnectNamedPipe(handle);
                let _ = CloseHandle(handle);
            }
            return Err(ForwardError::Pipe {
                code: 0,
                context: format!("ReadFile on {pipe}"),
            });
        }
        buffer.truncate(read as usize);
        let text = String::from_utf8_lossy(&buffer).into_owned();
        let (reply, result): (&[u8], Result<(), ForwardError>) = match decode_forwarded_args(&text)
        {
            Ok(args) => {
                handler(args);
                (b"OK", Ok(()))
            }
            Err(err) => (b"ERR", Err(err)),
        };
        let mut written = 0_u32;
        // SAFETY: `reply` outlives the call; the handle is connected.
        let _ = unsafe { WriteFile(handle, Some(reply), Some(&mut written), None) };
        unsafe {
            let _ = DisconnectNamedPipe(handle);
            let _ = CloseHandle(handle);
        }
        result
    }
    #[cfg(not(windows))]
    {
        let _ = (pipe, handler);
        Err(ForwardError::Unsupported)
    }
}

/// Runs the primary-instance forwarding loop on [`pipe_name`]: one
/// [`serve_forward_once`] per connection, forever (the thread lives with the
/// process; there is no shutdown channel by design). `handler` receives the
/// forwarded argv of every second launch.
pub fn spawn_forward_server<F>(pipe: String, handler: F) -> std::thread::JoinHandle<()>
where
    F: Fn(Vec<String>) + Send + Sync + 'static,
{
    std::thread::Builder::new()
        .name("zug-instance-forward-server".to_owned())
        .spawn(move || loop {
            let _ = serve_forward_once(&pipe, &handler);
            std::thread::sleep(Duration::from_millis(10));
        })
        .expect("spawn instance forward server")
}

#[cfg(test)]
mod tests {
    use super::*;

    // `crate::unsupported` is crate-private in lib.rs; re-exported helper for
    // the non-Windows build lives there as `unsupported()`.
    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn suffixes_sanitize_lab_names() {
        assert_eq!(sanitize_suffix("core-16"), "core-16");
        assert_eq!(sanitize_suffix("Core_16.Name"), "core-16-name");
        assert_eq!(sanitize_suffix("--core--16--"), "core--16");
        assert_eq!(sanitize_suffix(""), "");
        assert_eq!(sanitize_suffix("..."), "");
        assert!(sanitize_suffix(&"a".repeat(200)).len() <= 48);
    }

    #[test]
    fn names_are_lab_isolated_and_production_by_default() {
        assert_eq!(mutex_name_for(false, None), r"Local\ZugLauncher");
        assert_eq!(pipe_name_for(false, None), r"\\.\pipe\zug-instance");
        assert_eq!(
            mutex_name_for(true, Some("core-16")),
            r"Local\ZugLauncher-core-16"
        );
        assert_eq!(
            pipe_name_for(true, Some("Core_16")),
            r"\\.\pipe\zug-instance-core-16"
        );
        assert_ne!(
            mutex_name_for(true, Some("core-16")),
            mutex_name_for(false, None)
        );
    }

    #[test]
    fn registry_subkey_is_lab_isolated() {
        assert_eq!(protocol_registry_subkey_for(false), r"Software\Classes\zug");
        assert_eq!(
            protocol_registry_subkey_for(true),
            r"Software\ZugLab\Classes\zug"
        );
    }

    #[test]
    fn protocol_command_value_quotes_the_exe_path() {
        let command =
            protocol_command_value(r"C:\Program Files\Zug\zug.exe").expect("valid exe path");
        assert_eq!(command, r#""C:\Program Files\Zug\zug.exe" --deeplink "%1""#);
        for bad in ["", "C:\\zug\".exe", "C:\\zug\n.exe", " zug.exe"] {
            let err = protocol_command_value(bad).expect_err(format!("{bad:?}").as_str());
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{bad:?}");
        }
        assert!(register_protocol_handler("bad\"name").is_err());
    }

    #[test]
    fn protocol_registration_detail_names_the_exact_keys() {
        let detail = protocol_registration_detail(PRODUCTION_REGISTRY_SUBKEY, r"C:\Zug\zug.exe")
            .expect("detail");
        assert!(detail.contains(r"Software\\Classes\\zug"), "{detail}");
        assert!(detail.contains("URL:Zug Launcher Protocol"), "{detail}");
        assert!(detail.contains("--deeplink"), "{detail}");
        assert!(detail.contains("%1"), "{detail}");
    }

    #[test]
    fn lab_registration_is_strictly_dry_run_under_zuglab() {
        let _guard = crate::LAB_SWITCH
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        crate::set_lab_mode(true);
        crate::log().clear();
        register_protocol_handler(r"C:\Zug\zug.exe").expect("dry-run registration");
        let entries = crate::log().entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].api, "RegCreateKeyW");
        assert!(
            entries[0]
                .detail
                .contains(r"Software\\ZugLab\\Classes\\zug"),
            "{entries:?}"
        );
        assert!(
            !entries[0].detail.contains(r"Software\\Classes\\zug"),
            "{entries:?}"
        );
        crate::log().clear();
        crate::set_lab_mode(false);
    }

    #[test]
    fn argv_framing_round_trips() {
        let cases: Vec<Vec<&str>> = vec![
            vec![],
            vec!["zug://ai?prompt=hello+world"],
            vec!["--deeplink", "zug://command/ext/cmd?a=1&b=2", "héllo world"],
            vec!["  spaced  ", "", "a=b&c"],
        ];
        for case in cases {
            let argv = strings(&case);
            let framed = encode_forwarded_args(&argv).expect("encode");
            let decoded = decode_forwarded_args(&framed).expect("decode");
            assert_eq!(decoded, argv, "case {case:?}");
        }
    }

    #[test]
    fn argv_framing_rejects_unframeable_args() {
        for bad in ["line\nbreak", "carriage\rreturn", "nul\0byte"] {
            assert!(encode_forwarded_args(&strings(&[bad])).is_err(), "{bad:?}");
        }
        assert!(
            encode_forwarded_args(&strings(&["ok"; 1025])).is_err(),
            "argc above the cap"
        );
    }

    #[test]
    fn argv_framing_rejects_malformed_frames() {
        for bad in [
            "",
            r#"BAD1
0"#,
            "ZUG1",
            "ZUG1\nx",
            "ZUG1\n2\nonly-one",
            "ZUG1\n0\nextra-line",
            "ZUG1\n1\r\nx",
        ] {
            assert!(
                decode_forwarded_args(bad).is_err(),
                "frame {bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn forward_reply_must_be_the_ok_frame() {
        assert!(forward_reply_is_ok(b"OK"));
        for reply in [b"".as_slice(), b"ERR", b"ok", b"OK\n", b"HTTP/1.1 200 OK"] {
            assert!(
                !forward_reply_is_ok(reply),
                "reply {reply:?} must not count as a delivered launch"
            );
        }
    }

    #[cfg(windows)]
    fn test_mutex_name(tag: &str) -> String {
        format!(r"Local\ZugTest-{tag}-{}", std::process::id())
    }

    #[cfg(windows)]
    #[test]
    fn first_mutex_owner_wins_and_the_second_instance_is_refused() {
        let main = try_acquire_named(&test_mutex_name("first")).expect("first acquire");
        assert!(main.held());
        assert!(main.name().starts_with(r"Local\ZugTest-first-"));

        let name = main.name().to_owned();
        let second = try_acquire_named(&name);
        assert!(second.is_err());
        assert!(second.expect_err("second acquire").is_already_running());

        drop(main);
        let third = try_acquire_named(&name).expect("re-acquire after drop");
        assert!(third.held());
    }

    #[cfg(windows)]
    #[test]
    fn lab_names_never_take_the_production_guard() {
        // Simulates the production instance: its name must differ from every
        // lab name, so a lab run can never refuse/be-refused by `zug.exe`.
        let production = mutex_name_for(false, None);
        for lab in ["core-16", "lab", "anything"] {
            assert_ne!(mutex_name_for(true, Some(lab)), production);
        }
    }

    #[cfg(windows)]
    #[test]
    fn forwarded_argv_reaches_the_primary_pipe() {
        let pipe = format!(r"\\.\pipe\zug-test-fwd-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let server_pipe = pipe.clone();
        let server = std::thread::spawn(move || {
            serve_forward_once(&server_pipe, move |args| {
                let _ = tx.send(args);
            })
        });
        let argv = strings(&["--deeplink", "zug://ai?prompt=hello+world", "spaced out"]);
        let outcome = forward_to_primary_named(&pipe, &argv).expect("forward");
        assert_eq!(outcome, ForwardOutcome::Forwarded);
        let received = rx.recv().expect("primary received the frame");
        assert_eq!(received, argv);
        server.join().expect("server thread").expect("serve once");
    }

    #[cfg(windows)]
    #[test]
    fn absent_primary_means_the_caller_is_primary() {
        let pipe = format!(
            r"\\.\pipe\zug-test-absent-{}-{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .subsec_nanos(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_secs()
        );
        let outcome = forward_to_primary_named(&pipe, &strings(&["zug://open"]))
            .expect("no pipe means primary");
        assert_eq!(outcome, ForwardOutcome::Primary);
    }
}
