//! CORE-20 — Win32 Job Object supervisor
//! (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).
//!
//! Extensions and AI run in child processes; the host supervises them through
//! a **Job Object**: when the Zug process dies (or closes the job handle) the
//! OS kills every assigned child, so a crash never orphans an extension host
//! or a provider process. The hotkey thread never blocks on children — the
//! job is fire-and-forget supervision, not a monitored wait.
//!
//! * **Pure plan** ([`job_create_effect`], [`job_assign_effect`],
//!   [`job_close_effect`]): the exact Win32 intents as [`SideEffect`]s.
//! * **Safe wrapper** ([`create_kill_job`], [`assign_pid`]/[`assign_process`],
//!   [`close_job`]): `CreateJobObjectW` (unnamed, `NULL` name so no stray
//!   name-collision) + `SetInformationJobObject(JobObjectExtendedLimitInformation)`
//!   with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (`0x2000`), then
//!   `AssignProcessToJobObject` / `CloseHandle`. In dry-run (which lab mode
//!   always is) the intent is recorded and a deterministic fake handle is
//!   returned, so lab never creates a real job or reaches into real child
//!   processes; real runs call Win32 and record the applied calls.
//!
//! Handles are `isize` (`HANDLE as isize`, `0` = none), matching
//! [`crate::window_lifecycle`] and [`crate::hud`]: `0` never reaches the OS
//! (refused as [`JobMode::Unsupported`] outside dry-run).

use crate::{applied, skip_if_dry_run, SideEffect};

// ── Win32 constants (mirrors `windows::Win32::System::JobObjects`) ──

/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: closing the job (or the host
/// exiting) kills every assigned process.
pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
/// `JobObjectExtendedLimitInformation`: the info class for the kill flag.
pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
/// `PROCESS_SET_QUOTA | PROCESS_TERMINATE`: the rights `AssignProcessToJobObject`
/// needs (matching `crate::kill_process`'s minimum-rights discipline).
pub const ASSIGN_ACCESS: u32 = 0x0100 | 0x0001;

/// Deterministic fake job handle returned in dry-run so the app-layer state
/// machine can be tested end to end without a real job.
pub const DRY_RUN_JOB_HANDLE: isize = 0x5A5A_1001;
/// Deterministic fake "process handle" recorded in dry-run assign intents
/// when the caller assigns by PID (the PID itself is what matters).
pub const DRY_RUN_PROCESS_HANDLE: isize = 0x5A5A_1002;

// ── Evidence ──

/// How a job call was carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobMode {
    /// Dry-run: the intent was logged, no OS call was made.
    DryRun,
    /// Applied: the real Win32 call ran.
    Applied,
    /// Unsupported: null job/process handle, or a non-Windows build outside
    /// dry-run.
    Unsupported,
}

/// Evidence of one Job Object Win32 call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobCall {
    /// The exact call that was (or would be) made.
    pub effect: SideEffect,
    /// Whether it was suppressed, executed, or refused.
    pub mode: JobMode,
    /// `true` when the call succeeded (for dry-run intents, `true` means the
    /// intent was recorded — there is nothing to fail).
    pub ok: bool,
}

impl JobCall {
    /// `true` when this call was a dry-run record.
    pub fn is_dry_run(&self) -> bool {
        self.mode == JobMode::DryRun
    }

    /// `true` when the real Win32 call actually ran.
    pub fn is_applied(&self) -> bool {
        self.mode == JobMode::Applied
    }
}

/// Outcome of [`create_kill_job`]: the job handle plus the call evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobOutcome {
    /// Job handle (`HANDLE as isize`); [`DRY_RUN_JOB_HANDLE`] in dry-run,
    /// `0` when creation was refused/failed.
    pub handle: isize,
    /// The call evidence (empty when creation was refused before any call).
    pub call: Option<JobCall>,
}

impl JobOutcome {
    /// `true` when a usable handle was produced (real or dry-run fake).
    pub fn held(&self) -> bool {
        self.handle != 0
    }
}

fn unsupported(api: impl Into<String>, detail: String) -> JobCall {
    JobCall {
        effect: SideEffect::new(api, detail),
        mode: JobMode::Unsupported,
        ok: false,
    }
}

// ── Pure plan ──

/// The exact `CreateJobObjectW` + `SetInformationJobObject` intent.
pub fn job_create_effect() -> SideEffect {
    SideEffect::new(
        "CreateJobObjectW",
        format!(
            "unnamed; then SetInformationJobObject(JobObjectExtendedLimitInformation limit_flags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE({JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE:#06X}))"
        ),
    )
}

/// The exact `AssignProcessToJobObject` intent for `(job, process)`.
pub fn job_assign_effect(job: isize, process: isize) -> SideEffect {
    SideEffect::new(
        "AssignProcessToJobObject",
        format!("job=0x{job:X} process=0x{process:X}"),
    )
}

/// The exact `AssignProcessToJobObject` intent for a PID assignment
/// (`OpenProcess` + assign + `CloseHandle` of the temporary process handle).
pub fn job_assign_pid_effect(job: isize, pid: u32) -> SideEffect {
    SideEffect::new(
        "AssignProcessToJobObject",
        format!("job=0x{job:X} pid={pid} via OpenProcess access={ASSIGN_ACCESS:#06X}; CloseHandle"),
    )
}

/// The exact `CloseHandle` intent for `job`.
pub fn job_close_effect(job: isize) -> SideEffect {
    SideEffect::new("CloseHandle", format!("job=0x{job:X}"))
}

// ── Wrappers ──

/// Creates the kill-on-close job (unnamed) and sets
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
///
/// Dry-run records the intent and returns [`DRY_RUN_JOB_HANDLE`] with a
/// [`JobMode::DryRun`] call; a real run on Windows creates the job, sets the
/// limit and records the applied call. On failure the outcome carries a
/// [`JobMode::Unsupported`] call and `handle == 0`.
pub fn create_kill_job() -> JobOutcome {
    let effect = job_create_effect();
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return JobOutcome {
            handle: DRY_RUN_JOB_HANDLE,
            call: Some(JobCall {
                effect,
                mode: JobMode::DryRun,
                ok: true,
            }),
        };
    }
    #[cfg(windows)]
    {
        match create_kill_job_windows() {
            Some(handle) => {
                applied().record(effect.api.clone(), effect.detail.clone());
                JobOutcome {
                    handle,
                    call: Some(JobCall {
                        effect,
                        mode: JobMode::Applied,
                        ok: true,
                    }),
                }
            }
            None => JobOutcome {
                handle: 0,
                call: Some(unsupported(
                    effect.api.clone(),
                    "CreateJobObjectW or SetInformationJobObject failed".to_owned(),
                )),
            },
        }
    }
    #[cfg(not(windows))]
    {
        JobOutcome {
            handle: 0,
            call: Some(unsupported(effect.api.clone(), effect.detail.clone())),
        }
    }
}

/// Assigns an already-open process handle (`HANDLE as isize`) to `job`.
///
/// Dry-run records the intent; a real run calls `AssignProcessToJobObject`
/// and records the applied call. Either handle being `0` is refused outside
/// dry-run (in dry-run the intent is still recorded, even for `0`, as an
/// explicit probe — the app layer never passes `0` in practice).
pub fn assign_process(job: isize, process: isize) -> JobCall {
    let effect = job_assign_effect(job, process);
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return JobCall {
            effect,
            mode: JobMode::DryRun,
            ok: true,
        };
    }
    if job == 0 || process == 0 {
        return unsupported(
            effect.api.clone(),
            format!("job=0x{job:X} process=0x{process:X} (null handle)"),
        );
    }
    #[cfg(windows)]
    {
        let ok = assign_process_windows(job, process);
        applied().record(effect.api.clone(), effect.detail.clone());
        JobCall {
            effect,
            mode: JobMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

/// Assigns the process with `pid` to `job` (`OpenProcess` + assign +
/// `CloseHandle` of the temporary handle).
///
/// Dry-run records the intent without opening anything; a real run opens the
/// process with the minimum rights ([`ASSIGN_ACCESS`]), assigns it, closes
/// the temporary handle and records the applied call. `job == 0` is refused
/// outside dry-run; `pid == 0` is refused in every mode (pid `0` names no
/// process).
pub fn assign_pid(job: isize, pid: u32) -> JobCall {
    if pid == 0 {
        return unsupported("AssignProcessToJobObject", "pid=0 (no process)".to_owned());
    }
    let effect = job_assign_pid_effect(job, pid);
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return JobCall {
            effect,
            mode: JobMode::DryRun,
            ok: true,
        };
    }
    if job == 0 {
        return unsupported(
            effect.api.clone(),
            format!("job=0x{job:X} pid={pid} (null job)"),
        );
    }
    #[cfg(windows)]
    {
        let ok = assign_pid_windows(job, pid);
        applied().record(effect.api.clone(), effect.detail.clone());
        JobCall {
            effect,
            mode: JobMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

/// Closes `job` (all assigned children are killed by the OS).
///
/// Dry-run records the intent; a real run calls `CloseHandle` and records
/// the applied call. `job == 0` is refused outside dry-run.
pub fn close_job(job: isize) -> JobCall {
    let effect = job_close_effect(job);
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return JobCall {
            effect,
            mode: JobMode::DryRun,
            ok: true,
        };
    }
    if job == 0 {
        return unsupported(effect.api.clone(), "job=0x0 (no job handle)".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        // SAFETY: `job` was created by `create_kill_job` and is closed once.
        let ok = unsafe { CloseHandle(windows::Win32::Foundation::HANDLE(job as *mut _)) }.is_ok();
        applied().record(effect.api.clone(), effect.detail.clone());
        JobCall {
            effect,
            mode: JobMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

// ── Win32 implementations (windows only) ──

#[cfg(windows)]
fn create_kill_job_windows() -> Option<isize> {
    use windows::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, JOBOBJECT_BASIC_LIMIT_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE as WIN_KILL_FLAG,
    };
    // SAFETY: an unnamed job (`NULL` name) cannot collide with another
    // process's named job.
    let job = unsafe { CreateJobObjectW(None, None) }.ok()?;
    let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: WIN_KILL_FLAG,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `job` is a fresh job handle and `info` outlives the call with
    // the size matching the info class.
    let limited = unsafe {
        windows::Win32::System::JobObjects::SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if limited.is_err() {
        // SAFETY: the job handle was created above and is closed exactly once.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(job);
        }
        return None;
    }
    Some(job.0 as isize)
}

#[cfg(windows)]
fn assign_process_windows(job: isize, process: isize) -> bool {
    use windows::Win32::{
        Foundation::HANDLE,
        System::JobObjects::{AssignProcessToJobObject, JOBOBJECTINFOCLASS},
    };
    let _ = JOBOBJECTINFOCLASS(0);
    // SAFETY: both handles were created by their respective owners and are
    // validated by Win32 for the duration of the call.
    unsafe { AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(process as *mut _)) }.is_ok()
}

#[cfg(windows)]
fn assign_pid_windows(job: isize, pid: u32) -> bool {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
    };
    // SAFETY: `pid` is a process id; the returned handle is owned by us
    // until closed below.
    let process: HANDLE =
        match unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) } {
            Ok(handle) => handle,
            Err(_) => return false,
        };
    let ok = assign_process_windows(job, process.0 as isize);
    // SAFETY: the handle was returned by OpenProcess and is closed once.
    unsafe {
        let _ = CloseHandle(process);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_win32() {
        assert_eq!(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, 0x0000_2000);
        assert_eq!(JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, 9);
        assert_eq!(ASSIGN_ACCESS, 0x0101);
        assert_eq!(DRY_RUN_JOB_HANDLE, 0x5A5A_1001);
        assert_ne!(DRY_RUN_JOB_HANDLE, 0);
        assert_ne!(DRY_RUN_PROCESS_HANDLE, 0);
    }

    #[test]
    fn plan_names_the_exact_job_calls() {
        let create = job_create_effect();
        assert_eq!(create.api, "CreateJobObjectW");
        assert!(create
            .detail
            .contains("JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE(0x2000)"));
        let assign = job_assign_effect(0x1000, 0x2000);
        assert_eq!(assign.api, "AssignProcessToJobObject");
        assert_eq!(
            assign,
            SideEffect::new("AssignProcessToJobObject", "job=0x1000 process=0x2000")
        );
        let by_pid = job_assign_pid_effect(0x1000, 4242);
        assert!(by_pid.detail.contains("job=0x1000"));
        assert!(by_pid.detail.contains("pid=4242"));
        assert!(by_pid.detail.contains("OpenProcess"));
        assert_eq!(
            job_close_effect(0x1000),
            SideEffect::new("CloseHandle", "job=0x1000")
        );
    }

    #[test]
    fn dry_run_records_create_assign_close_without_touching_applied() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        crate::set_lab_mode(true);
        crate::log().clear();
        crate::applied().take();

        let outcome = create_kill_job();
        assert!(outcome.held());
        assert_eq!(outcome.handle, DRY_RUN_JOB_HANDLE);
        let call = outcome.call.expect("create evidence");
        assert_eq!(call.mode, JobMode::DryRun);
        assert!(call.is_dry_run());
        assert!(call.ok);
        assert_eq!(call.effect, job_create_effect());

        let by_handle = assign_process(outcome.handle, 0x2000);
        assert_eq!(by_handle.mode, JobMode::DryRun);
        assert!(by_handle.ok);
        assert_eq!(by_handle.effect, job_assign_effect(outcome.handle, 0x2000));

        let by_pid = assign_pid(outcome.handle, 4242);
        assert_eq!(by_pid.mode, JobMode::DryRun);
        assert!(by_pid.ok);
        assert_eq!(by_pid.effect, job_assign_pid_effect(outcome.handle, 4242));

        let closed = close_job(outcome.handle);
        assert_eq!(closed.mode, JobMode::DryRun);
        assert!(closed.ok);
        assert_eq!(closed.effect, job_close_effect(outcome.handle));

        let entries = crate::log().entries();
        assert_eq!(entries.len(), 4, "{entries:?}");
        assert_eq!(entries[0], job_create_effect());
        assert_eq!(entries[1], job_assign_effect(outcome.handle, 0x2000));
        assert_eq!(entries[2], job_assign_pid_effect(outcome.handle, 4242));
        assert_eq!(entries[3], job_close_effect(outcome.handle));
        assert!(
            crate::applied().is_empty(),
            "lab must never create a real job or touch a real child"
        );

        crate::log().clear();
        crate::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn null_handles_never_reach_the_os() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();

        // Dry-run with null handles still records intents (explicit probes).
        crate::set_lab_mode(true);
        crate::log().clear();
        assert_eq!(assign_process(0, 0x2000).mode, JobMode::DryRun);
        assert_eq!(assign_process(0x1000, 0).mode, JobMode::DryRun);
        assert_eq!(close_job(0).mode, JobMode::DryRun);
        crate::log().clear();

        // pid 0 is refused in every mode (there is no process 0).
        assert_eq!(assign_pid(DRY_RUN_JOB_HANDLE, 0).mode, JobMode::Unsupported);
        assert!(!assign_pid(DRY_RUN_JOB_HANDLE, 0).ok);

        // Outside dry-run null job/process handles are refused.
        crate::set_lab_mode(false);
        if !prior_env && !prior_lab {
            for refused in [
                assign_process(0, 0x2000),
                assign_process(0x1000, 0),
                assign_pid(0, 4242),
                close_job(0),
            ] {
                assert_eq!(refused.mode, JobMode::Unsupported, "{refused:?}");
                assert!(!refused.ok);
            }
        }
        crate::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn outcome_reports_whether_a_handle_was_produced() {
        let ok = JobOutcome {
            handle: DRY_RUN_JOB_HANDLE,
            call: None,
        };
        assert!(ok.held());
        let none = JobOutcome {
            handle: 0,
            call: None,
        };
        assert!(!none.held());
    }
}
