//! COM apartment initialization RAII guard.
//!
//! The Radio natives in `wifi`/`bluetooth`/`airplane` need COM
//! initialized on the calling thread before WinRT calls. Blindly
//! calling `CoUninitialize` on drop corrupts the caller's apartment
//! when the thread was already initialized as STA (`S_FALSE` after a
//! prior `CoInitializeEx` we do not own, or `RPC_E_CHANGED_MODE`
//! when the thread is already STA and we asked for MTA). This module
//! owns the apartment only when `CoInitializeEx` returns `S_OK` or
//! `S_FALSE`, never calls `CoUninitialize` on an unowned apartment
//! (`RPC_E_CHANGED_MODE` — the caller keeps ownership), and surfaces
//! any other `HRESULT` as an error.

/// HRESULT values from `CoInitializeEx` (see `winerror.h`).
pub const S_OK_CODE: i32 = 0;
/// `S_FALSE`: COM was already initialized on this thread (owned count
/// incremented by this call).
pub const S_FALSE_CODE: i32 = 1;
/// `RPC_E_CHANGED_MODE`: the thread is already initialized with a
/// different concurrency model (e.g. STA when MTA was requested).
pub const RPC_E_CHANGED_MODE_CODE: i32 = 0x8001_0106u32 as i32;

/// Classification of a `CoInitializeEx` result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComInitOutcome {
    /// `S_OK`/`S_FALSE`: this call owns the apartment and must call
    /// `CoUninitialize` exactly once.
    Owned,
    /// `RPC_E_CHANGED_MODE`: the apartment is owned by the caller.
    /// Must not call `CoUninitialize`.
    NotOwned,
    /// Any other failure.
    Failed,
}

/// Pure classification of a raw `HRESULT` from `CoInitializeEx`.
pub fn classify_hresult(hr: i32) -> ComInitOutcome {
    if hr == S_OK_CODE || hr == S_FALSE_CODE {
        ComInitOutcome::Owned
    } else if hr == RPC_E_CHANGED_MODE_CODE {
        ComInitOutcome::NotOwned
    } else {
        ComInitOutcome::Failed
    }
}

/// Whether the guard must call `CoUninitialize` on drop for this
/// raw `HRESULT` (only when this `CoInitializeEx` acquired the
/// apartment).
pub fn should_uninitialize(hr: i32) -> bool {
    classify_hresult(hr) == ComInitOutcome::Owned
}

/// Non-Windows stub: WinRT/COM are Windows-only, so there is no
/// apartment to own. Kept so callers are cfg-free.
#[cfg(not(windows))]
#[derive(Debug)]
pub struct ComGuard;

#[cfg(not(windows))]
impl ComGuard {
    /// No apartment exists off Windows.
    pub fn enter() -> std::io::Result<Self> {
        Ok(Self)
    }
}

/// Windows guard: acquires the MTA apartment only when owned.
#[cfg(windows)]
#[derive(Debug)]
pub struct ComGuard {
    owned: bool,
}

#[cfg(windows)]
impl ComGuard {
    /// Initializes COM as MTA on this thread.
    ///
    /// - `S_OK`/`S_FALSE` → owned guard (drops with `CoUninitialize`).
    /// - `RPC_E_CHANGED_MODE` → not-owned guard (never uninitializes
    ///   the caller's apartment; WinRT calls proceed on the caller's
    ///   STA and surface their own error if the model is incompatible).
    /// - Any other `HRESULT` → error, and no guard is created.
    pub fn enter() -> std::io::Result<Self> {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        // SAFETY: thread-local COM init; balanced by `CoUninitialize`
        // in `Drop` iff `owned`.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        match classify_hresult(hr.0) {
            ComInitOutcome::Owned => Ok(Self { owned: true }),
            ComInitOutcome::NotOwned => Ok(Self { owned: false }),
            ComInitOutcome::Failed => Err(std::io::Error::other(format!(
                "CoInitializeEx failed 0x{:08X}",
                hr.0 as u32
            ))),
        }
    }

    /// Whether this guard owns the apartment (drops with uninit).
    pub fn owns_apartment(&self) -> bool {
        self.owned
    }
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.owned {
            use windows::Win32::System::Com::CoUninitialize;
            // SAFETY: nested with the successful (owned) `CoInitializeEx`
            // in `enter`, same thread, exactly once.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_requires_s_ok_or_s_false() {
        assert!(should_uninitialize(S_OK_CODE));
        assert!(should_uninitialize(S_FALSE_CODE));
        assert_eq!(classify_hresult(S_OK_CODE), ComInitOutcome::Owned);
        assert_eq!(classify_hresult(S_FALSE_CODE), ComInitOutcome::Owned);
    }

    #[test]
    fn changed_mode_is_never_owned() {
        assert!(!should_uninitialize(RPC_E_CHANGED_MODE_CODE));
        assert_eq!(
            classify_hresult(RPC_E_CHANGED_MODE_CODE),
            ComInitOutcome::NotOwned
        );
    }

    #[test]
    fn other_hresults_are_failures_and_never_owned() {
        // E_FAIL = 0x80004005, E_OUTOFMEMORY = 0x8007000E
        assert_eq!(
            classify_hresult(0x8000_4005u32 as i32),
            ComInitOutcome::Failed
        );
        assert_eq!(
            classify_hresult(0x8007_000Eu32 as i32),
            ComInitOutcome::Failed
        );
        assert!(!should_uninitialize(0x8000_4005u32 as i32));
    }

    #[test]
    fn guard_drop_is_idempotent_and_cheap() {
        // Guard drop semantics: creating and dropping guards repeatedly
        // must not corrupt the thread; on Windows this exercises real
        // CoInitializeEx/CoUninitialize pairing (counts balance), on
        // other platforms it is a no-op. The classification above is the
        // unit-proven part; this test only proves drop does not panic.
        for _ in 0..3 {
            let guard = ComGuard::enter();
            // On Windows enter() can fail only if COM is unavailable;
            // dropping an Err guard is a no-op. We only drop Ok guards.
            if let Ok(guard) = guard {
                drop(guard);
            }
        }
    }
}
