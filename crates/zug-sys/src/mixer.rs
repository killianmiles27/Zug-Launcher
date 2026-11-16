//! SYS-10 Volume Mixer model: per-session volume + mute.
//!
//! [`VolumeMixer`] is the pure, testable model. It holds the live
//! [`MixerSession`]s a shell renders (one row per app/process + system
//! sounds) and mutates them with set/toggle operations that clamp through
//! [`audio::clamp_percent`]. Process matching is case-insensitive
//! (`Arc.exe` matches `arc`).
//!
//! The native half ([`enumerate_sessions_native`] and
//! [`apply_session_native`]) walks the default render endpoint's
//! `IAudioSessionManager2` session enumerator and reads/writes each
//! session's `ISimpleAudioVolume`. It only ever runs outside dry-run —
//! [`crate::exec`] records the `ISimpleAudioVolume` intents in lab
//! (AGENTS.md §2.4, LAB-09).

use crate::audio::{clamp_percent, percent_to_scalar, scalar_to_percent};

/// One mixer session: a process (or System Sounds) on the default output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixerSession {
    /// Process image name (`Arc.exe`), or `System Sounds` for the
    /// system-sounds session (process id 0).
    pub process_name: String,
    /// Owning process id (0 = System Sounds).
    pub process_id: u32,
    /// Master volume `0..=100` percent.
    pub volume_percent: u8,
    /// Whether the session is muted.
    pub muted: bool,
    /// `true` for the System Sounds session.
    pub is_system_sounds: bool,
}

impl MixerSession {
    /// Builds a session, clamping the volume into `0..=100`.
    pub fn new(
        process_name: impl Into<String>,
        process_id: u32,
        volume_percent: i32,
        muted: bool,
    ) -> Self {
        let process_name = process_name.into();
        let is_system_sounds = process_id == 0 || process_name == "System Sounds";
        Self {
            process_name,
            process_id,
            volume_percent: clamp_percent(volume_percent),
            muted,
            is_system_sounds,
        }
    }
}

/// The mixer: all live sessions on the default render endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VolumeMixer {
    sessions: Vec<MixerSession>,
}

impl VolumeMixer {
    /// Builds a mixer from enumerated sessions (volumes clamped).
    pub fn new(sessions: Vec<MixerSession>) -> Self {
        let sessions = sessions
            .into_iter()
            .map(|s| {
                MixerSession::new(
                    s.process_name,
                    s.process_id,
                    i32::from(s.volume_percent),
                    s.muted,
                )
            })
            .collect();
        Self { sessions }
    }

    /// Every session, in enumeration order.
    pub fn sessions(&self) -> &[MixerSession] {
        &self.sessions
    }

    /// Case-insensitive exact name match (`arc` finds `Arc.exe`), falling
    /// back to a suffix match (`arc.exe` finds `Arc.exe`).
    pub fn find(&self, process: &str) -> Option<&MixerSession> {
        self.sessions
            .iter()
            .find(|s| process_matches(&s.process_name, process))
    }

    /// Sets one session's volume. `NotFound` when `process` has no session.
    pub fn set_volume(&mut self, process: &str, percent: u8) -> std::io::Result<()> {
        let session = self
            .sessions
            .iter_mut()
            .find(|s| process_matches(&s.process_name, process))
            .ok_or_else(|| not_found(process))?;
        session.volume_percent = clamp_percent(i32::from(percent));
        Ok(())
    }

    /// Sets one session's mute flag. `NotFound` when `process` has no session.
    pub fn set_muted(&mut self, process: &str, muted: bool) -> std::io::Result<()> {
        let session = self
            .sessions
            .iter_mut()
            .find(|s| process_matches(&s.process_name, process))
            .ok_or_else(|| not_found(process))?;
        session.muted = muted;
        Ok(())
    }

    /// Toggles one session's mute, returning the *new* state.
    pub fn toggle_mute(&mut self, process: &str) -> std::io::Result<bool> {
        let session = self
            .sessions
            .iter_mut()
            .find(|s| process_matches(&s.process_name, process))
            .ok_or_else(|| not_found(process))?;
        session.muted = !session.muted;
        Ok(session.muted)
    }
}

/// Whether one process name matches another under mixer rules.
///
/// Case-insensitive; bare names match `name.exe` too.
pub fn process_matches(stored: &str, needle: &str) -> bool {
    let needle = needle.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    let name = stored.to_ascii_lowercase();
    name == needle || name == format!("{needle}.exe")
}

fn not_found(process: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("no mixer session for {process:?}"),
    )
}

// ---------------------------------------------------------------------------
// Native enumeration / apply (Windows; never reached in dry-run).
// ---------------------------------------------------------------------------

#[cfg(windows)]
pub fn enumerate_sessions_native() -> std::io::Result<Vec<MixerSession>> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = enumerate_sessions_inner();
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn enumerate_sessions_inner() -> std::io::Result<Vec<MixerSession>> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume,
    };

    let device = default_render_device()?;
    // `Activate` is feature-gated off in this workspace; `Interface::cast`
    // is the same QueryInterface (`IID_IAudioSessionManager2`). SAFETY:
    // `device` is a live IMMDevice; cast returns an owned AddRef'd manager.
    let manager: IAudioSessionManager2 = device
        .cast::<IAudioSessionManager2>()
        .map_err(std::io::Error::other)?;
    // SAFETY: `manager` is live; enumerator is an owned AddRef'd interface.
    let enumerator = unsafe { manager.GetSessionEnumerator() }.map_err(std::io::Error::other)?;
    // SAFETY: `enumerator` is live; count is a small u32 read (i32 in COM).
    let count = unsafe { enumerator.GetCount() }.map_err(std::io::Error::other)?;
    let mut sessions = Vec::with_capacity(count.max(0) as usize);
    for index in 0..count {
        // SAFETY: index < count; returns an AddRef'd session control.
        let control = unsafe { enumerator.GetSession(index) }.map_err(std::io::Error::other)?;
        // SAFETY: `control` is live; cast QIs to ISimpleAudioVolume.
        let volume: ISimpleAudioVolume = control
            .cast::<ISimpleAudioVolume>()
            .map_err(std::io::Error::other)?;
        // SAFETY: control/volume are live session interfaces.
        let scalar = unsafe { volume.GetMasterVolume() }.map_err(std::io::Error::other)?;
        // SAFETY: `volume` is live; mute is a bool read.
        let muted = unsafe { volume.GetMute() }.map_err(std::io::Error::other)?;
        // SAFETY: `control` is live; cast QIs to IAudioSessionControl2.
        let control2: IAudioSessionControl2 = control
            .cast::<IAudioSessionControl2>()
            .map_err(std::io::Error::other)?;
        // SAFETY: `control2` is live; pid 0 means System Sounds.
        let process_id = unsafe { control2.GetProcessId() }.unwrap_or(0);
        // SAFETY: `control2` is live; S_OK ⇔ system-sounds session.
        let system_sounds = unsafe { control2.IsSystemSoundsSession() }.is_ok();
        let process_name = if system_sounds || process_id == 0 {
            "System Sounds".to_owned()
        } else {
            process_name_for_pid(process_id).unwrap_or_else(|| format!("<pid {process_id}>"))
        };
        sessions.push(MixerSession::new(
            process_name,
            process_id,
            i32::from(scalar_to_percent(scalar)),
            muted.as_bool(),
        ));
    }
    Ok(sessions)
}

#[cfg(windows)]
fn default_render_device() -> std::io::Result<windows::Win32::Media::Audio::IMMDevice> {
    let enumerator =
        crate::audio::device_enumerator_for(crate::audio::E_RENDER, crate::audio::E_CONSOLE)
            .map_err(std::io::Error::other)?;
    Ok(enumerator)
}

#[cfg(windows)]
fn process_name_for_pid(pid: u32) -> Option<String> {
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: Win32 validates the pid; only a handle is returned on success.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 260];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer`/`len` are valid out-storage; the handle is closed below.
    let queried = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    };
    // SAFETY: `handle` was returned by OpenProcess and is closed exactly
    // once here.
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(handle);
    }
    if queried.is_err() {
        return None;
    }
    let image = String::from_utf16_lossy(&buffer[..len as usize]);
    Some(image.rsplit('\\').next().unwrap_or(&image).to_owned())
}

/// Applies one session's volume + mute to the live OS session.
#[cfg(windows)]
pub fn apply_session_native(session: &MixerSession) -> std::io::Result<()> {
    // Re-resolve the live COM session for the same pid and push the levels.
    let exerciser = live_session_com(session.process_id)?;
    // SAFETY: `exerciser` is a live ISimpleAudioVolume; percent is clamped.
    unsafe {
        exerciser.SetMasterVolume(percent_to_scalar(session.volume_percent), std::ptr::null())
    }
    .map_err(std::io::Error::other)?;
    // SAFETY: `exerciser` is live; flag is the exact mute state to apply.
    unsafe { exerciser.SetMute(session.muted, std::ptr::null()) }.map_err(std::io::Error::other)?;
    Ok(())
}

#[cfg(windows)]
fn live_session_com(
    process_id: u32,
) -> std::io::Result<windows::Win32::Media::Audio::ISimpleAudioVolume> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    // SAFETY: thread-local COM init balanced by `CoUninitialize` below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let result = live_session_com_inner(process_id);
    // SAFETY: balanced with the `CoInitializeEx` above, same thread.
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(windows)]
fn live_session_com_inner(
    process_id: u32,
) -> std::io::Result<windows::Win32::Media::Audio::ISimpleAudioVolume> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{IAudioSessionControl2, ISimpleAudioVolume};

    let device = default_render_device()?;
    // SAFETY: see `enumerate_sessions_inner` — cast QIs the manager.
    let manager: windows::Win32::Media::Audio::IAudioSessionManager2 = device
        .cast::<windows::Win32::Media::Audio::IAudioSessionManager2>()
        .map_err(std::io::Error::other)?;
    // SAFETY: `manager` is live.
    let enumerator = unsafe { manager.GetSessionEnumerator() }.map_err(std::io::Error::other)?;
    // SAFETY: `enumerator` is live.
    let count = unsafe { enumerator.GetCount() }.map_err(std::io::Error::other)?;
    for index in 0..count {
        // SAFETY: index < count.
        let control = unsafe { enumerator.GetSession(index) }.map_err(std::io::Error::other)?;
        // SAFETY: `control` is live; cast QIs to IAudioSessionControl2.
        let control2: IAudioSessionControl2 = control
            .cast::<IAudioSessionControl2>()
            .map_err(std::io::Error::other)?;
        // SAFETY: `control2` is live; pid read is a plain query.
        if unsafe { control2.GetProcessId() }.unwrap_or(0) == process_id {
            // SAFETY: `control` is live; cast QIs to ISimpleAudioVolume.
            return control
                .cast::<ISimpleAudioVolume>()
                .map_err(std::io::Error::other);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("no live mixer session for pid {process_id}"),
    ))
}

#[cfg(not(windows))]
pub fn enumerate_sessions_native() -> std::io::Result<Vec<MixerSession>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(not(windows))]
pub fn apply_session_native(_session: &MixerSession) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Windows only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer() -> VolumeMixer {
        VolumeMixer::new(vec![
            MixerSession::new("Arc.exe", 101, 80, false),
            MixerSession::new("System Sounds", 0, 100, false),
            MixerSession::new("Spotify.exe", 202, 20, true),
        ])
    }

    #[test]
    fn new_clamps_volumes() {
        let session = MixerSession::new("X.exe", 1, 250, false);
        assert_eq!(session.volume_percent, 100);
        assert!(!session.is_system_sounds);
        let sounds = MixerSession::new("System Sounds", 0, 50, false);
        assert!(sounds.is_system_sounds);
    }

    #[test]
    fn find_matches_case_insensitively() {
        let mixer = mixer();
        assert_eq!(mixer.find("arc.exe").map(|s| s.process_id), Some(101));
        assert_eq!(mixer.find("ARC").map(|s| s.process_id), Some(101));
        assert_eq!(mixer.find("spotify").map(|s| s.process_id), Some(202));
        assert_eq!(mixer.find("System Sounds").map(|s| s.process_id), Some(0));
        assert_eq!(mixer.find("notepad.exe"), None);
        assert_eq!(mixer.find(""), None);
        assert_eq!(mixer.find("   "), None);
    }

    #[test]
    fn set_volume_and_mute_round_trip() {
        let mut mixer = mixer();
        mixer.set_volume("arc", 25).unwrap();
        assert_eq!(mixer.find("Arc.exe").unwrap().volume_percent, 25);
        mixer.set_muted("spotify", false).unwrap();
        assert!(!mixer.find("Spotify.exe").unwrap().muted);
        assert!(mixer.toggle_mute("arc").unwrap());
        assert!(!mixer.toggle_mute("ARC.EXE").unwrap());
        // Other sessions are untouched.
        assert_eq!(mixer.find("System Sounds").unwrap().volume_percent, 100);
    }

    #[test]
    fn unknown_process_is_not_found() {
        let mut mixer = mixer();
        assert_eq!(
            mixer.set_volume("notepad.exe", 10).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(
            mixer.set_muted("notepad.exe", true).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(
            mixer.toggle_mute("notepad.exe").unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn empty_mixer_has_no_sessions() {
        let mixer = VolumeMixer::default();
        assert!(mixer.sessions().is_empty());
        assert_eq!(mixer.find("Arc.exe"), None);
    }
}
