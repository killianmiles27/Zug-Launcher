//! Launch / focus, run-as-admin (APP-04, APP-05).
//!
//! Enter on a row: if the app is already running and the
//! `focus_existing_window` setting is on, focus its most recent
//! window; otherwise activate/launch it. Ctrl+Enter always launches
//! a new instance. Ctrl+Shift+Enter runs as administrator.
//!
//! The decision is a pure function ([`plan_launch`]) over an
//! injected [`RunningWindow`] list, so unit tests prove the exact
//! [`SideEffect`]s without launching or focusing anything real.
//! The wrappers ([`launch`], [`run_as_admin`],
//! [`running_windows`]) gate every Win32 call through
//! [`zug_platform::skip_if_dry_run`] + [`zug_platform::applied`]:
//! lab and tests only ever record intents, never trigger UAC or
//! steal focus.

use crate::index::App;
use zug_platform::{applied, skip_if_dry_run, SideEffect};

/// One top-level window belonging to a running process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningWindow {
    /// Window handle, as `HWND` on Windows.
    pub hwnd: isize,
    /// Owning process id.
    pub pid: u32,
    /// Full image path of the owning process, when known.
    pub image_path: Option<String>,
}

/// How an app press is delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchAction {
    /// Focus an already-running window (`EnumWindows` hit).
    Focus { hwnd: isize },
    /// Activate a Store/MSIX app by AUMID
    /// (`IApplicationActivationManager::ActivateApplication`).
    Activate { aumid: String },
    /// Open the target through the shell (`ShellExecuteExW`, `open`).
    /// Browser-profile entries carry `--profile-directory=…` in `args`.
    Open { target: String, args: Vec<String> },
    /// Run the target elevated (`ShellExecuteExW`, `runas`).
    RunAs { target: String, args: Vec<String> },
    /// Nothing launchable: the row had neither AUMID nor target.
    Unavailable,
}

/// Launch modifiers from the keyboard.
#[derive(Clone, Copy, Debug, Default)]
pub struct LaunchOptions {
    /// `focus_existing_window`: focus a running window on Enter.
    pub focus_existing: bool,
    /// Ctrl+Enter: always a new instance, never focus.
    pub force_new: bool,
    /// Ctrl+Shift+Enter: run elevated.
    pub run_as_admin: bool,
}

impl LaunchOptions {
    /// Plain Enter: focus if running (when enabled).
    pub fn enter() -> Self {
        Self {
            focus_existing: true,
            force_new: false,
            run_as_admin: false,
        }
    }
}

/// The outcome of a launch decision: action plus exact side effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchOutcome {
    pub action: LaunchAction,
    pub effects: Vec<SideEffect>,
    /// `true` when the effects were recorded by the dry-run log
    /// instead of applied to the OS.
    pub dry_run: bool,
    /// Why the native call failed. `None` means the action was planned
    /// (dry-run) or performed; `Some` means the OS refused it and the
    /// effects were therefore **not** recorded as applied.
    pub error: Option<String>,
}

impl LaunchOutcome {
    /// Whether nothing failed: `true` for a performed action *and* for a
    /// dry-run plan, `false` only when the OS refused the native call (which
    /// is exactly the case where nothing was recorded as applied).
    pub fn succeeded(&self) -> bool {
        self.error.is_none()
    }
}

/// Find the most recent (last-listed) running window for `app`,
/// matched by exe-stem of the image path against the app target,
/// or by AUMID tokens contained in the image directory.
pub fn find_running_window<'a>(
    app: &App,
    running: &'a [RunningWindow],
) -> Option<&'a RunningWindow> {
    let stem = app.target.as_deref().and_then(crate::synonyms::exe_stem);
    let tokens: Vec<String> = app
        .aumid
        .as_deref()
        .map(crate::synonyms::aumid_tokens)
        .unwrap_or_default();
    running.iter().rev().find(|window| {
        let Some(image) = &window.image_path else {
            return false;
        };
        if let Some(stem) = &stem {
            if crate::synonyms::exe_stem(image).as_deref() == Some(stem.as_str()) {
                return true;
            }
        }
        if !tokens.is_empty() {
            let lower = image.to_ascii_lowercase();
            if tokens.iter().any(|t| lower.contains(t)) {
                return true;
            }
        }
        false
    })
}

/// The exact side effects the native launch performs.
pub fn plan_effects(_app: &App, action: &LaunchAction) -> Vec<SideEffect> {
    match action {
        LaunchAction::Focus { hwnd } => vec![
            SideEffect::new("ShowWindow", format!("hwnd=0x{hwnd:X} cmd=SW_RESTORE")),
            SideEffect::new("SetForegroundWindow", format!("hwnd=0x{hwnd:X}")),
        ],
        LaunchAction::Activate { aumid } => vec![SideEffect::new(
            "IApplicationActivationManager::ActivateApplication",
            aumid.clone(),
        )],
        LaunchAction::Open { target, args } => vec![SideEffect::new(
            "ShellExecuteExW",
            format!("verb=open file={target:?} args={args:?} show=SW_SHOWNORMAL"),
        )],
        LaunchAction::RunAs { target, args } => vec![SideEffect::new(
            "ShellExecuteExW",
            format!("verb=runas file={target:?} args={args:?} show=SW_SHOWNORMAL"),
        )],
        LaunchAction::Unavailable => Vec::new(),
    }
}

/// Pure launch decision: Enter focuses a running window when
/// `focus_existing` is set (Ctrl+Enter / `force_new` never focuses),
/// run-as-admin always wins, otherwise AUMID activation beats a
/// plain `open`.
pub fn plan_launch(app: &App, opts: LaunchOptions, running: &[RunningWindow]) -> LaunchOutcome {
    let action = if opts.run_as_admin {
        match &app.target {
            Some(target) => LaunchAction::RunAs {
                target: target.clone(),
                args: app.launch_args.clone(),
            },
            None => LaunchAction::Unavailable,
        }
    } else if opts.focus_existing && !opts.force_new {
        match find_running_window(app, running) {
            Some(window) => LaunchAction::Focus { hwnd: window.hwnd },
            None => {
                if let Some(aumid) = &app.aumid {
                    LaunchAction::Activate {
                        aumid: aumid.clone(),
                    }
                } else if let Some(target) = &app.target {
                    LaunchAction::Open {
                        target: target.clone(),
                        args: app.launch_args.clone(),
                    }
                } else {
                    LaunchAction::Unavailable
                }
            }
        }
    } else if let Some(aumid) = &app.aumid {
        LaunchAction::Activate {
            aumid: aumid.clone(),
        }
    } else if let Some(target) = &app.target {
        LaunchAction::Open {
            target: target.clone(),
            args: app.launch_args.clone(),
        }
    } else {
        LaunchAction::Unavailable
    };
    let effects = plan_effects(app, &action);
    LaunchOutcome {
        action,
        effects,
        dry_run: zug_platform::dry_run_enabled(),
        error: None,
    }
}

/// One Windows command-line argument, quoted so `CommandLineToArgvW` (and the
/// MSVC CRT) parses it back as the single argument it was.
///
/// `ShellExecuteExW`'s `lpParameters` is a raw command line, not an `argv`
/// array, so an unquoted `--profile-directory=Profile 1` reaches Chrome as
/// two arguments and the profile silently does not open. Only arguments that
/// need quotes get them, and backslashes are doubled only where they precede
/// a quote or the closing quote: `C:\dir\` becomes `"C:\dir\\"`, while
/// `C:\VS\Code.exe` stays bare.
pub fn quote_windows_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '"' | '\r'));
    if !needs_quotes {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                // 2n+1 backslashes then the quote: n literal backslashes and
                // one escaped quote.
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    // Trailing backslashes must be doubled, or the closing quote would be
    // read as an escaped literal instead of the end of the argument.
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// A whole `lpParameters` command line built from `args`.
pub fn quote_windows_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_windows_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Record `effects` (dry-run log when gated) or perform them (real run),
/// returning the outcome. The native calls are only ever reached when
/// [`zug_platform::dry_run_enabled`] is `false`.
///
/// A native failure is not recorded as an applied effect: the intent is
/// logged with its reason and [`LaunchOutcome::error`] carries it, so lab
/// evidence and toasts can tell "launched" from "tried to launch".
fn execute(app: &App, action: LaunchAction, effects: Vec<SideEffect>) -> LaunchOutcome {
    execute_with(action, effects, |action| perform_native(app, action))
}

/// [`execute`] with the native step injected, so a test can prove the
/// success and failure paths without launching anything.
fn execute_with(
    action: LaunchAction,
    effects: Vec<SideEffect>,
    perform: impl FnOnce(&LaunchAction) -> Result<(), String>,
) -> LaunchOutcome {
    if effects.is_empty() {
        return LaunchOutcome {
            action,
            effects,
            dry_run: zug_platform::dry_run_enabled(),
            error: None,
        };
    }
    if skip_if_dry_run(
        effects
            .first()
            .map(|e| e.api.clone())
            .unwrap_or_else(|| "no-op".into()),
        effects
            .first()
            .map(|e| e.detail.clone())
            .unwrap_or_default(),
    ) {
        // `skip_if_dry_run` recorded the first intent; record the rest
        // so lab asserts see the whole plan.
        for effect in effects.iter().skip(1) {
            zug_platform::log().record_intent(effect.api.clone(), effect.detail.clone());
        }
        return LaunchOutcome {
            action,
            effects,
            dry_run: true,
            error: None,
        };
    }
    match perform(&action) {
        Ok(()) => {
            for effect in &effects {
                applied().record(effect.api.clone(), effect.detail.clone());
            }
            LaunchOutcome {
                action,
                effects,
                dry_run: false,
                error: None,
            }
        }
        Err(reason) => {
            for effect in &effects {
                zug_platform::log().record_intent(
                    effect.api.clone(),
                    format!("{} failed: {reason}", effect.detail),
                );
            }
            LaunchOutcome {
                action,
                effects,
                dry_run: false,
                error: Some(reason),
            }
        }
    }
}

/// Launch or focus `app` according to `opts` and the injected
/// `running` windows. Tests pass synthetic windows and run under
/// dry-run, so nothing real is launched or focused.
pub fn launch(app: &App, opts: LaunchOptions, running: &[RunningWindow]) -> LaunchOutcome {
    let planned = plan_launch(app, opts, running);
    execute(app, planned.action.clone(), planned.effects.clone())
}

/// Plain Enter: focus the running window when there is one,
/// otherwise activate/open the app.
pub fn launch_enter(app: &App, running: &[RunningWindow]) -> LaunchOutcome {
    launch(app, LaunchOptions::enter(), running)
}

/// Ctrl+Enter: always a new instance, even when one is running.
pub fn launch_new_instance(app: &App, running: &[RunningWindow]) -> LaunchOutcome {
    launch(
        app,
        LaunchOptions {
            focus_existing: false,
            force_new: true,
            run_as_admin: false,
        },
        running,
    )
}

/// Ctrl+Shift+Enter (APP-05): run the target elevated (`runas`).
/// Never triggers UAC in tests/lab — dry-run records the intent.
pub fn run_as_admin(app: &App) -> LaunchOutcome {
    launch(
        app,
        LaunchOptions {
            focus_existing: false,
            force_new: true,
            run_as_admin: true,
        },
        &[],
    )
}

/// Enumerate visible top-level windows with their process image
/// paths (`EnumWindows` + `OpenProcess` + `QueryFullProcessImageNameW`).
/// Dry-run/lab records the intent and returns no windows.
pub fn running_windows() -> Vec<RunningWindow> {
    if skip_if_dry_run("EnumWindows", "enumerate top-level windows") {
        return Vec::new();
    }
    running_windows_native()
}

#[cfg(not(windows))]
fn running_windows_native() -> Vec<RunningWindow> {
    Vec::new()
}

#[cfg(windows)]
fn running_windows_native() -> Vec<RunningWindow> {
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::{
        Foundation::{HWND, LPARAM},
        System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
    };
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam.0 as *mut Vec<RunningWindow>);
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return BOOL(1);
        }
        let mut image_path = None;
        if let Ok(process) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            let mut buf = [0u16; 1024];
            let mut size = buf.len() as u32;
            if unsafe {
                QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_FORMAT(0),
                    PWSTR(buf.as_mut_ptr()),
                    &mut size,
                )
            }
            .is_ok()
            {
                let text = String::from_utf16_lossy(&buf[..size as usize]);
                if !text.is_empty() {
                    image_path = Some(text);
                }
            }
            let _ = windows::Win32::Foundation::CloseHandle(process);
        }
        out.push(RunningWindow {
            hwnd: hwnd.0 as isize,
            pid,
            image_path,
        });
        BOOL(1)
    }
    let mut out = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(out.as_mut_ptr() as isize));
    }
    out
}

#[cfg(not(windows))]
fn perform_native(_app: &App, _action: &LaunchAction) -> Result<(), String> {
    Err("launching is only implemented on Windows".to_owned())
}

#[cfg(windows)]
fn perform_native(_app: &App, action: &LaunchAction) -> Result<(), String> {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SHOW_WINDOW_CMD},
    };
    unsafe {
        match action {
            LaunchAction::Focus { hwnd } => {
                let window = HWND(*hwnd as *mut _);
                // `ShowWindow` reports the *previous* visibility, not success,
                // so only `SetForegroundWindow` can prove the focus happened.
                let _ = ShowWindow(window, SHOW_WINDOW_CMD(9)); // SW_RESTORE
                if !SetForegroundWindow(window).as_bool() {
                    return Err(format!(
                        "SetForegroundWindow(0x{hwnd:X}) was refused by Windows"
                    ));
                }
                Ok(())
            }
            LaunchAction::Activate { aumid } => activate_aumid(aumid),
            LaunchAction::Open { target, args } => shell_execute("open", target, args),
            LaunchAction::RunAs { target, args } => shell_execute("runas", target, args),
            LaunchAction::Unavailable => Ok(()),
        }
    }
}

/// `fMask` for [`shell_execute`] — deliberately **without**
/// `SEE_MASK_NOCLOSEPROCESS`.
///
/// Launching is fire-and-forget: nothing here waits on the spawned process, so
/// asking that flag for an `hProcess` would only create a handle the caller
/// must `CloseHandle` — one leaked handle per launch when nobody does. Not
/// requesting it is the leak-free option.
#[cfg(windows)]
const SHELL_EXECUTE_MASK: u32 = 0;

#[cfg(windows)]
unsafe fn shell_execute(verb: &str, target: &str, args: &[String]) -> Result<(), String> {
    use windows::{
        core::{HSTRING, PCWSTR},
        Win32::{
            Foundation::HWND,
            UI::{
                Shell::{ShellExecuteExW, SHELLEXECUTEINFOW},
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
    };
    let verb_h = HSTRING::from(verb);
    let file_h = HSTRING::from(target);
    // Quoted here, not joined with spaces: an unquoted
    // `--profile-directory=Profile 1` splits into two arguments.
    let params_h = HSTRING::from(quote_windows_args(args));
    let params = (!params_h.is_empty()).then_some(PCWSTR(params_h.as_ptr()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SHELL_EXECUTE_MASK,
        hwnd: HWND(std::ptr::null_mut()),
        lpVerb: PCWSTR(verb_h.as_ptr()),
        lpFile: PCWSTR(file_h.as_ptr()),
        lpParameters: params.unwrap_or_else(PCWSTR::null),
        lpDirectory: PCWSTR(std::ptr::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        // `SEE_MASK_NOCLOSEPROCESS` is not set, so `hProcess` stays null and
        // there is no handle to close here.
        Ok(()) => Ok(()),
        Err(err) => Err(format!(
            "ShellExecuteExW(verb={verb} file={target:?} args={args:?}) failed: {err}"
        )),
    }
}

#[cfg(windows)]
unsafe fn activate_aumid(aumid: &str) -> Result<(), String> {
    // IApplicationActivationManager::ActivateApplication via COM. A failure
    // is reported to the caller instead of being recorded as "launched".
    use windows::{
        core::{HSTRING, PCWSTR},
        Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_LOCAL_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        Win32::UI::Shell::{
            ApplicationActivationManager, IApplicationActivationManager, ACTIVATEOPTIONS,
        },
    };
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| -> windows::core::Result<()> {
            let manager: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            let aumid_wide = HSTRING::from(aumid);
            manager
                .ActivateApplication(&aumid_wide, PCWSTR::null(), ACTIVATEOPTIONS(0))
                .map(|_pid| ())
        })();
        if initialized {
            CoUninitialize();
        }
        result.map_err(|err| format!("ActivateApplication({aumid}) failed: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(title: &str, target: Option<&str>, aumid: Option<&str>) -> App {
        App {
            title: title.to_owned(),
            target: target.map(str::to_owned),
            aumid: aumid.map(str::to_owned),
            launch_args: Vec::new(),
        }
    }

    #[test]
    fn enter_focuses_running_window_instead_of_new_instance() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let running = vec![RunningWindow {
            hwnd: 0x1234,
            pid: 42,
            image_path: Some(r"C:\VS\Code.exe".to_owned()),
        }];
        let outcome = plan_launch(&code, LaunchOptions::enter(), &running);
        assert_eq!(outcome.action, LaunchAction::Focus { hwnd: 0x1234 });
        assert!(outcome.effects.iter().any(|e| e.api == "ShowWindow"));
        assert!(outcome
            .effects
            .iter()
            .any(|e| e.api == "SetForegroundWindow"));
    }

    #[test]
    fn ctrl_enter_ignores_running_window_and_opens_new() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let running = vec![RunningWindow {
            hwnd: 0x1234,
            pid: 42,
            image_path: Some(r"C:\VS\Code.exe".to_owned()),
        }];
        let opts = LaunchOptions {
            force_new: true,
            ..LaunchOptions::default()
        };
        let outcome = plan_launch(&code, opts, &running);
        assert_eq!(
            outcome.action,
            LaunchAction::Open {
                target: r"C:\VS\Code.exe".to_owned(),
                args: Vec::new()
            }
        );
    }

    #[test]
    fn focus_disabled_opens_instead_of_focusing() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let running = vec![RunningWindow {
            hwnd: 0x1234,
            pid: 42,
            image_path: Some(r"C:\VS\Code.exe".to_owned()),
        }];
        let outcome = plan_launch(&code, LaunchOptions::default(), &running);
        assert_eq!(
            outcome.action,
            LaunchAction::Open {
                target: r"C:\VS\Code.exe".to_owned(),
                args: Vec::new()
            }
        );
    }

    #[test]
    fn aumid_app_activates_and_unavailable_row_is_noop() {
        let store = app(
            "Windows Terminal",
            None,
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
        );
        let outcome = plan_launch(&store, LaunchOptions::enter(), &[]);
        assert_eq!(
            outcome.action,
            LaunchAction::Activate {
                aumid: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".to_owned()
            }
        );
        assert!(outcome
            .effects
            .iter()
            .any(|e| e.api.contains("ActivateApplication")));
        let bare = app("Mystery", None, None);
        assert_eq!(
            plan_launch(&bare, LaunchOptions::enter(), &[]).action,
            LaunchAction::Unavailable
        );
    }

    #[test]
    fn run_as_admin_plans_shell_execute_runas() {
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let outcome = plan_launch(
            &code,
            LaunchOptions {
                run_as_admin: true,
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            outcome.action,
            LaunchAction::RunAs {
                target: r"C:\VS\Code.exe".to_owned(),
                args: Vec::new()
            }
        );
        let effect = &outcome.effects[0];
        assert_eq!(effect.api, "ShellExecuteExW");
        assert!(effect.detail.contains("verb=runas"));
        // No target → unavailable, arena of effects empty.
        let bare = app("Mystery", None, None);
        let outcome = plan_launch(
            &bare,
            LaunchOptions {
                run_as_admin: true,
                ..Default::default()
            },
            &[],
        );
        assert_eq!(outcome.action, LaunchAction::Unavailable);
        assert!(outcome.effects.is_empty());
    }

    #[test]
    fn profile_entry_opens_the_exe_with_its_profile_directory() {
        let work = crate::profiles::app_for_profile(
            "Chrome",
            r"C:\Chrome\chrome.exe",
            "Profile 1",
            "Work",
        );
        let outcome = plan_launch(&work, LaunchOptions::enter(), &[]);
        assert_eq!(
            outcome.action,
            LaunchAction::Open {
                target: r"C:\Chrome\chrome.exe".to_owned(),
                args: vec!["--profile-directory=Profile 1".to_owned()],
            }
        );
        let effect = &outcome.effects[0];
        assert_eq!(effect.api, "ShellExecuteExW");
        assert!(effect.detail.contains("verb=open"));
        assert!(effect.detail.contains("--profile-directory=Profile 1"));
        // Run-as-admin keeps the profile argument too.
        let admin = plan_launch(
            &work,
            LaunchOptions {
                run_as_admin: true,
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            admin.action,
            LaunchAction::RunAs {
                target: r"C:\Chrome\chrome.exe".to_owned(),
                args: vec!["--profile-directory=Profile 1".to_owned()],
            }
        );
    }

    #[test]
    fn shell_parameters_quote_arguments_with_spaces_and_quotes() {
        // Browser profiles carry a space: unquoted, Chrome receives
        // `--profile-directory=Profile` plus a stray `1` and opens nothing.
        assert_eq!(
            quote_windows_args(&["--profile-directory=Profile 1".to_owned()]),
            r#""--profile-directory=Profile 1""#
        );
        // Plain switches need no quotes and stay readable.
        assert_eq!(
            quote_windows_args(&["--new-window".to_owned(), "-incognito".to_owned()]),
            "--new-window -incognito"
        );
        assert_eq!(quote_windows_args(&[]), "");
        assert_eq!(quote_windows_arg(r"C:\VS\Code.exe"), r"C:\VS\Code.exe");
        // An empty argument is quoted, or it would vanish from the line.
        assert_eq!(quote_windows_arg(""), "\"\"");
        // Embedded quotes are escaped, with the backslash run before them
        // doubled (CommandLineToArgvW rules).
        assert_eq!(quote_windows_arg("say \"hi\""), r#""say \"hi\"""#);
        assert_eq!(quote_windows_arg("a\\\"b"), r#""a\\\"b""#);
        // A trailing backslash is doubled so the closing quote still closes.
        assert_eq!(quote_windows_arg(r"C:\my dir\"), r#""C:\my dir\\""#);
        // Two arguments with spaces stay two arguments.
        assert_eq!(
            quote_windows_args(&[
                "--profile-directory=Profile 1".to_owned(),
                r"C:\my dir\file.txt".to_owned()
            ]),
            r#""--profile-directory=Profile 1" "C:\my dir\file.txt""#
        );
    }

    #[cfg(windows)]
    #[test]
    fn shell_execute_never_requests_an_unclosed_process_handle() {
        use windows::Win32::UI::Shell::SEE_MASK_NOCLOSEPROCESS;
        // Nothing waits on the launched process, so the mask must not ask
        // for an `hProcess` the caller would have to close.
        assert_eq!(SHELL_EXECUTE_MASK & SEE_MASK_NOCLOSEPROCESS, 0);
        assert_eq!(SHELL_EXECUTE_MASK, 0);
    }

    #[test]
    fn native_failure_is_reported_not_recorded_as_applied() {
        let _guard = crate::DRY_RUN_TEST_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe {
            std::env::remove_var("ZUG_DRY_RUN");
        }
        zug_platform::log().clear();
        // A marker only this test uses, so the assertions stay honest when
        // the test binary runs cases in parallel.
        let target = r"C:\ZugTest\unique-marker\app.exe".to_owned();
        let app = app("Unique Marker", Some(&target), None);
        let action = LaunchAction::Open {
            target: target.clone(),
            args: vec!["--profile-directory=Profile 1".to_owned()],
        };
        let effects = plan_effects(&app, &action);

        let failed = execute_with(action.clone(), effects.clone(), |_| {
            Err("access denied".to_owned())
        });
        assert_eq!(failed.error.as_deref(), Some("access denied"));
        assert!(!failed.succeeded());
        assert!(!failed.dry_run);
        assert!(
            !zug_platform::applied()
                .entries()
                .iter()
                .any(|e| e.detail.contains("unique-marker")),
            "a failed open must not be recorded as applied"
        );
        assert!(
            zug_platform::log()
                .entries()
                .iter()
                .any(|e| e.api == "ShellExecuteExW"
                    && e.detail.contains("unique-marker")
                    && e.detail.contains("access denied")),
            "the failed attempt must stay visible in the intent log"
        );

        let applied = execute_with(action, effects, |_| Ok(()));
        assert!(applied.succeeded());
        assert_eq!(applied.error, None);
        assert!(!applied.dry_run);
        assert!(
            zug_platform::applied()
                .entries()
                .iter()
                .any(|e| e.detail.contains("unique-marker")),
            "a successful open is recorded as applied"
        );
        zug_platform::log().clear();
        match prior {
            Some(value) => unsafe {
                std::env::set_var("ZUG_DRY_RUN", value);
            },
            None => unsafe {
                std::env::remove_var("ZUG_DRY_RUN");
            },
        }
    }

    #[test]
    fn dry_run_records_exact_intents_and_reaches_no_os() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("env lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe {
            std::env::set_var("ZUG_DRY_RUN", "1");
        }
        zug_platform::log().clear();
        let code = app("Visual Studio Code", Some(r"C:\VS\Code.exe"), None);
        let running = vec![RunningWindow {
            hwnd: 0x1234,
            pid: 42,
            image_path: Some(r"C:\VS\Code.exe".to_owned()),
        }];
        let focus = launch_enter(&code, &running);
        assert!(focus.dry_run);
        assert_eq!(focus.action, LaunchAction::Focus { hwnd: 0x1234 });
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "SetForegroundWindow"));
        zug_platform::log().clear();
        let admin = run_as_admin(&code);
        assert!(admin.dry_run);
        assert_eq!(admin.effects, plan_effects(&code, &admin.action));
        let congestion = launch_new_instance(&code, &running);
        assert!(congestion.dry_run);
        assert_eq!(
            congestion.action,
            LaunchAction::Open {
                target: r"C:\VS\Code.exe".to_owned(),
                args: Vec::new()
            }
        );
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "ShellExecuteExW" && e.detail.contains("verb=open")));
        assert!(running_windows().is_empty());
        zug_platform::log().clear();
        match prior {
            Some(v) => unsafe {
                std::env::set_var("ZUG_DRY_RUN", v);
            },
            None => unsafe {
                std::env::remove_var("ZUG_DRY_RUN");
            },
        }
    }
}
