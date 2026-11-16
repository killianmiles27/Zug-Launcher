//! Frame capture protocol (LAB-03).
//!
//! `zugctl shot out.png [--scale 1|2]` asks a lab instance to write a PNG of
//! the last presented frame to `path`. The pipe carries only the request and
//! a small [`ShotResult`]: the app process itself writes the file, because a
//! 750x474 RGBA frame is ~1.4 MB and the pipe is one-JSON-object-per-message.
//!
//! The capture hook (installed by the app, see `zug-app`'s
//! `capture::install_hook`) does the GPU work; this module owns everything
//! else: the request/response shapes, validation, and the registry the pipe
//! thread consults. The hook and the window handle live in a process-global
//! registry because the pipe server thread and the GPUI window attach run in
//! different contexts; both are set once, before `status.json` says `ready`.
//!
//! The window is captured through its own surface, never through the screen:
//! no `PrintWindow`/`BitBlt` of the desktop, no focus change, and occlusion
//! cannot change the pixels. In lab mode the window paints the `window_tint`
//! token as a solid fill, so the PNG is deterministic: nothing behind the
//! window (wallpaper, other apps) can leak into the shot.
//!
//! The token geometry (`[layout] window_width/height`) is mirrored here as
//! [`WINDOW_LOGICAL_WIDTH`]/[`WINDOW_LOGICAL_HEIGHT`]; `zug-ui`'s `Tokens` is
//! the app-side source of truth and the selftest asserts the PNG dimensions
//! against the same numbers.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// Logical window width (`[layout] window_width` in `design-tokens.toml`).
pub const WINDOW_LOGICAL_WIDTH: u32 = 750;
/// Logical window height (`[layout] window_height` in `design-tokens.toml`).
pub const WINDOW_LOGICAL_HEIGHT: u32 = 474;
/// Shot scales `zugctl shot --scale` accepts.
pub const SUPPORTED_SCALES: [u8; 2] = [1, 2];
/// `ShotResult::source` when the frame came from the D3D11 readback.
pub const CAPTURE_SOURCE: &str = "d3d11-graphics-capture";

/// One `shot` request, validated. `path` is already resolved by the caller
/// (see `zugctl`'s working directory); the app writes the PNG there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShotParams {
    pub path: PathBuf,
    pub scale: u8,
}

/// The `shot` reply (small enough for the pipe). `pixel_width`/`pixel_height`
/// are the PNG dimensions (`logical * scale`); `bytes` is the file size the
/// app measured after writing; `source` identifies the readback path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShotResult {
    pub path: String,
    pub scale: u8,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub bytes: u64,
    pub source: String,
}

/// The app-side capture implementation, installed once at lab startup.
pub type CaptureHook =
    Arc<dyn Fn(&ShotParams) -> Result<ShotResult, String> + Send + Sync + 'static>;

struct Registry {
    hook: Option<CaptureHook>,
    window: Option<isize>,
}

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
static REGISTRY_TEST_LOCK: Mutex<()> = Mutex::new(());

fn registry() -> &'static Mutex<Registry> {
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            hook: None,
            window: None,
        })
    })
}

/// Serializes tests that touch the capture registry.
#[doc(hidden)]
pub fn registry_test_lock() -> &'static Mutex<()> {
    &REGISTRY_TEST_LOCK
}

/// Installs the capture hook (called by the app before the pipe is ready).
pub fn install_capture_hook(hook: CaptureHook) {
    registry()
        .lock()
        .expect("capture registry mutex poisoned")
        .hook = Some(hook);
}

/// Records the top-level window capture reads from (set at attach time).
pub fn set_window_handle(hwnd: isize) {
    registry()
        .lock()
        .expect("capture registry mutex poisoned")
        .window = Some(hwnd);
}

/// The recorded window handle, if the lab window has attached yet.
pub fn window_handle() -> Option<isize> {
    registry()
        .lock()
        .expect("capture registry mutex poisoned")
        .window
}

/// Clears the registry (tests only, so one test cannot leak a hook into another).
#[cfg(test)]
pub(crate) fn clear_capture_registry_for_tests() {
    let mut registry = registry().lock().expect("capture registry mutex poisoned");
    registry.hook = None;
    registry.window = None;
}

/// Validates a `--scale` value (only 1 and 2 are supported).
pub fn validate_scale(scale: u8) -> Result<(), String> {
    if SUPPORTED_SCALES.contains(&scale) {
        Ok(())
    } else {
        Err(format!("shot --scale must be 1 or 2 (got {scale})"))
    }
}

/// PNG dimensions for a supported scale (`None` when unsupported).
pub fn output_size(scale: u8) -> Option<(u32, u32)> {
    validate_scale(scale).ok()?;
    let scale = u32::from(scale);
    Some((WINDOW_LOGICAL_WIDTH * scale, WINDOW_LOGICAL_HEIGHT * scale))
}

/// Validates a shot path (must name a PNG file).
pub fn validate_path(path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("shot requires a .png path".to_owned());
    }
    if trimmed.contains('\0') {
        return Err("shot path must not contain NUL".to_owned());
    }
    if !trimmed.to_ascii_lowercase().ends_with(".png") {
        return Err(format!("shot path must end in .png (got {trimmed:?})"));
    }
    Ok(PathBuf::from(trimmed))
}

/// Validates `path`/`scale` and dispatches to the installed hook.
pub fn capture_shot(path: &str, scale: u8) -> Result<ShotResult, String> {
    validate_scale(scale)?;
    let params = ShotParams {
        path: validate_path(path)?,
        scale,
    };
    dispatch_shot(&params)
}

/// Calls the installed hook, or reports that no window/hook is available.
pub fn dispatch_shot(params: &ShotParams) -> Result<ShotResult, String> {
    let hook = registry()
        .lock()
        .expect("capture registry mutex poisoned")
        .hook
        .clone();
    match hook {
        Some(hook) => hook(params),
        None => {
            Err("shot not available: capture hook not installed (lab window not ready?)".to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_scales_one_and_two_are_supported() {
        assert!(validate_scale(1).is_ok());
        assert!(validate_scale(2).is_ok());
        assert!(validate_scale(0).is_err());
        assert!(validate_scale(3).is_err());
        assert!(validate_scale(10).is_err());
        assert_eq!(output_size(1), Some((750, 474)));
        assert_eq!(output_size(2), Some((1500, 948)));
        assert_eq!(output_size(0), None);
        assert_eq!(output_size(3), None);
    }

    #[test]
    fn only_png_paths_are_accepted() {
        assert_eq!(validate_path("out.png"), Ok(PathBuf::from("out.png")));
        assert_eq!(
            validate_path("shots/me.PNG"),
            Ok(PathBuf::from("shots/me.PNG"))
        );
        assert_eq!(
            validate_path("C:\\tmp\\a b.png"),
            Ok(PathBuf::from("C:\\tmp\\a b.png"))
        );
        for path in ["", "   ", "out.jpg", "out", "out.png.bak", "out.png\0x"] {
            assert!(validate_path(path).is_err(), "{path:?} should be rejected");
        }
    }

    #[test]
    fn dispatch_without_a_hook_reports_the_window_not_ready() {
        let _guard = registry_test_lock().lock().expect("test lock");
        clear_capture_registry_for_tests();
        assert_eq!(window_handle(), None);
        let params = ShotParams {
            path: PathBuf::from("out.png"),
            scale: 1,
        };
        let err = dispatch_shot(&params).expect_err("no hook installed");
        assert!(err.contains("not installed"), "{err}");
        // Bad inputs fail before the hook is even consulted.
        assert!(capture_shot("out.jpg", 1).is_err());
        assert!(capture_shot("out.png", 3).is_err());
    }

    #[test]
    fn dispatch_with_a_hook_returns_its_result() {
        let _guard = registry_test_lock().lock().expect("test lock");
        clear_capture_registry_for_tests();
        set_window_handle(0x1234);
        assert_eq!(window_handle(), Some(0x1234));
        install_capture_hook(Arc::new(|params: &ShotParams| {
            Ok(ShotResult {
                path: params.path.display().to_string(),
                scale: params.scale,
                pixel_width: 750,
                pixel_height: 474,
                bytes: 2048,
                source: CAPTURE_SOURCE.to_owned(),
            })
        }));
        let result = capture_shot("out.png", 1).expect("shot with fake hook");
        assert_eq!(result.pixel_width, 750);
        assert_eq!(result.scale, 1);
        assert_eq!(result.source, CAPTURE_SOURCE);
        clear_capture_registry_for_tests();
        assert_eq!(window_handle(), None);
    }
}
