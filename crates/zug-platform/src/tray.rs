//! CORE-13 — system tray icon wrapper (`Shell_NotifyIconW`).
//!
//! Thin safe layer over `Shell_NotifyIconW` (`Win32_UI_Shell`), following the
//! same contract as [`crate::hud`] and [`crate::window_lifecycle`]:
//!
//! * **Pure plan** ([`tray_add_effect`], [`tray_remove_effect`],
//!   [`tray_modify_effect`]): the exact `Shell_NotifyIconW` intent for one
//!   `(hwnd, uid)` icon, as [`SideEffect`]s. Unit tests assert on these
//!   without a window or a tray.
//! * **Safe wrapper** ([`add_tray_icon`], [`remove_tray_icon`],
//!   [`set_tray_tooltip`]): `NIM_ADD` (with `NIF_MESSAGE | NIF_TIP`, plus
//!   `NIF_ICON` when an `HICON` is supplied) + `NIM_SETVERSION(4)`,
//!   `NIM_DELETE`, `NIM_MODIFY`. In dry-run (which lab mode always is) the
//!   intent is recorded and no icon is created; real runs call Win32 and
//!   record the applied call.
//!
//! The tray icon is owned by the `hwnd` window: the app passes its launcher
//! `HWND` and a per-icon `uid` ([`DEFAULT_TRAY_UID`]). The callback message is
//! [`TRAY_CALLBACK_MESSAGE`] (`WM_USER + 1`); the app's window proc forwards
//! tray clicks to `zug-app::tray`. `hicon == 0` means "no icon handle"
//! (tooltip-only add) — the app supplies the Zug peak glyph; the platform
//! layer never fabricates an icon.

use crate::{applied, skip_if_dry_run, SideEffect};

// ── Win32 constants (mirrors `windows::Win32::UI::Shell` / `WM_USER`) ──

/// `WM_USER`: start of the private callback-message range for the tray icon.
pub const WM_USER: u32 = 0x0400;
/// Callback message the shell posts for tray mouse/keyboard events
/// (`WM_USER + 1`).
pub const TRAY_CALLBACK_MESSAGE: u32 = WM_USER + 1;
/// Default `uID` for the Zug launcher icon (one icon per window).
pub const DEFAULT_TRAY_UID: u32 = 1;
/// `NIM_ADD`: add the icon.
pub const NIM_ADD: u32 = 0;
/// `NIM_MODIFY`: change a setting (`NIF_TIP` tooltip, `NIF_ICON` icon).
pub const NIM_MODIFY: u32 = 1;
/// `NIM_DELETE`: remove the icon.
pub const NIM_DELETE: u32 = 2;
/// `NIM_SETVERSION`: select the `NOTIFYICON_VERSION_4` behaviour.
pub const NIM_SETVERSION: u32 = 4;
/// `NIF_MESSAGE`: receive callback messages.
pub const NIF_MESSAGE: u32 = 0x0000_0001;
/// `NIF_ICON`: carry an `HICON`.
pub const NIF_ICON: u32 = 0x0000_0002;
/// `NIF_TIP`: carry a tooltip string.
pub const NIF_TIP: u32 = 0x0000_0004;
/// `NOTIFYICON_VERSION_4`: modern per-DPI, per-monitor behaviour.
pub const NOTIFYICON_VERSION: u32 = 4;

/// Tooltip shown on hover. Short: the shell truncates at 127 chars.
pub const TRAY_TOOLTIP: &str = "Zug Launcher";

// ── Configuration / evidence ──

/// Everything one tray icon needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayIconConfig {
    /// Window owning the icon (`HWND as isize`; `0` = none).
    pub hwnd: isize,
    /// Icon id inside that window (`uID`).
    pub uid: u32,
    /// Tooltip text (the Zug peak glyph is still the icon; this is the hover copy).
    pub tooltip: String,
    /// `HICON as isize` (`0` = no icon handle, tooltip-only).
    pub hicon: isize,
}

impl TrayIconConfig {
    /// A tooltip-only add for `hwnd` (app supplies the real glyph elsewhere).
    pub fn tooltip_only(hwnd: isize, uid: u32, tooltip: impl Into<String>) -> Self {
        Self {
            hwnd,
            uid,
            tooltip: tooltip.into(),
            hicon: 0,
        }
    }

    /// The launcher's default icon: `TRAY_TOOLTIP` + glyph handle.
    pub fn launcher(hwnd: isize, hicon: isize) -> Self {
        Self {
            hwnd,
            uid: DEFAULT_TRAY_UID,
            tooltip: TRAY_TOOLTIP.to_owned(),
            hicon,
        }
    }
}

/// How a tray call was carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayMode {
    /// Dry-run: the intent was logged, no OS call was made.
    DryRun,
    /// Applied: the real Win32 call ran.
    Applied,
    /// Unsupported: null window handle, or a non-Windows build outside
    /// dry-run.
    Unsupported,
}

/// Evidence of one `Shell_NotifyIconW` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayCall {
    /// The exact call that was (or would be) made.
    pub effect: SideEffect,
    /// Whether it was suppressed, executed, or refused.
    pub mode: TrayMode,
    /// `true` when the call succeeded (for dry-run intents, `true` means the
    /// intent was recorded — there is nothing to fail).
    pub ok: bool,
}

impl TrayCall {
    /// `true` when this call was a dry-run record.
    pub fn is_dry_run(&self) -> bool {
        self.mode == TrayMode::DryRun
    }

    /// `true` when the real Win32 call actually ran.
    pub fn is_applied(&self) -> bool {
        self.mode == TrayMode::Applied
    }
}

fn unsupported(api: impl Into<String>, detail: String) -> TrayCall {
    TrayCall {
        effect: SideEffect::new(api, detail),
        mode: TrayMode::Unsupported,
        ok: false,
    }
}

// ── Pure plan ──

/// The exact `Shell_NotifyIconW` intent for `config`: `NIM_ADD` with
/// `NIF_MESSAGE | NIF_TIP` (+ `NIF_ICON` when `hicon != 0`), then
/// `NIM_SETVERSION(4)`.
pub fn tray_add_effect(config: &TrayIconConfig) -> SideEffect {
    let flags = if config.hicon == 0 {
        "NIF_MESSAGE|NIF_TIP"
    } else {
        "NIF_MESSAGE|NIF_ICON|NIF_TIP"
    };
    let icon = if config.hicon == 0 {
        "none".to_owned()
    } else {
        format!("0x{:X}", config.hicon)
    };
    SideEffect::new(
        "Shell_NotifyIconW",
        format!(
            "hwnd=0x{:X} uID={} op=NIM_ADD flags={} callback=WM_USER+1 icon={icon} tip={:?} then NIM_SETVERSION version={NOTIFYICON_VERSION}",
            config.hwnd, config.uid, flags, config.tooltip
        ),
    )
}

/// The exact `Shell_NotifyIconW(NIM_DELETE)` intent for `(hwnd, uid)`.
pub fn tray_remove_effect(hwnd: isize, uid: u32) -> SideEffect {
    SideEffect::new(
        "Shell_NotifyIconW",
        format!("hwnd=0x{hwnd:X} uID={uid} op=NIM_DELETE"),
    )
}

/// The exact `Shell_NotifyIconW(NIM_MODIFY)` intent for a tooltip change.
pub fn tray_modify_effect(hwnd: isize, uid: u32, tooltip: &str) -> SideEffect {
    SideEffect::new(
        "Shell_NotifyIconW",
        format!("hwnd=0x{hwnd:X} uID={uid} op=NIM_MODIFY flags=NIF_TIP tip={tooltip:?}"),
    )
}

// ── Wrappers ──

/// Adds the tray icon described by `config` (`NIM_ADD` + `NIM_SETVERSION`).
///
/// Dry-run logs the intent and returns [`TrayMode::DryRun`]; a real run on
/// Windows calls `Shell_NotifyIconW` twice (add + set-version) and records
/// the applied call. `hwnd == 0` never reaches the OS: in dry-run the intent
/// is still recorded (explicit probe), outside dry-run it returns
/// [`TrayMode::Unsupported`].
pub fn add_tray_icon(config: &TrayIconConfig) -> TrayCall {
    let effect = tray_add_effect(config);
    // NUL validation runs before the dry-run gate: an invalid tooltip is
    // refused with no log entry in every mode (there is no valid intent).
    if config.tooltip.contains('\0') {
        return unsupported(
            effect.api.clone(),
            "tooltip must not contain NUL".to_owned(),
        );
    }
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return TrayCall {
            effect,
            mode: TrayMode::DryRun,
            ok: true,
        };
    }
    if config.hwnd == 0 {
        return unsupported(effect.api.clone(), "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        let ok = tray_add_windows(config);
        applied().record(effect.api.clone(), effect.detail.clone());
        TrayCall {
            effect,
            mode: TrayMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

/// Removes the tray icon for `(hwnd, uid)` (`NIM_DELETE`).
///
/// Same dry-run/null contract as [`add_tray_icon`]: in dry-run the intent is
/// recorded, never executed.
pub fn remove_tray_icon(hwnd: isize, uid: u32) -> TrayCall {
    let effect = tray_remove_effect(hwnd, uid);
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return TrayCall {
            effect,
            mode: TrayMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported(effect.api.clone(), "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        let ok = tray_remove_windows(hwnd, uid);
        applied().record(effect.api.clone(), effect.detail.clone());
        TrayCall {
            effect,
            mode: TrayMode::Applied,
            ok,
        }
    }
    #[cfg(not(windows))]
    {
        unsupported(effect.api.clone(), effect.detail.clone())
    }
}

/// Updates the tooltip of `(hwnd, uid)` (`NIM_MODIFY | NIF_TIP`).
pub fn set_tray_tooltip(hwnd: isize, uid: u32, tooltip: &str) -> TrayCall {
    let effect = tray_modify_effect(hwnd, uid, tooltip);
    if tooltip.contains('\0') {
        return unsupported(
            effect.api.clone(),
            "tooltip must not contain NUL".to_owned(),
        );
    }
    if skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return TrayCall {
            effect,
            mode: TrayMode::DryRun,
            ok: true,
        };
    }
    if hwnd == 0 {
        return unsupported(effect.api.clone(), "hwnd=0x0 (no window handle)".to_owned());
    }
    #[cfg(windows)]
    {
        let ok = tray_modify_windows(hwnd, uid, tooltip);
        applied().record(effect.api.clone(), effect.detail.clone());
        TrayCall {
            effect,
            mode: TrayMode::Applied,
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
fn tray_add_windows(config: &TrayIconConfig) -> bool {
    use windows::Win32::{
        Foundation::HWND,
        UI::Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_SETVERSION,
            NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
        },
    };
    let hwnd = HWND(config.hwnd as *mut _);
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: config.uid,
        uFlags: NIF_MESSAGE
            | NIF_TIP
            | if config.hicon == 0 {
                windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(0)
            } else {
                NIF_ICON
            },
        uCallbackMessage: TRAY_CALLBACK_MESSAGE,
        hIcon: if config.hicon == 0 {
            Default::default()
        } else {
            windows::Win32::UI::WindowsAndMessaging::HICON(config.hicon as *mut _)
        },
        ..Default::default()
    };
    let tip: Vec<u16> = config.tooltip.encode_utf16().chain([0]).collect();
    for (index, unit) in tip.iter().copied().take(data.szTip.len()).enumerate() {
        data.szTip[index] = unit;
    }
    // SAFETY: `data` is valid out-storage for one NOTIFYICONDATAW and
    // outlives both calls; the handle is validated by Win32.
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data as *const _) }.as_bool();
    if added {
        let mut version = data;
        version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: same struct/handle as above; no other state is read.
        let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &version as *const _) };
    }
    added
}

#[cfg(windows)]
fn tray_remove_windows(hwnd: isize, uid: u32) -> bool {
    use windows::Win32::{
        Foundation::HWND,
        UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW},
    };
    let handle = HWND(hwnd as *mut _);
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: handle,
        uID: uid,
        ..Default::default()
    };
    // SAFETY: `data` outlives the call; the handle is validated by Win32.
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data as *const _) }.as_bool()
}

#[cfg(windows)]
fn tray_modify_windows(hwnd: isize, uid: u32, tooltip: &str) -> bool {
    use windows::Win32::{
        Foundation::HWND,
        UI::Shell::{Shell_NotifyIconW, NIF_TIP, NIM_MODIFY, NOTIFYICONDATAW},
    };
    let handle = HWND(hwnd as *mut _);
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: handle,
        uID: uid,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    let tip: Vec<u16> = tooltip.encode_utf16().chain([0]).collect();
    for (index, unit) in tip.iter().copied().take(data.szTip.len()).enumerate() {
        data.szTip[index] = unit;
    }
    // SAFETY: `data` outlives the call; the handle is validated by Win32.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data as *const _) }.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_win32() {
        assert_eq!(WM_USER, 0x0400);
        assert_eq!(TRAY_CALLBACK_MESSAGE, 0x0401);
        assert_eq!(DEFAULT_TRAY_UID, 1);
        assert_eq!(NIM_ADD, 0);
        assert_eq!(NIM_MODIFY, 1);
        assert_eq!(NIM_DELETE, 2);
        assert_eq!(NIM_SETVERSION, 4);
        assert_eq!(NIF_MESSAGE, 0x0000_0001);
        assert_eq!(NIF_ICON, 0x0000_0002);
        assert_eq!(NIF_TIP, 0x0000_0004);
        assert_eq!(NOTIFYICON_VERSION, 4);
        assert_eq!(TRAY_TOOLTIP, "Zug Launcher");
    }

    #[test]
    fn plan_names_the_exact_shell_calls() {
        let with_icon = TrayIconConfig::launcher(0x1234, 0x5678);
        let effect = tray_add_effect(&with_icon);
        assert_eq!(effect.api, "Shell_NotifyIconW");
        assert!(effect.detail.contains("hwnd=0x1234"));
        assert!(effect.detail.contains("uID=1"));
        assert!(effect.detail.contains("NIM_ADD"));
        assert!(effect.detail.contains("NIF_MESSAGE|NIF_ICON|NIF_TIP"));
        assert!(effect.detail.contains("icon=0x5678"));
        assert!(effect.detail.contains("NIM_SETVERSION version=4"));

        let without_icon = TrayIconConfig::tooltip_only(0x1234, 2, "Zug Launcher");
        let effect = tray_add_effect(&without_icon);
        assert!(effect.detail.contains("NIF_MESSAGE|NIF_TIP"));
        assert!(effect.detail.contains("icon=none"));
        assert!(effect.detail.contains("uID=2"));

        assert_eq!(
            tray_remove_effect(0x1234, 1),
            SideEffect::new("Shell_NotifyIconW", "hwnd=0x1234 uID=1 op=NIM_DELETE")
        );
        assert_eq!(
            tray_modify_effect(0x1234, 1, "Zug Launcher"),
            SideEffect::new(
                "Shell_NotifyIconW",
                "hwnd=0x1234 uID=1 op=NIM_MODIFY flags=NIF_TIP tip=\"Zug Launcher\""
            )
        );
    }

    #[test]
    fn dry_run_records_add_modify_remove_without_touching_applied() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        crate::set_lab_mode(true);
        crate::log().clear();
        crate::applied().take();

        let config = TrayIconConfig::launcher(0x1234, 0x5678);
        let added = add_tray_icon(&config);
        assert_eq!(added.mode, TrayMode::DryRun);
        assert!(added.is_dry_run());
        assert!(added.ok);
        assert_eq!(added.effect, tray_add_effect(&config));

        let modified = set_tray_tooltip(0x1234, 1, "Zug Launcher");
        assert_eq!(modified.mode, TrayMode::DryRun);
        assert!(modified.ok);
        assert_eq!(
            modified.effect,
            tray_modify_effect(0x1234, 1, "Zug Launcher")
        );

        let removed = remove_tray_icon(0x1234, 1);
        assert_eq!(removed.mode, TrayMode::DryRun);
        assert!(removed.ok);
        assert_eq!(removed.effect, tray_remove_effect(0x1234, 1));

        let entries = crate::log().entries();
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert_eq!(entries[0], tray_add_effect(&config));
        assert_eq!(entries[1], tray_modify_effect(0x1234, 1, "Zug Launcher"));
        assert_eq!(entries[2], tray_remove_effect(0x1234, 1));
        assert!(
            crate::applied().is_empty(),
            "lab must never create a real tray icon"
        );

        crate::log().clear();
        crate::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn null_hwnd_never_reaches_the_os() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();

        // Dry-run with a null handle still records an intent (explicit probe).
        crate::set_lab_mode(true);
        crate::log().clear();
        let probe = add_tray_icon(&TrayIconConfig::launcher(0, 0x5678));
        assert_eq!(probe.mode, TrayMode::DryRun);
        assert!(crate::log()
            .entries()
            .iter()
            .any(|e| e.api == "Shell_NotifyIconW" && e.detail.contains("hwnd=0x0")));
        crate::log().clear();

        // Outside dry-run the null handle is refused as Unsupported.
        crate::set_lab_mode(false);
        if !prior_env && !prior_lab {
            for refused in [
                add_tray_icon(&TrayIconConfig::launcher(0, 0x5678)),
                remove_tray_icon(0, 1),
                set_tray_tooltip(0, 1, "Zug Launcher"),
            ] {
                assert_eq!(refused.mode, TrayMode::Unsupported);
                assert!(!refused.ok);
            }
        }
        crate::set_lab_mode(prior_lab && !prior_env);
    }

    #[test]
    fn nul_tooltip_is_refused_before_any_call() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_lab = crate::lab_mode();
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        crate::set_lab_mode(true);
        crate::log().clear();

        let bad = add_tray_icon(&TrayIconConfig {
            hwnd: 0x1234,
            uid: 1,
            tooltip: "bad\0tip".to_owned(),
            hicon: 0,
        });
        assert_eq!(bad.mode, TrayMode::Unsupported);
        assert!(!bad.ok);
        // The NUL check runs before the dry-run record, so nothing is logged.
        assert!(crate::log().is_empty());

        crate::set_lab_mode(prior_lab && !prior_env);
    }
}
