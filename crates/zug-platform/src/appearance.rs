//! CORE-10 — system appearance detection + `WM_SETTINGCHANGE` listener, and the
//! `SPI_GETCLIENTAREAANIMATION` query used by CORE-09.
//!
//! The module is the platform half of "Follow system appearance (dark/light)":
//!
//! * **Registry read** — `AppsUseLightTheme` (`DWORD` under
//!   `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`,
//!   `0` = dark, `1` = light) is the documented source of truth for the
//!   per-user app theme. [`system_is_dark`] reads it through the `windows`
//!   crate and never throws: a missing key or a non-Windows build falls back
//!   to [`DEFAULT_SYSTEM_DARK`] (`true`: Zug renders dark by default).
//! * **Setting-change classification** — [`classify_setting_change`] maps the
//!   raw `WM_SETTINGCHANGE` (`0x001A`) message + `lParam` string to
//!   [`SettingChange::Theme`] only for `ImmersiveColorSet`; every other
//!   broadcast (locale, accessibility, …) is ignored so a theme flip never
//!   re-reads the registry needlessly. [`is_theme_change_message`] is the
//!   raw-handler predicate: the window proc calls it before deciding to
//!   re-query [`system_is_dark`].
//! * **Client-area animations query** — [`client_area_animations_enabled`]
//!   wraps `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)` (`0x1042`)
//!   for the CORE-09 reduced-motion gate. `TRUE` means animations are on
//!   (motion allowed); `FALSE` means the user turned "Show animations in
//!   Windows" off (reduced motion: `zug-app::animations` snaps `t = 1.0`).
//!   It lives here, not in a new file, because it is the same class of
//!   "query a system preference" call and this crate already links
//!   `Win32_UI_WindowsAndMessaging`.
//!
//! **Dry-run** (AGENTS.md §2.4): lab mode and `ZUG_DRY_RUN=1` never touch the
//! registry or the `SystemParametersInfoW` state. [`system_is_dark`] and
//! [`client_area_animations_enabled`] record their query intent through
//! [`crate::skip_if_dry_run`] and return the test override (when set, see
//! [`set_test_override`] / [`set_animations_override`]) or the default, so lab
//! evidence (`zugctl log`, the unit tests) shows the exact refused call.
//! Real runs execute the Win32 read and record it in [`crate::applied`].
//! [`classify_setting_change`] is pure and runs everywhere (no Win32).

use std::sync::Mutex;

use crate::applied;

// ── Registry + message constants (mirrors `windows` / Win32) ──

/// Registry subkey holding `AppsUseLightTheme` (`HKCU\…`).
pub const PERSONALIZE_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
/// Value name: `DWORD` `0` = dark apps, `1` = light apps.
pub const APPS_USE_LIGHT_THEME_VALUE: &str = "AppsUseLightTheme";
/// `WM_SETTINGCHANGE`: broadcast after a system setting (theme, accessibility,
/// locale, …) changed (`lParam` points at the setting name, e.g.
/// `ImmersiveColorSet`).
pub const WM_SETTINGCHANGE: u32 = 0x001A;
/// The `WM_SETTINGCHANGE` setting name for the light/dark theme.
pub const IMMERSIVE_COLOR_SET: &str = "ImmersiveColorSet";
/// `SPI_GETCLIENTAREAANIMATION`: whether client-area animations are shown.
pub const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;

/// Fallback when the registry value is absent or the host is not Windows:
/// Zug renders dark by default (the token file is a dark palette).
pub const DEFAULT_SYSTEM_DARK: bool = true;
/// Fallback when animations are queried off Windows (motion allowed).
pub const DEFAULT_ANIMATIONS_ENABLED: bool = true;

// ── Query results ──

/// Where a queried preference came from (for logs/tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceSource {
    /// Read from the registry / system parameters on this machine.
    System,
    /// Dry-run or non-Windows fallback (no OS read happened).
    Default,
    /// A test override supplied through [`set_test_override`].
    TestOverride,
}

/// One queried system preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemAppearance {
    /// `true` = dark apps (`AppsUseLightTheme == 0`).
    pub dark: bool,
    /// Where the value came from (see [`AppearanceSource`]).
    pub source: AppearanceSource,
}

impl SystemAppearance {
    /// The dry-run/non-Windows default (`dark`).
    pub fn default_dark(dark: bool) -> Self {
        Self {
            dark,
            source: AppearanceSource::Default,
        }
    }

    /// `true` when the system apps theme is light.
    pub fn is_light(&self) -> bool {
        !self.dark
    }
}

/// One queried `SPI_GETCLIENTAREAANIMATION` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimationsPreference {
    /// `true` = animations shown (motion allowed), `false` = reduced motion.
    pub enabled: bool,
    /// Where the value came from (see [`AppearanceSource`]).
    pub source: AppearanceSource,
}

impl AnimationsPreference {
    /// The dry-run/non-Windows default (`enabled`).
    pub fn default_enabled(enabled: bool) -> Self {
        Self {
            enabled,
            source: AppearanceSource::Default,
        }
    }

    /// `true` when motion must be reduced (animations off).
    pub fn is_reduced_motion(&self) -> bool {
        !self.enabled
    }
}

// ── Test overrides ──

static TEST_DARK_OVERRIDE: Mutex<Option<bool>> = Mutex::new(None);
static TEST_ANIMATIONS_OVERRIDE: Mutex<Option<bool>> = Mutex::new(None);

/// Sets a test override for [`system_is_dark`] (`None` clears it).
pub fn set_test_override(dark: Option<bool>) {
    *TEST_DARK_OVERRIDE.lock().expect("test override mutex") = dark;
}

/// The current test override for [`system_is_dark`], if any.
pub fn test_override() -> Option<bool> {
    *TEST_DARK_OVERRIDE.lock().expect("test override mutex")
}

/// Clears the test override for [`system_is_dark`].
pub fn clear_test_override() {
    set_test_override(None);
}

/// Sets a test override for [`client_area_animations_enabled`]
/// (`None` clears it).
pub fn set_animations_override(enabled: Option<bool>) {
    *TEST_ANIMATIONS_OVERRIDE
        .lock()
        .expect("animations override mutex") = enabled;
}

/// The current test override for [`client_area_animations_enabled`], if any.
pub fn animations_override() -> Option<bool> {
    *TEST_ANIMATIONS_OVERRIDE
        .lock()
        .expect("animations override mutex")
}

/// Clears the test override for [`client_area_animations_enabled`].
pub fn clear_animations_override() {
    set_animations_override(None);
}

// ── Setting-change classification (pure) ──

/// What one `WM_SETTINGCHANGE` broadcast means for the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingChange {
    /// `ImmersiveColorSet`: the light/dark theme may have flipped — re-query
    /// [`system_is_dark`] and re-resolve the effective theme.
    Theme,
    /// A different setting changed (locale, accessibility, …): ignore.
    Other,
    /// Not a `WM_SETTINGCHANGE` message at all.
    Ignored,
}

/// Classifies a raw window message + its `lParam` setting name.
///
/// `msg` is the Win32 message id, `param` the `lParam` string the handler
/// extracted (`None` when the message carries no setting name, e.g. a
/// `WM_SETTINGCHANGE` with a null `lParam` — treated as [`SettingChange::Other`]
/// since the name cannot be proven to be the theme).
pub fn classify_setting_change(msg: u32, param: Option<&str>) -> SettingChange {
    if msg != WM_SETTINGCHANGE {
        return SettingChange::Ignored;
    }
    match param {
        Some(name) if name == IMMERSIVE_COLOR_SET => SettingChange::Theme,
        Some(_) | None => SettingChange::Other,
    }
}

/// Raw-handler predicate: `true` only for the theme broadcast.
pub fn is_theme_change_message(msg: u32, param: Option<&str>) -> bool {
    classify_setting_change(msg, param) == SettingChange::Theme
}

/// `true` when a `WM_SETTINGCHANGE` `lParam` names the theme setting.
pub fn is_immersive_color_set(param: Option<&str>) -> bool {
    param == Some(IMMERSIVE_COLOR_SET)
}

/// Whether the application should re-resolve its theme after this broadcast.
pub fn should_requery_theme(msg: u32, param: Option<&str>) -> bool {
    is_theme_change_message(msg, param)
}

// ── Dry-run details (assertion surface) ──

/// The exact registry query [`system_is_dark`] performs.
pub fn system_dark_side_effect() -> crate::SideEffect {
    crate::SideEffect::new(
        "RegQueryValueExW",
        format!(
            "hKey=HKEY_CURRENT_USER subKey={PERSONALIZE_SUBKEY:?} valueName={APPS_USE_LIGHT_THEME_VALUE:?} type=REG_DWORD"
        ),
    )
}

/// The exact `SystemParametersInfoW` query [`client_area_animations_enabled`]
/// performs.
pub fn animations_side_effect() -> crate::SideEffect {
    crate::SideEffect::new(
        "SystemParametersInfoW",
        format!("uiAction=SPI_GETCLIENTAREAANIMATION({SPI_GETCLIENTAREAANIMATION:#06X}) uiParam=0"),
    )
}

// ── Queries ──

/// Whether system apps are dark (`AppsUseLightTheme == 0`).
///
/// Dry-run (lab, `ZUG_DRY_RUN=1`) records the `RegQueryValueExW` intent and
/// returns the test override or [`DEFAULT_SYSTEM_DARK`]; a real Windows run
/// reads the value and records the applied call. A missing key or a
/// non-`DWORD` value also falls back to the default (Zug ships dark).
pub fn system_is_dark() -> SystemAppearance {
    if let Some(dark) = test_override() {
        if crate::dry_run_enabled() {
            crate::log().record(system_dark_side_effect());
            return SystemAppearance {
                dark,
                source: AppearanceSource::TestOverride,
            };
        }
        // Even outside dry-run a test override wins: tests must never depend
        // on the host's real theme.
        return SystemAppearance {
            dark,
            source: AppearanceSource::TestOverride,
        };
    }
    let effect = system_dark_side_effect();
    if crate::skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return SystemAppearance::default_dark(DEFAULT_SYSTEM_DARK);
    }
    #[cfg(windows)]
    {
        match read_apps_use_light_theme() {
            Some(dark) => {
                applied().record(effect.api.clone(), effect.detail.clone());
                SystemAppearance {
                    dark,
                    source: AppearanceSource::System,
                }
            }
            None => SystemAppearance::default_dark(DEFAULT_SYSTEM_DARK),
        }
    }
    #[cfg(not(windows))]
    {
        SystemAppearance::default_dark(DEFAULT_SYSTEM_DARK)
    }
}

/// Whether client-area animations are shown (`SPI_GETCLIENTAREAANIMATION`).
///
/// `enabled == true` means motion is allowed; `false` means reduced motion.
/// Dry-run records the `SystemParametersInfoW` intent and returns the test
/// override or [`DEFAULT_ANIMATIONS_ENABLED`]; a real Windows run queries
/// the flag and records the applied call. A failed query falls back to
/// [`DEFAULT_ANIMATIONS_ENABLED`].
pub fn client_area_animations_enabled() -> AnimationsPreference {
    if let Some(enabled) = animations_override() {
        if crate::dry_run_enabled() {
            crate::log().record(animations_side_effect());
            return AnimationsPreference {
                enabled,
                source: AppearanceSource::TestOverride,
            };
        }
        return AnimationsPreference {
            enabled,
            source: AppearanceSource::TestOverride,
        };
    }
    let effect = animations_side_effect();
    if crate::skip_if_dry_run(effect.api.clone(), effect.detail.clone()) {
        return AnimationsPreference::default_enabled(DEFAULT_ANIMATIONS_ENABLED);
    }
    #[cfg(windows)]
    {
        match read_client_area_animations() {
            Some(enabled) => {
                applied().record(effect.api.clone(), effect.detail.clone());
                AnimationsPreference {
                    enabled,
                    source: AppearanceSource::System,
                }
            }
            None => AnimationsPreference::default_enabled(DEFAULT_ANIMATIONS_ENABLED),
        }
    }
    #[cfg(not(windows))]
    {
        AnimationsPreference::default_enabled(DEFAULT_ANIMATIONS_ENABLED)
    }
}

// ── Win32 reads (windows only) ──

/// Reads `AppsUseLightTheme` (`Some(dark)`), or `None` when unreadable.
#[cfg(windows)]
fn read_apps_use_light_theme() -> Option<bool> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        REG_VALUE_TYPE,
    };

    let subkey: Vec<u16> = PERSONALIZE_SUBKEY.encode_utf16().chain([0]).collect();
    let value_name: Vec<u16> = APPS_USE_LIGHT_THEME_VALUE
        .encode_utf16()
        .chain([0])
        .collect();
    let mut key = HKEY::default();
    // SAFETY: the subkey is terminated and alive for the call; `key` is
    // valid output storage.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened.0 != 0 {
        return None;
    }
    let mut data: u32 = 0;
    let mut data_len = std::mem::size_of::<u32>() as u32;
    let mut value_type = REG_VALUE_TYPE::default();
    // SAFETY: `key` is open, `value_name` is terminated, and `data` /
    // `data_len` / `value_type` are valid output storage.
    let queried = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut data_len),
        )
    };
    // SAFETY: `key` was returned by RegOpenKeyExW and is closed exactly once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    (queried.0 == 0 && data_len == std::mem::size_of::<u32>() as u32).then_some(data == 0)
}

/// Reads `SPI_GETCLIENTAREAANIMATION` (`Some(enabled)`), or `None` when the
/// query fails.
#[cfg(windows)]
fn read_client_area_animations() -> Option<bool> {
    // Declared by hand: the `windows` binding's parameter shape for this
    // `uiAction` differs from the bare `PVOID` SQL the Win32 docs use, and
    // this single call does not justify a feature bump. Same four-argument
    // `u32 -> BOOL` shape the OS has had since Windows 2000.
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(
            ui_action: u32,
            ui_param: u32,
            pv_param: *mut std::ffi::c_void,
            f_win_ini: u32,
        ) -> i32;
    }
    let mut enabled: i32 = 0;
    // SAFETY: `enabled` is valid out-storage for one `BOOL`, outliving the call.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut enabled as *mut i32 as *mut std::ffi::c_void,
            0,
        )
    };
    (ok != 0).then_some(enabled != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn force_dry_run() -> bool {
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let prior_flag = crate::lab_mode() && !prior_env;
        crate::set_lab_mode(true);
        crate::log().clear();
        prior_flag
    }

    fn restore_lab(prior_flag: bool) {
        crate::log().clear();
        crate::set_lab_mode(prior_flag);
        clear_test_override();
        clear_animations_override();
    }

    #[test]
    fn constants_match_win32() {
        assert_eq!(WM_SETTINGCHANGE, 0x001A);
        assert_eq!(IMMERSIVE_COLOR_SET, "ImmersiveColorSet");
        assert_eq!(SPI_GETCLIENTAREAANIMATION, 0x1042);
        assert_eq!(
            PERSONALIZE_SUBKEY,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
        );
        assert_eq!(APPS_USE_LIGHT_THEME_VALUE, "AppsUseLightTheme");
        const { assert!(DEFAULT_SYSTEM_DARK) };
        const { assert!(DEFAULT_ANIMATIONS_ENABLED) };
    }

    #[test]
    fn classify_setting_change_only_fires_for_the_theme_broadcast() {
        assert_eq!(
            classify_setting_change(WM_SETTINGCHANGE, Some("ImmersiveColorSet")),
            SettingChange::Theme
        );
        assert_eq!(
            classify_setting_change(WM_SETTINGCHANGE, Some("ImmersiveColorSet ")),
            SettingChange::Other,
            "exact match only: no trimming"
        );
        assert_eq!(
            classify_setting_change(WM_SETTINGCHANGE, Some("Locale")),
            SettingChange::Other
        );
        assert_eq!(
            classify_setting_change(WM_SETTINGCHANGE, None),
            SettingChange::Other
        );
        assert_eq!(
            classify_setting_change(WM_SETTINGCHANGE, Some("")),
            SettingChange::Other
        );
        // Non-setting-change messages are ignored even with the theme name.
        assert_eq!(
            classify_setting_change(0x000F, Some("ImmersiveColorSet")),
            SettingChange::Ignored
        );
        assert_eq!(classify_setting_change(0, None), SettingChange::Ignored);
        assert!(is_theme_change_message(
            WM_SETTINGCHANGE,
            Some(IMMERSIVE_COLOR_SET)
        ));
        assert!(!is_theme_change_message(WM_SETTINGCHANGE, Some("Locale")));
        assert!(is_immersive_color_set(Some(IMMERSIVE_COLOR_SET)));
        assert!(!is_immersive_color_set(None));
        assert!(should_requery_theme(
            WM_SETTINGCHANGE,
            Some("ImmersiveColorSet")
        ));
        assert!(!should_requery_theme(WM_SETTINGCHANGE, Some("Locale")));
        assert!(!should_requery_theme(0, None));
    }

    #[test]
    fn side_effects_name_the_exact_queries() {
        let registry = system_dark_side_effect();
        assert_eq!(registry.api, "RegQueryValueExW");
        assert!(registry.detail.contains("Themes"));
        assert!(registry.detail.contains("Personalize"));
        assert!(registry.detail.contains("AppsUseLightTheme"));
        assert!(registry.detail.contains("REG_DWORD"));
        let spi = animations_side_effect();
        assert_eq!(spi.api, "SystemParametersInfoW");
        assert!(spi.detail.contains("SPI_GETCLIENTAREAANIMATION(0x1042)"));
    }

    #[test]
    fn dry_run_system_dark_logs_the_query_and_returns_the_default() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior = force_dry_run();
        crate::applied().take();

        let queried = system_is_dark();
        assert_eq!(queried, SystemAppearance::default_dark(DEFAULT_SYSTEM_DARK));
        assert!(queried.dark);
        assert!(!queried.is_light());
        assert_eq!(
            crate::log().entries(),
            vec![system_dark_side_effect()],
            "the refused registry read must be in the dry-run log"
        );
        assert!(
            crate::applied().is_empty(),
            "lab must never touch the real Personalize key"
        );
        restore_lab(prior);
    }

    #[test]
    fn dry_run_animations_logs_the_query_and_defaults_to_enabled() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior = force_dry_run();
        crate::applied().take();

        let queried = client_area_animations_enabled();
        assert_eq!(
            queried,
            AnimationsPreference::default_enabled(DEFAULT_ANIMATIONS_ENABLED)
        );
        assert!(queried.enabled);
        assert!(!queried.is_reduced_motion());
        assert_eq!(crate::log().entries(), vec![animations_side_effect()]);
        assert!(crate::applied().is_empty());
        restore_lab(prior);
    }

    #[test]
    fn test_overrides_win_over_the_default_in_dry_run() {
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior = force_dry_run();

        set_test_override(Some(false));
        let light = system_is_dark();
        assert_eq!(
            light,
            SystemAppearance {
                dark: false,
                source: AppearanceSource::TestOverride,
            }
        );
        assert!(light.is_light());

        set_animations_override(Some(false));
        let reduced = client_area_animations_enabled();
        assert_eq!(
            reduced,
            AnimationsPreference {
                enabled: false,
                source: AppearanceSource::TestOverride,
            }
        );
        assert!(reduced.is_reduced_motion());

        // Clearing restores the defaults.
        clear_test_override();
        clear_animations_override();
        assert_eq!(test_override(), None);
        assert_eq!(animations_override(), None);
        assert_eq!(system_is_dark().dark, DEFAULT_SYSTEM_DARK);
        assert!(client_area_animations_enabled().enabled);
        restore_lab(prior);
    }

    #[test]
    fn test_override_wins_even_outside_dry_run() {
        // Tests must not depend on the host theme/animation flag, so an
        // explicit override beats even a live OS read.
        let _guard = crate::LAB_SWITCH.lock().expect("lab switch mutex");
        let prior_env = std::env::var_os(crate::LAB_ENV).is_some();
        let prior_flag = crate::lab_mode() && !prior_env;
        crate::set_lab_mode(false);
        if !prior_env && !prior_flag {
            set_test_override(Some(false));
            set_animations_override(Some(false));
            let light = system_is_dark();
            assert_eq!(light.source, AppearanceSource::TestOverride);
            assert!(!light.dark);
            let reduced = client_area_animations_enabled();
            assert_eq!(reduced.source, AppearanceSource::TestOverride);
            assert!(!reduced.enabled);
            clear_test_override();
            clear_animations_override();
        }
        crate::set_lab_mode(prior_flag);
        clear_test_override();
        clear_animations_override();
    }
}
