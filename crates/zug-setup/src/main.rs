//! Zero-UAC Windows installer & uninstaller for Zug Launcher (`zug-setup.exe`).
//!
//! Double-clicking the Windows installer:
//! 1. Stops any running `zug.exe` cleanly so upgrades overwrite smoothly.
//! 2. Extracts `zug.exe`, `zug-indexer.exe`, and `zug.ico` into
//!    `%LOCALAPPDATA%\Programs\Zug\` (no administrator elevation required).
//! 3. Copies itself to `%LOCALAPPDATA%\Programs\Zug\zug-uninstall.exe`.
//! 4. Creates a Start Menu shortcut (`Zug.lnk`) with the real Zug logo.
//! 5. Registers an `Add/Remove Programs` entry under `HKCU\...\Uninstall\Zug`.
//! 6. Prompts whether to start Zug automatically with Windows (`HKCU\...\Run\Zug`);
//!    an explicit "No" (or `--no-autostart`) clears any existing registration,
//!    including the pre-0.4.0 `ZugLauncher` Run value and logon task.
//! 7. Launches `zug.exe` immediately (with `--show` for interactive installs) so
//!    `Alt+Space` works right away.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[cfg(has_embedded_payload)]
const PAYLOAD_ZIP: &[u8] = include_bytes!(env!("ZUG_SETUP_PAYLOAD_PATH"));

#[cfg(not(has_embedded_payload))]
const PAYLOAD_ZIP: &[u8] = &[];

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Parsed CLI options for `zug-setup.exe`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SetupArgs {
    uninstall: bool,
    silent: bool,
    autostart: Option<bool>,
}

impl SetupArgs {
    fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut parsed = Self {
            uninstall: false,
            silent: false,
            autostart: None,
        };
        for arg in args {
            match arg.as_ref().to_ascii_lowercase().as_str() {
                "--uninstall" | "/uninstall" => parsed.uninstall = true,
                "--silent" | "/s" | "/silent" => parsed.silent = true,
                "--autostart" => parsed.autostart = Some(true),
                "--no-autostart" => parsed.autostart = Some(false),
                _ => {}
            }
        }
        parsed
    }
}

/// Resolves the per-user install directory (`%LOCALAPPDATA%\Programs\Zug`).
fn resolve_install_dir(local_appdata: Option<&Path>) -> io::Result<PathBuf> {
    let base = match local_appdata {
        Some(path) => path.to_path_buf(),
        None => PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is unset"))?,
        ),
    };
    Ok(base.join("Programs").join("Zug"))
}

/// Resolves the Start Menu shortcut path (`%APPDATA%\Microsoft\Windows\Start Menu\Programs\Zug.lnk`).
fn resolve_shortcut_path(appdata: Option<&Path>) -> io::Result<PathBuf> {
    let base = match appdata {
        Some(path) => path.to_path_buf(),
        None => PathBuf::from(
            std::env::var_os("APPDATA")
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is unset"))?,
        ),
    };
    Ok(base
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Zug.lnk"))
}

/// Extracts a zip archive safely into `dest_dir` (rejecting path traversal).
fn extract_payload(zip_bytes: &[u8], dest_dir: &Path) -> io::Result<Vec<PathBuf>> {
    if zip_bytes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "installer has no embedded payload (build via scripts/build-release.ps1)",
        ));
    }
    std::fs::create_dir_all(dest_dir)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    let mut written = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        let Some(rel) = file.enclosed_name() else {
            continue;
        };
        let target = dest_dir.join(rel);
        if file.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::fs::File::create(&target)?;
        io::copy(&mut file, &mut out)?;
        written.push(target);
    }
    Ok(written)
}

/// Image names the installer owns. Both must exit before the payload (or the
/// install folder) can be replaced.
const OWNED_IMAGES: [&str; 2] = ["zug.exe", "zug-indexer.exe"];

/// Run value this installer and Zug itself write (single name since v0.4.0).
const RUN_VALUE_NAME: &str = "Zug";
/// Run value written by Zug ≤ v0.3.0; removed wherever autostart is cleared.
const LEGACY_RUN_VALUE_NAME: &str = "ZugLauncher";
/// Scheduled-task name of the app's "highest privileges" logon option.
const TASK_NAME: &str = "ZugLauncher";

/// What the installer should do with login registration once files are in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutostartAction {
    Enable,
    Clear,
    Preserve,
}

/// Decides the autostart change from the flags and, when interactive, the dialog.
///
/// An explicit `--no-autostart` or a "No" answer must *clear* an existing
/// registration instead of only skipping a write: otherwise a previous install
/// (or the app's own Settings toggle) keeps launching Zug (v0.4.0 C1). A silent
/// install without the flag preserves whatever the user already chose.
fn resolve_autostart_action(args: &SetupArgs, ask: impl FnOnce() -> bool) -> AutostartAction {
    match args.autostart {
        Some(true) => AutostartAction::Enable,
        Some(false) => AutostartAction::Clear,
        None if args.silent => AutostartAction::Preserve,
        None if ask() => AutostartAction::Enable,
        None => AutostartAction::Clear,
    }
}

/// Picks the installer's own processes out of a `PID|ExecutablePath` listing.
///
/// Image names alone cannot tell this install apart from a portable copy, a
/// second install or a developer build, so `taskkill /IM` used to kill the
/// user's *other* Zug copies too. The PID is kept only when its executable is
/// `<install_dir>\zug.exe` or `<install_dir>\zug-indexer.exe` (direct child,
/// case-insensitive), and the installer's own PID is never returned.
fn owned_pids_in(listing: &str, install_dir: &Path) -> Vec<u32> {
    let install = install_dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if install.is_empty() {
        return Vec::new();
    }
    let mut pids = Vec::new();
    for line in listing.lines() {
        let Some((pid, path)) = line.trim().split_once('|') else {
            continue;
        };
        let Ok(pid) = pid.trim().parse::<u32>() else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }
        let path = path.trim().trim_matches('"').to_ascii_lowercase();
        let Some(name) = path.strip_prefix(&install) else {
            continue;
        };
        let Some(name) = name.strip_prefix('\\').or_else(|| name.strip_prefix('/')) else {
            continue;
        };
        if name.contains(['\\', '/']) {
            continue;
        }
        if OWNED_IMAGES.contains(&name) {
            pids.push(pid);
        }
    }
    pids
}

/// Force-stops `pids` and waits for them to exit, failing closed.
///
/// A process that is still alive at the deadline is an `io::Error`, never a
/// warning: continuing would make the caller `File::create` over a locked
/// `zug.exe` and leave a half-old/half-new install directory behind.
fn stop_processes(
    pids: Vec<u32>,
    mut kill: impl FnMut(&[u32]),
    mut alive: impl FnMut(&[u32]) -> Vec<u32>,
    timeout: std::time::Duration,
    poll: std::time::Duration,
) -> io::Result<()> {
    if pids.is_empty() {
        return Ok(());
    }
    kill(&pids);
    let deadline = std::time::Instant::now() + timeout;
    let mut remaining = pids;
    loop {
        remaining = alive(&remaining);
        if remaining.is_empty() {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            let list = remaining
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("Zug is still running (PID {list}); close it and run the installer again"),
            ));
        }
        std::thread::sleep(poll);
    }
}

/// Batch script that retries until the install folder can be deleted.
///
/// The running uninstaller lives inside that folder, so the first `rmdir` calls
/// fail with the image still mapped. The script retries for ~20 s, removes
/// itself from `%TEMP%`, and never shows a console window.
fn directory_removal_script(install_dir: &str) -> String {
    format!(
        "@echo off\r\n\
         setlocal\r\n\
         for /L %%i in (1,1,20) do (\r\n\
         if not exist \"{install_dir}\" goto :done\r\n\
         rmdir /S /Q \"{install_dir}\" 2>nul\r\n\
         if not exist \"{install_dir}\" goto :done\r\n\
         ping -n 2 127.0.0.1 >nul\r\n\
         )\r\n\
         :done\r\n\
         del /F /Q \"%~f0\" >nul 2>nul\r\n"
    )
}

fn main() -> ExitCode {
    let args = SetupArgs::parse(std::env::args().skip(1));
    #[cfg(windows)]
    {
        let result = if args.uninstall {
            win_impl::run_uninstall(&args)
        } else {
            win_impl::run_install(&args)
        };
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                if !args.silent {
                    win_impl::show_error(&format!("Zug Launcher Setup failed:\n\n{err}"));
                } else {
                    eprintln!("zug-setup error: {err}");
                }
                ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        eprintln!("zug-setup is only supported on Windows");
        ExitCode::FAILURE
    }
}

#[cfg(windows)]
mod win_impl {
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    use windows::core::{Interface, HSTRING, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WRITE, REG_DWORD,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO,
    };

    use super::{
        directory_removal_script, extract_payload, owned_pids_in, resolve_autostart_action,
        resolve_install_dir, resolve_shortcut_path, stop_processes, AutostartAction, SetupArgs,
        APP_VERSION, LEGACY_RUN_VALUE_NAME, PAYLOAD_ZIP, RUN_VALUE_NAME, TASK_NAME,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Zug";
    /// How long the installer waits for the owned processes to release their files.
    const EXIT_POLL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
    const EXIT_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

    pub fn show_error(message: &str) {
        let title = HSTRING::from("Zug Launcher Setup");
        let body = HSTRING::from(message);
        unsafe {
            let _ = MessageBoxW(None, &body, &title, MB_OK | MB_ICONERROR);
        }
    }

    fn ask_yes_no(title: &str, body: &str) -> bool {
        let title = HSTRING::from(title);
        let body = HSTRING::from(body);
        unsafe { MessageBoxW(None, &body, &title, MB_YESNO | MB_ICONQUESTION) == IDYES }
    }

    fn show_info(title: &str, body: &str) {
        let title = HSTRING::from(title);
        let body = HSTRING::from(body);
        unsafe {
            let _ = MessageBoxW(None, &body, &title, MB_OK | MB_ICONINFORMATION);
        }
    }

    /// Stops the Zug processes that run *this* install's binaries and waits
    /// (at most 2 s) for them to exit.
    ///
    /// Only the install directory's own `zug.exe` / `zug-indexer.exe` are
    /// killed — a portable copy or a dev build of Zug is none of the
    /// installer's business — and a process that survives the deadline aborts
    /// the install (`Err`) instead of leaving the payload extraction to fail
    /// half-way over a locked binary.
    fn stop_running_zug(install_dir: &Path) -> io::Result<()> {
        let pids = owned_pids_in(&process_listing(), install_dir);
        stop_processes(
            pids,
            |pids| {
                for pid in pids {
                    let _ = Command::new("taskkill.exe")
                        .args(["/PID", &pid.to_string(), "/F"])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output();
                }
            },
            |want| {
                let listing = process_listing();
                owned_pids_in(&listing, install_dir)
                    .into_iter()
                    .filter(|pid| want.contains(pid))
                    .collect()
            },
            EXIT_POLL_TIMEOUT,
            EXIT_POLL_INTERVAL,
        )
    }

    /// `PID|ExecutablePath` for every `zug.exe` / `zug-indexer.exe`.
    ///
    /// `tasklist` reports image names but no path, and the path is exactly
    /// what tells this install's process from a portable or dev copy, so this
    /// is the one place the installer shells out to PowerShell.
    fn process_listing() -> String {
        const SCRIPT: &str = concat!(
            "Get-CimInstance -ClassName Win32_Process -Filter \"Name='zug.exe' OR Name='zug-indexer.exe'\" ",
            "| ForEach-Object { '{0}|{1}' -f $_.ProcessId, $_.ExecutablePath }"
        );
        match Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
            Err(_) => String::new(),
        }
    }

    fn delete_reg_value(hkey: HKEY, name: &str) {
        let name = HSTRING::from(name);
        unsafe {
            let _ = RegDeleteValueW(hkey, &name);
        }
    }

    /// Deletes the app's "highest privileges" logon task, ignoring every failure.
    ///
    /// The task is registered elevated, so a non-elevated installer is refused by
    /// `schtasks`; that is expected for a zero-UAC installer and must never fail
    /// the install or uninstall.
    fn remove_scheduled_task() {
        let _ = Command::new("schtasks.exe")
            .args(["/Delete", "/TN", TASK_NAME, "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }

    fn set_reg_sz(hkey: HKEY, name: &str, value: &str) -> io::Result<()> {
        let name_h = HSTRING::from(name);
        let mut wide: Vec<u16> = value.encode_utf16().collect();
        wide.push(0);
        let bytes =
            unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
        let status = unsafe { RegSetValueExW(hkey, &name_h, None, REG_SZ, Some(bytes)) };
        if status.is_ok() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "RegSetValueExW({name}) failed: {status:?}"
            )))
        }
    }

    fn set_reg_dword(hkey: HKEY, name: &str, value: u32) -> io::Result<()> {
        let name_h = HSTRING::from(name);
        let bytes = value.to_le_bytes();
        let status = unsafe { RegSetValueExW(hkey, &name_h, None, REG_DWORD, Some(&bytes)) };
        if status.is_ok() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "RegSetValueExW({name}) failed: {status:?}"
            )))
        }
    }

    fn set_autostart(zug_exe: &Path) -> io::Result<()> {
        let subkey = HSTRING::from(RUN_KEY);
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &subkey,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if status.is_err() {
            return Err(io::Error::other(format!("RegCreateKeyExW Run: {status:?}")));
        }
        let result = set_reg_sz(hkey, RUN_VALUE_NAME, &format!("\"{}\"", zug_exe.display()));
        // A pre-0.4.0 value must not survive the upgrade: two Run entries start
        // Zug twice at every logon.
        delete_reg_value(hkey, LEGACY_RUN_VALUE_NAME);
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        // The elevated logon task is redundant once the Run entry exists, and a
        // leftover task plus a leftover Run value would double-launch.
        remove_scheduled_task();
        result
    }

    /// Removes every login registration Zug can have created.
    ///
    /// Both Run value names go (installer-era `Zug` and app-era `ZugLauncher`),
    /// and the elevated logon task is deleted best effort.
    fn clear_autostart() {
        let subkey = HSTRING::from(RUN_KEY);
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, None, KEY_SET_VALUE, &mut hkey) }
            .is_ok()
        {
            for name in [RUN_VALUE_NAME, LEGACY_RUN_VALUE_NAME] {
                delete_reg_value(hkey, name);
            }
            unsafe {
                let _ = RegCloseKey(hkey);
            }
        }
        remove_scheduled_task();
    }

    fn register_uninstall(install_dir: &Path, uninstaller: &Path, icon: &Path) -> io::Result<()> {
        let subkey = HSTRING::from(UNINSTALL_KEY);
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &subkey,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
        };
        if status.is_err() {
            return Err(io::Error::other(format!(
                "RegCreateKeyExW Uninstall: {status:?}"
            )));
        }
        let res = (|| {
            set_reg_sz(hkey, "DisplayName", "Zug Launcher")?;
            set_reg_sz(hkey, "DisplayVersion", APP_VERSION)?;
            set_reg_sz(hkey, "Publisher", "Zug")?;
            set_reg_sz(hkey, "InstallLocation", &install_dir.display().to_string())?;
            set_reg_sz(hkey, "DisplayIcon", &icon.display().to_string())?;
            set_reg_sz(
                hkey,
                "UninstallString",
                &format!("\"{}\" --uninstall", uninstaller.display()),
            )?;
            set_reg_dword(hkey, "NoModify", 1)?;
            set_reg_dword(hkey, "NoRepair", 1)?;
            Ok(())
        })();
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        res
    }

    fn unregister_uninstall() {
        let subkey = HSTRING::from(UNINSTALL_KEY);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &subkey);
        }
    }

    fn create_shortcut(
        shortcut: &Path,
        target: &Path,
        icon: &Path,
        work_dir: &Path,
    ) -> io::Result<()> {
        if let Some(parent) = shortcut.parent() {
            std::fs::create_dir_all(parent)?;
        }
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            let result = (|| -> io::Result<()> {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                    .map_err(|err| io::Error::other(err.to_string()))?;
                link.SetPath(&HSTRING::from(target.as_os_str()))
                    .map_err(|err| io::Error::other(err.to_string()))?;
                link.SetWorkingDirectory(&HSTRING::from(work_dir.as_os_str()))
                    .map_err(|err| io::Error::other(err.to_string()))?;
                link.SetDescription(&HSTRING::from("Zug Launcher (Alt+Space)"))
                    .map_err(|err| io::Error::other(err.to_string()))?;
                link.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)
                    .map_err(|err| io::Error::other(err.to_string()))?;
                let persist: IPersistFile = link
                    .cast()
                    .map_err(|err| io::Error::other(err.to_string()))?;
                persist
                    .Save(&HSTRING::from(shortcut.as_os_str()), true)
                    .map_err(|err| io::Error::other(err.to_string()))?;
                Ok(())
            })();
            if should_uninit {
                CoUninitialize();
            }
            result
        }
    }

    pub fn run_install(args: &SetupArgs) -> io::Result<()> {
        let install_dir = resolve_install_dir(None)?;
        let shortcut = resolve_shortcut_path(None)?;

        stop_running_zug(&install_dir)?;
        extract_payload(PAYLOAD_ZIP, &install_dir)?;

        let zug_exe = install_dir.join("zug.exe");
        let zug_ico = install_dir.join("zug.ico");
        let uninstaller = install_dir.join("zug-uninstall.exe");

        if let Ok(current_exe) = std::env::current_exe() {
            if current_exe != uninstaller {
                let _ = std::fs::copy(&current_exe, &uninstaller);
            }
        }

        create_shortcut(&shortcut, &zug_exe, &zug_ico, &install_dir)?;
        register_uninstall(&install_dir, &uninstaller, &zug_ico)?;

        let action = resolve_autostart_action(args, || {
            ask_yes_no(
                "Zug Launcher Setup",
                "Zug Launcher is installed!\n\nStart Zug automatically when Windows starts?\n(You can change this anytime in Zug Settings.)",
            )
        });
        match action {
            AutostartAction::Enable => set_autostart(&zug_exe)?,
            AutostartAction::Clear => clear_autostart(),
            AutostartAction::Preserve => {}
        }

        // `CREATE_NO_WINDOW` keeps a debug (console-subsystem) build from opening a
        // terminal, and an interactive install opens the launcher once so the user
        // immediately sees what was installed.
        let mut launch = Command::new(&zug_exe);
        launch
            .current_dir(&install_dir)
            .creation_flags(CREATE_NO_WINDOW);
        if !args.silent {
            launch.arg("--show");
        }
        let _ = launch.spawn();
        Ok(())
    }

    pub fn run_uninstall(args: &SetupArgs) -> io::Result<()> {
        let install_dir = resolve_install_dir(None)?;
        let shortcut = resolve_shortcut_path(None)?;

        stop_running_zug(&install_dir)?;
        clear_autostart();
        unregister_uninstall();
        let _ = std::fs::remove_file(&shortcut);
        for name in ["zug.exe", "zug-indexer.exe", "zug.ico"] {
            let _ = std::fs::remove_file(install_dir.join(name));
        }

        if !args.silent {
            show_info("Zug Launcher", "Zug Launcher has been uninstalled.");
        }
        // Schedule the folder cleanup last: the running uninstaller lives inside
        // it, so the retry loop can only succeed after this process exits, and an
        // open dialog must not eat the retry window.
        schedule_directory_removal(&install_dir);
        Ok(())
    }

    /// Starts a hidden `cmd.exe` that retries deleting the install folder,
    /// including this uninstaller's own image.
    fn schedule_directory_removal(install_dir: &Path) {
        let script_path =
            std::env::temp_dir().join(format!("zug-uninstall-{}.cmd", std::process::id()));
        let script = directory_removal_script(&install_dir.display().to_string());
        if std::fs::write(&script_path, script).is_err() {
            return;
        }
        let _ = Command::new("cmd.exe")
            .args(["/C", &script_path.display().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn explicit_flags_never_prompt() {
        assert_eq!(
            resolve_autostart_action(&SetupArgs::parse(["--autostart"]), || panic!("prompted")),
            AutostartAction::Enable
        );
        assert_eq!(
            resolve_autostart_action(&SetupArgs::parse(["--no-autostart"]), || panic!("prompted")),
            AutostartAction::Clear,
            "an explicit No must clear existing registrations"
        );
        assert_eq!(
            resolve_autostart_action(&SetupArgs::parse(["--silent"]), || panic!("prompted")),
            AutostartAction::Preserve,
            "a silent upgrade without the flag keeps the user's choice"
        );
        assert_eq!(
            resolve_autostart_action(
                &SetupArgs::parse(["--silent", "--no-autostart"]),
                || panic!("prompted")
            ),
            AutostartAction::Clear,
            "--no-autostart wins over the silent default"
        );
    }

    #[test]
    fn interactive_dialog_answer_decides() {
        assert_eq!(
            resolve_autostart_action(&SetupArgs::parse(std::iter::empty::<&str>()), || true),
            AutostartAction::Enable
        );
        assert_eq!(
            resolve_autostart_action(&SetupArgs::parse(std::iter::empty::<&str>()), || false),
            AutostartAction::Clear
        );
    }

    #[test]
    fn only_this_installs_processes_are_stopped() {
        let install = Path::new(r"C:\Users\Demo\AppData\Local\Programs\Zug");
        let listing = "1234|C:\\Users\\Demo\\AppData\\Local\\Programs\\Zug\\zug.exe\r\n\
                       5678|C:\\Users\\Demo\\AppData\\Local\\Programs\\Zug\\zug-indexer.exe\r\n";
        assert_eq!(
            owned_pids_in(listing, install),
            vec![1234, 5678],
            "both owned images of this install must be stopped"
        );
        // Other installs, portable copies and nested binaries are not ours:
        // killing them by image name (`taskkill /IM`) was the bug.
        assert!(owned_pids_in("42|C:\\Tools\\Zug\\zug.exe", install).is_empty());
        assert!(owned_pids_in(
            "42|C:\\Users\\Demo\\AppData\\Local\\Programs\\Zug-old\\zug.exe",
            install
        )
        .is_empty());
        assert!(owned_pids_in(
            "42|C:\\Users\\Demo\\AppData\\Local\\Programs\\Zug\\sub\\zug.exe",
            install
        )
        .is_empty());
        // The installer must never kill itself, nor an unrelated process.
        assert!(owned_pids_in("4321|C:\\...\\zug-setup.exe", install).is_empty());
        assert!(
            owned_pids_in(
                &format!(
                    "{}|C:\\Users\\Demo\\AppData\\Local\\Programs\\Zug\\zug.exe",
                    std::process::id()
                ),
                install
            )
            .is_empty(),
            "never kill our own PID"
        );
        // Non-rows and a missing path never match.
        assert!(owned_pids_in("INFO: No tasks are running which match", install).is_empty());
        assert!(owned_pids_in("99|", install).is_empty());
        // Case-insensitive on both sides.
        assert_eq!(
            owned_pids_in(
                "7|C:\\USERS\\demo\\appdata\\local\\programs\\zug\\ZUG.EXE",
                install
            ),
            vec![7]
        );
    }

    /// A process that outlives the stop deadline aborts the install instead of
    /// letting the payload overwrite a locked binary.
    #[test]
    fn a_process_that_never_exits_fails_closed() {
        let mut killed: Vec<u32> = Vec::new();
        let err = stop_processes(
            vec![42, 43],
            |pids| killed.extend_from_slice(pids),
            |pids| pids.to_vec(),
            std::time::Duration::ZERO,
            std::time::Duration::from_millis(1),
        )
        .expect_err("a surviving process must fail the install");
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert!(err.to_string().contains("42"), "{err}");
        assert_eq!(killed, vec![42, 43], "the PIDs are killed before waiting");

        // Processes that do exit are fine.
        stop_processes(
            vec![1, 2],
            |_| {},
            |_| Vec::new(),
            std::time::Duration::from_millis(50),
            std::time::Duration::from_millis(1),
        )
        .expect("exited processes are not an error");

        // Nothing to stop is not an error either.
        stop_processes(
            Vec::new(),
            |_| panic!("nothing to kill"),
            |_| panic!("nothing to wait for"),
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        )
        .expect("no running Zug is fine");
    }

    #[test]
    fn directory_removal_script_retries_and_self_deletes() {
        let script = directory_removal_script(r"C:\Users\Demo\AppData\Local\Programs\Zug");
        assert!(
            script.contains(r#"rmdir /S /Q "C:\Users\Demo\AppData\Local\Programs\Zug""#),
            "the install folder must be removed: {script}"
        );
        assert!(
            script.contains("for /L %%i in (1,1,20)"),
            "the folder is locked until the uninstaller exits, so retries are required"
        );
        assert!(
            script.contains(r#"del /F /Q "%~f0""#),
            "the temp script must remove itself"
        );
        assert!(!script.contains("@echo on"));
    }

    #[test]
    fn parses_install_and_uninstall_flags() {
        let default = SetupArgs::parse(["--ignored"]);
        assert!(!default.uninstall);
        assert!(!default.silent);
        assert_eq!(default.autostart, None);

        let silent_auto = SetupArgs::parse(["--silent", "--autostart"]);
        assert!(silent_auto.silent);
        assert_eq!(silent_auto.autostart, Some(true));

        let uninstall = SetupArgs::parse(["--uninstall", "/S", "--no-autostart"]);
        assert!(uninstall.uninstall);
        assert!(uninstall.silent);
        assert_eq!(uninstall.autostart, Some(false));
    }

    #[test]
    fn resolves_per_user_install_and_shortcut_paths() {
        let install = resolve_install_dir(Some(Path::new("C:\\Users\\Demo\\AppData\\Local")))
            .expect("install dir");
        assert!(install.ends_with(Path::new("Programs").join("Zug")));

        let shortcut = resolve_shortcut_path(Some(Path::new("C:\\Users\\Demo\\AppData\\Roaming")))
            .expect("shortcut path");
        assert!(shortcut.ends_with(Path::new("Programs").join("Zug.lnk")));
    }

    #[test]
    fn extracts_zip_payload_into_temp_dir() {
        let mut buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            writer.start_file("zug.exe", opts).expect("start file");
            writer.write_all(b"fake-zug-binary").expect("write");
            writer.start_file("zug.ico", opts).expect("start icon");
            writer.write_all(b"fake-icon").expect("write");
            writer.finish().expect("finish");
        }
        let temp = std::env::temp_dir().join(format!("zug-setup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let written = extract_payload(&buf, &temp).expect("extract");
        assert_eq!(written.len(), 2);
        assert_eq!(
            std::fs::read(temp.join("zug.exe")).expect("read"),
            b"fake-zug-binary"
        );
        assert_eq!(
            std::fs::read(temp.join("zug.ico")).expect("read"),
            b"fake-icon"
        );
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn empty_payload_returns_clear_error() {
        let temp = std::env::temp_dir().join("zug-setup-empty-test");
        let err = extract_payload(&[], &temp).expect_err("empty payload fails");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
