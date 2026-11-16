//! Quit / force quit / restart app (APP-08).
//!
//! Four row actions over the visible top-level windows
//! ([`crate::launch::running_windows`]):
//!
//! * **Quit All** — `WM_CLOSE` to every visible window
//!   (`PostMessageW`).
//! * **Quit All Except Frontmost** — `WM_CLOSE` to every visible
//!   window except the foreground one.
//! * **Restart Frontmost** — `WM_CLOSE` to the foreground window,
//!   then reopen its image (`ShellExecuteExW`, `open`).
//! * **Force Quit** — `TerminateProcess` on every selected
//!   process (via [`zug_platform::kill_process`]).
//!
//! Hung apps come first: windows [`is_hung`] (native
//! `IsHungAppWindow`), measured per window into [`QuitWindow`],
//! are ordered ahead of healthy ones in every plan, and
//! [`hung_windows`] lists them for the UI's "hung apps first"
//! section. Process exe names for windows without an image path
//! come from a `sysinfo` snapshot ([`process_exe_map`]).
//!
//! The decision is a pure function ([`plan_quit`]) over an
//! injected [`QuitWindow`] list, so unit tests prove the exact
//! [`SideEffect`]s without closing, relaunching or killing
//! anything. The wrappers gate every Win32/process call through
//! [`zug_platform::skip_if_dry_run`] + [`zug_platform::applied`]:
//! lab and tests only ever record intents.

use zug_platform::{applied, skip_if_dry_run, SideEffect};

/// One top-level window that can be quit, with its hung flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuitWindow {
    /// Window handle, as `HWND` on Windows.
    pub hwnd: isize,
    /// Owning process id.
    pub pid: u32,
    /// Full image path of the owning process, when known.
    pub image_path: Option<String>,
    /// Whether the window is hung (`IsHungAppWindow`).
    pub hung: bool,
}

impl From<crate::launch::RunningWindow> for QuitWindow {
    fn from(window: crate::launch::RunningWindow) -> Self {
        QuitWindow {
            hwnd: window.hwnd,
            pid: window.pid,
            image_path: window.image_path,
            hung: false,
        }
    }
}

/// How a quit action is delivered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitAction {
    /// `WM_CLOSE` to every visible window.
    QuitAll,
    /// `WM_CLOSE` to every visible window except the frontmost.
    QuitAllExceptFrontmost,
    /// `WM_CLOSE` to the frontmost window, then reopen its image.
    RestartFrontmost,
    /// `TerminateProcess` on every selected process (hung first).
    ForceQuit,
}

/// The outcome of a quit decision: action, ordered targets and
/// exact side effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuitOutcome {
    pub action: QuitAction,
    /// Windows the action acts on, hung-first (stable order).
    pub targets: Vec<QuitWindow>,
    pub effects: Vec<SideEffect>,
    /// `true` when the effects were recorded by the dry-run log
    /// instead of applied to the OS.
    pub dry_run: bool,
}

/// The hung windows among `windows`, in first-seen order — the
/// UI's "hung apps first" list.
pub fn hung_windows(windows: &[QuitWindow]) -> Vec<&QuitWindow> {
    windows.iter().filter(|window| window.hung).collect()
}

/// Order `targets` with a stable hung-first partition: hung
/// windows (whose `WM_CLOSE` may go unanswered) are messaged
/// before healthy ones, so they are noticed first.
pub fn hung_first_order(targets: Vec<QuitWindow>) -> Vec<QuitWindow> {
    let mut hung: Vec<QuitWindow> = Vec::new();
    let mut healthy: Vec<QuitWindow> = Vec::new();
    for window in targets {
        if window.hung {
            hung.push(window);
        } else {
            healthy.push(window);
        }
    }
    hung.extend(healthy);
    hung
}

/// The exact side effects the native quit performs.
pub fn plan_effects(action: QuitAction, targets: &[QuitWindow]) -> Vec<SideEffect> {
    match action {
        QuitAction::QuitAll | QuitAction::QuitAllExceptFrontmost => targets
            .iter()
            .map(|window| {
                SideEffect::new(
                    "PostMessageW",
                    format!("hwnd=0x{:X} msg=WM_CLOSE", window.hwnd),
                )
            })
            .collect(),
        QuitAction::RestartFrontmost => {
            let mut effects: Vec<SideEffect> = targets
                .iter()
                .map(|window| {
                    SideEffect::new(
                        "PostMessageW",
                        format!("hwnd=0x{:X} msg=WM_CLOSE", window.hwnd),
                    )
                })
                .collect();
            if let Some(target) = targets.first().and_then(|w| w.image_path.as_deref()) {
                effects.push(SideEffect::new(
                    "ShellExecuteExW",
                    format!("verb=open file={target:?} show=SW_SHOWNORMAL"),
                ));
            }
            effects
        }
        QuitAction::ForceQuit => targets
            .iter()
            .map(|window| {
                SideEffect::new(
                    "TerminateProcess",
                    format!("pid={} hwnd=0x{:X}", window.pid, window.hwnd),
                )
            })
            .collect(),
    }
}

/// Pure quit decision over injected windows. `frontmost` is the
/// foreground window handle (or `None` when nothing has focus):
/// `QuitAllExceptFrontmost` keeps it, `RestartFrontmost` targets
/// only it (and is `Unavailable`-empty when there is none).
/// Targets are always [`hung_first_order`]-sorted.
pub fn plan_quit(
    windows: &[QuitWindow],
    frontmost: Option<isize>,
    action: QuitAction,
) -> QuitOutcome {
    let targets = match action {
        QuitAction::QuitAll | QuitAction::ForceQuit => windows.to_vec(),
        QuitAction::QuitAllExceptFrontmost => windows
            .iter()
            .filter(|window| Some(window.hwnd) != frontmost)
            .cloned()
            .collect(),
        QuitAction::RestartFrontmost => windows
            .iter()
            .find(|window| Some(window.hwnd) == frontmost)
            .cloned()
            .into_iter()
            .collect(),
    };
    let targets = hung_first_order(targets);
    let effects = plan_effects(action, &targets);
    QuitOutcome {
        action,
        targets,
        effects,
        dry_run: zug_platform::dry_run_enabled(),
    }
}

/// Record `effects` (dry-run log when gated) or perform them
/// (real run), returning the outcome. The native calls are only
/// ever reached when [`zug_platform::dry_run_enabled`] is `false`.
fn execute(action: QuitAction, targets: Vec<QuitWindow>, effects: Vec<SideEffect>) -> QuitOutcome {
    if effects.is_empty() {
        return QuitOutcome {
            action,
            targets,
            effects,
            dry_run: zug_platform::dry_run_enabled(),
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
        // `skip_if_dry_run` recorded the first intent; record the
        // rest so lab asserts see the whole plan.
        for effect in effects.iter().skip(1) {
            zug_platform::log().record_intent(effect.api.clone(), effect.detail.clone());
        }
        return QuitOutcome {
            action,
            targets,
            effects,
            dry_run: true,
        };
    }
    // Real run: perform the native calls, then record for `applied`.
    perform_native(action, &targets);
    for effect in &effects {
        applied().record(effect.api.clone(), effect.detail.clone());
    }
    QuitOutcome {
        action,
        targets,
        effects,
        dry_run: false,
    }
}

/// Quit `windows` according to `action` and `frontmost`. Tests
/// pass synthetic windows and run under dry-run, so nothing real
/// is closed or killed.
pub fn quit_with(
    windows: &[QuitWindow],
    frontmost: Option<isize>,
    action: QuitAction,
) -> QuitOutcome {
    let planned = plan_quit(windows, frontmost, action);
    execute(
        planned.action,
        planned.targets.clone(),
        planned.effects.clone(),
    )
}

/// Whether `hwnd` is a hung window (`IsHungAppWindow` on
/// Windows). Dry-run/lab records the intent and returns `false`.
pub fn is_hung(hwnd: isize) -> bool {
    if skip_if_dry_run("IsHungAppWindow", format!("hwnd=0x{hwnd:X}")) {
        return false;
    }
    is_hung_native(hwnd)
}

/// The process exe path for every running process, via `sysinfo`
/// (`System::refresh_processes` + `Process::exe`). Dry-run/lab
/// records the intent and returns an empty map.
pub fn process_exe_map() -> std::collections::HashMap<u32, String> {
    if skip_if_dry_run("sysinfo::System::refresh_processes", "process exe map") {
        return std::collections::HashMap::new();
    }
    process_exe_map_native()
}

/// Visible top-level windows as quit targets: [`crate::launch::running_windows`]
/// annotated with [`is_hung`](Self::is_hung) and `sysinfo` exe paths
/// where the image path is unknown. Dry-run/lab records the
/// enumeration intents and returns no windows.
pub fn running_quit_windows() -> Vec<QuitWindow> {
    let running = crate::launch::running_windows();
    if running.is_empty() && zug_platform::dry_run_enabled() {
        return Vec::new();
    }
    let exes = process_exe_map();
    running
        .into_iter()
        .map(|window| {
            let mut quit = QuitWindow::from(window);
            quit.hung = is_hung(quit.hwnd);
            if quit.image_path.is_none() {
                quit.image_path = exes.get(&quit.pid).cloned();
            }
            quit
        })
        .collect()
}

#[cfg(not(windows))]
fn is_hung_native(_hwnd: isize) -> bool {
    false
}

#[cfg(not(windows))]
fn process_exe_map_native() -> std::collections::HashMap<u32, String> {
    std::collections::HashMap::new()
}

#[cfg(not(windows))]
fn perform_native(_action: QuitAction, _targets: &[QuitWindow]) {}

#[cfg(windows)]
fn is_hung_native(hwnd: isize) -> bool {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsHungAppWindow};
    unsafe { IsHungAppWindow(HWND(hwnd as *mut _)).as_bool() }
}

#[cfg(windows)]
fn process_exe_map_native() -> std::collections::HashMap<u32, String> {
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, false);
    system
        .processes()
        .iter()
        .filter_map(|(pid, process)| {
            let exe = process.exe()?.to_string_lossy().into_owned();
            (!exe.is_empty()).then_some((pid.as_u32(), exe))
        })
        .collect()
}

#[cfg(windows)]
fn perform_native(action: QuitAction, targets: &[QuitWindow]) {
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE},
    };
    match action {
        QuitAction::QuitAll | QuitAction::QuitAllExceptFrontmost | QuitAction::RestartFrontmost => {
            unsafe {
                for window in targets {
                    let _ = PostMessageW(
                        Some(HWND(window.hwnd as *mut _)),
                        WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            if action == QuitAction::RestartFrontmost {
                if let Some(target) = targets.first().and_then(|w| w.image_path.as_deref()) {
                    shell_execute_open(target);
                }
            }
        }
        QuitAction::ForceQuit => {
            for window in targets {
                // Route the process side effect through
                // zug-platform, whose wrapper is itself dry-run
                // gated (and performs OpenProcess+TerminateProcess
                // for real only outside dry-run).
                let _ = zug_platform::kill_process(window.pid, 1);
            }
        }
    }
}

#[cfg(windows)]
fn shell_execute_open(target: &str) {
    use windows::{
        core::{HSTRING, PCWSTR},
        Win32::{
            Foundation::HWND,
            UI::{
                Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
    };
    let file_h = HSTRING::from(target);
    let verb_h = HSTRING::from("open");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: HWND(std::ptr::null_mut()),
        lpVerb: PCWSTR(verb_h.as_ptr()),
        lpFile: PCWSTR(file_h.as_ptr()),
        lpParameters: PCWSTR(std::ptr::null()),
        lpDirectory: PCWSTR(std::ptr::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = ShellExecuteExW(&mut info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(hwnd: isize, pid: u32, image: &str, hung: bool) -> QuitWindow {
        QuitWindow {
            hwnd,
            pid,
            image_path: Some(image.to_owned()),
            hung,
        }
    }

    fn windows() -> Vec<QuitWindow> {
        vec![
            window(0x100, 11, r"C:\VS\Code.exe", false),
            window(0x200, 22, r"C:\Apps\Hang.exe", true),
            window(0x300, 33, r"C:\Apps\Notes.exe", false),
        ]
    }

    #[test]
    fn quit_all_posts_close_hung_first() {
        let outcome = plan_quit(&windows(), Some(0x200), QuitAction::QuitAll);
        assert_eq!(outcome.targets.len(), 3);
        // The hung window leads the plan; the rest keep input order.
        assert_eq!(outcome.targets[0].hwnd, 0x200);
        assert_eq!(outcome.targets[1].hwnd, 0x100);
        assert_eq!(outcome.effects.len(), 3);
        assert_eq!(outcome.effects[0].api, "PostMessageW");
        assert!(outcome.effects[0].detail.contains("WM_CLOSE"));
        assert!(outcome.effects[0].detail.contains("0x200"));
    }

    #[test]
    fn quit_all_except_frontmost_keeps_foreground() {
        let outcome = plan_quit(&windows(), Some(0x100), QuitAction::QuitAllExceptFrontmost);
        assert_eq!(
            outcome.targets.iter().map(|w| w.hwnd).collect::<Vec<_>>(),
            vec![0x200, 0x300]
        );
        // With no foreground window, everything is quit.
        let outcome = plan_quit(&windows(), None, QuitAction::QuitAllExceptFrontmost);
        assert_eq!(outcome.targets.len(), 3);
    }

    #[test]
    fn restart_frontmost_closes_then_reopens() {
        let outcome = plan_quit(&windows(), Some(0x300), QuitAction::RestartFrontmost);
        assert_eq!(outcome.targets.len(), 1);
        assert_eq!(outcome.targets[0].hwnd, 0x300);
        assert_eq!(outcome.effects.len(), 2);
        assert_eq!(outcome.effects[0].api, "PostMessageW");
        assert_eq!(outcome.effects[1].api, "ShellExecuteExW");
        assert!(outcome.effects[1].detail.contains("Notes.exe"));
        // No foreground window: nothing to restart.
        let outcome = plan_quit(&windows(), None, QuitAction::RestartFrontmost);
        assert!(outcome.targets.is_empty());
        assert!(outcome.effects.is_empty());
    }

    #[test]
    fn force_quit_terminates_hung_first() {
        let outcome = plan_quit(&windows(), Some(0x200), QuitAction::ForceQuit);
        assert_eq!(outcome.targets[0].pid, 22, "hung process first");
        assert_eq!(outcome.effects.len(), 3);
        assert!(outcome.effects.iter().all(|e| e.api == "TerminateProcess"));
        assert!(outcome.effects[0].detail.contains("pid=22"));
        // The hung-window list matches the front of the plan.
        let set = windows();
        let hung = hung_windows(&set);
        assert_eq!(hung.len(), 1);
        assert_eq!(hung[0].hwnd, 0x200);
    }

    #[test]
    fn dry_run_records_intents_and_reaches_no_os() {
        let _guard = crate::DRY_RUN_TEST_LOCK.lock().expect("env lock");
        let prior = std::env::var_os("ZUG_DRY_RUN");
        unsafe {
            std::env::set_var("ZUG_DRY_RUN", "1");
        }
        zug_platform::log().clear();
        let quit = quit_with(&windows(), Some(0x100), QuitAction::QuitAll);
        assert!(quit.dry_run);
        assert_eq!(quit.targets.len(), 3);
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "PostMessageW"));
        zug_platform::log().clear();
        let force = quit_with(&windows(), Some(0x200), QuitAction::ForceQuit);
        assert!(force.dry_run);
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "TerminateProcess"));
        zug_platform::log().clear();
        assert!(running_quit_windows().is_empty());
        assert!(process_exe_map().is_empty());
        assert!(!is_hung(0x200));
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api == "IsHungAppWindow"));
        assert!(zug_platform::log()
            .entries()
            .iter()
            .any(|e| e.api.contains("refresh_processes")));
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
