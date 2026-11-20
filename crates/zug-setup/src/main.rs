//! Zero-UAC Windows installer & uninstaller for Zug Launcher (`zug-setup.exe`).
//!
//! Double-clicking `Zug-Setup-v0.1.0-win64.exe`:
//! 1. Stops any running `zug.exe` cleanly so upgrades overwrite smoothly.
//! 2. Extracts `zug.exe`, `zug-indexer.exe`, and `zug.ico` into
//!    `%LOCALAPPDATA%\Programs\Zug\` (no administrator elevation required).
//! 3. Copies itself to `%LOCALAPPDATA%\Programs\Zug\zug-uninstall.exe`.
//! 4. Creates a Start Menu shortcut (`Zug.lnk`) with the real Zug logo.
//! 5. Registers an `Add/Remove Programs` entry under `HKCU\...\Uninstall\Zug`.
//! 6. Prompts whether to start Zug automatically with Windows (`HKCU\...\Run\Zug`).
//! 7. Launches `zug.exe` immediately so `Alt+Space` works right away.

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
        extract_payload, resolve_install_dir, resolve_shortcut_path, SetupArgs, APP_VERSION,
        PAYLOAD_ZIP,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Zug";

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

    fn stop_running_zug() {
        let _ = Command::new("taskkill.exe")
            .args(["/IM", "zug.exe", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        std::thread::sleep(std::time::Duration::from_millis(250));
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
        let res = set_reg_sz(hkey, "Zug", &format!("\"{}\"", zug_exe.display()));
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        res
    }

    fn clear_autostart() {
        let subkey = HSTRING::from(RUN_KEY);
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, None, KEY_SET_VALUE, &mut hkey) }
            .is_ok()
        {
            let name = HSTRING::from("Zug");
            unsafe {
                let _ = RegDeleteValueW(hkey, &name);
                let _ = RegCloseKey(hkey);
            }
        }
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

        stop_running_zug();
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

        let enable_autostart = match args.autostart {
            Some(flag) => flag,
            None if args.silent => false,
            None => ask_yes_no(
                "Zug Launcher Setup",
                "Zug Launcher is installed!\n\nStart Zug automatically when Windows starts?\n(You can change this anytime in Zug Settings.)",
            ),
        };
        if enable_autostart {
            set_autostart(&zug_exe)?;
        }

        let _ = Command::new(&zug_exe).current_dir(&install_dir).spawn();
        Ok(())
    }

    pub fn run_uninstall(args: &SetupArgs) -> io::Result<()> {
        let install_dir = resolve_install_dir(None)?;
        let shortcut = resolve_shortcut_path(None)?;

        stop_running_zug();
        clear_autostart();
        unregister_uninstall();
        let _ = std::fs::remove_file(&shortcut);
        for name in ["zug.exe", "zug-indexer.exe", "zug.ico"] {
            let _ = std::fs::remove_file(install_dir.join(name));
        }

        // Schedule cleanup of the install folder (including zug-uninstall.exe) after exit.
        let dir_str = install_dir.display().to_string();
        let _ = Command::new("cmd.exe")
            .args([
                "/C",
                &format!("ping 127.0.0.1 -n 2 >nul & rmdir /S /Q \"{dir_str}\""),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();

        if !args.silent {
            show_info("Zug Launcher", "Zug Launcher has been uninstalled.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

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
