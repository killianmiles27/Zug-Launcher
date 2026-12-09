//! Dictation state and injectable offline transcription pipeline.
use std::collections::VecDeque;
use zug_search::{ItemKind, SearchItem};

#[derive(Default, Debug)]
pub struct PushToTalk {
    pressed: bool,
}
impl PushToTalk {
    /// Returns a transition only when the key actually changes state.
    pub fn key(&mut self, down: bool) -> Option<bool> {
        if self.pressed == down {
            None
        } else {
            self.pressed = down;
            Some(down)
        }
    }
}
pub trait SttBackend {
    fn transcribe(&self, samples: &[f32], sample_rate: u32) -> Result<String, String>;
}
pub struct FakeStt(pub String);
impl SttBackend for FakeStt {
    fn transcribe(&self, _: &[f32], _: u32) -> Result<String, String> {
        Ok(self.0.clone())
    }
}
/// Skip silent buffers before invoking the backend.
pub fn transcribe(
    backend: &impl SttBackend,
    samples: &[f32],
    sample_rate: u32,
    threshold: f32,
) -> Result<Option<String>, String> {
    if sample_rate == 0 {
        return Err("sample rate must be nonzero".into());
    }
    if !samples
        .iter()
        .any(|sample| sample.abs() >= threshold && sample.is_finite())
    {
        return Ok(None);
    }
    backend.transcribe(samples, sample_rate).map(Some)
}
#[derive(Debug)]
pub struct History {
    capacity: usize,
    entries: VecDeque<String>,
}
impl History {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::new(),
        }
    }
    pub fn push(&mut self, text: String) {
        if self.capacity > 0 {
            if self.entries.len() == self.capacity {
                self.entries.pop_front();
            }
            self.entries.push_back(text);
        }
    }
    pub fn entries(&self) -> &VecDeque<String> {
        &self.entries
    }
}
pub fn catalog() -> Vec<SearchItem> {
    [
        (
            "dictate-active",
            "Dictate into Active App",
            vec!["speech", "voice", "paste"],
        ),
        (
            "dictate-note",
            "Dictate to Note",
            vec!["speech", "voice", "note"],
        ),
        (
            "dictation-history",
            "Search Dictation History",
            vec!["speech", "voice", "history"],
        ),
    ]
    .into_iter()
    .map(|(id, title, words)| {
        SearchItem::new(id, title, ItemKind::Command).keywords(words.into_iter().map(str::to_owned))
    })
    .collect()
}
/// Encode mono floating-point samples as a PCM16 WAV file.
fn wav(samples: &[f32], rate: u32) -> Result<Vec<u8>, String> {
    let length = u32::try_from(samples.len())
        .ok()
        .and_then(|n| n.checked_mul(2))
        .ok_or("audio too large")?;
    let byte_rate = rate.checked_mul(2).ok_or("sample rate too large")?;
    let mut out = Vec::with_capacity(length as usize + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(length.checked_add(36).ok_or("audio too large")?).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&length.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes());
    }
    Ok(out)
}

/// OpenAI-compatible audio transcription endpoint; never formats or logs the key.
pub struct OpenAiWhisperHttp {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}
impl SttBackend for OpenAiWhisperHttp {
    fn transcribe(&self, samples: &[f32], sample_rate: u32) -> Result<String, String> {
        let boundary = "zug-audio-boundary-7c45c517";
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n", self.model).into_bytes();
        body.extend(wav(samples, sample_rate)?);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|_| "could not create HTTP client")?;
        let response = client
            .post(format!(
                "{}/audio/transcriptions",
                self.base_url.trim_end_matches('/')
            ))
            .bearer_auth(&self.api_key)
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .map_err(|_| "transcription request failed")?
            .error_for_status()
            .map_err(|_| "transcription server returned an error")?;
        let value: serde_json::Value = response
            .json()
            .map_err(|_| "invalid transcription response")?;
        value
            .get("text")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .ok_or_else(|| "response has no text".into())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: std::path::PathBuf,
    pub args: Vec<std::ffi::OsString>,
}
pub struct WhisperCliBackend {
    pub executable: std::path::PathBuf,
    pub model: std::path::PathBuf,
}
impl WhisperCliBackend {
    pub fn command(&self, audio: &std::path::Path) -> CommandSpec {
        CommandSpec {
            program: self.executable.clone(),
            args: vec![
                "-m".into(),
                self.model.as_os_str().into(),
                "-f".into(),
                audio.as_os_str().into(),
                "-nt".into(),
            ],
        }
    }
}
/// Upper bound for one `whisper-cli` run (model load + transcription).
///
/// A wedged child (bad model file, a driver-level stall) must not hold the
/// dictation worker — and its temp WAV — forever: the child is killed and
/// waited on at this deadline.
pub const WHISPER_CLI_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// `CREATE_NO_WINDOW`: `whisper-cli` is a console program, so without this
/// flag Windows flashes a console window on every dictation.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Longest we sleep between `try_wait` polls while `whisper-cli` runs.
const WHISPER_POLL: std::time::Duration = std::time::Duration::from_millis(20);

impl SttBackend for WhisperCliBackend {
    fn transcribe(&self, samples: &[f32], sample_rate: u32) -> Result<String, String> {
        if zug_platform::skip_if_dry_run("CreateProcessW", "whisper-cli transcription") {
            return Ok(String::new());
        }
        let audio = TempWav::create(&wav(samples, sample_rate)?)?;
        let mut command = whisper_command(&self.command(audio.path()));
        run_bounded(&mut command, WHISPER_CLI_TIMEOUT)
    }
}

/// Temp WAV that deletes itself when the transcription returns.
///
/// The name carries the process id, the nanosecond clock and a
/// process-wide counter, and creation stays `create_new`: two dictations
/// (or a stale file left by a crashed run) never clobber each other, and an
/// `AlreadyExists` advances the counter instead of failing the dictation.
struct TempWav {
    path: std::path::PathBuf,
}

impl TempWav {
    fn create(bytes: &[u8]) -> Result<Self, String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.subsec_nanos())
            .unwrap_or(0);
        let path = create_unique_wav(
            || {
                let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
                std::env::temp_dir().join(format!("zug-dictation-{pid}-{nanos}-{seq}.wav"))
            },
            bytes,
        )?;
        Ok(Self { path })
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TempWav {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Writes `bytes` to the first `candidate()` name that `create_new` accepts.
///
/// `create_new` is what keeps this safe against symlink tricks and against
/// truncating another instance's recording; the retry loop is what keeps a
/// stale name from turning into a failed dictation.
fn create_unique_wav(
    mut candidate: impl FnMut() -> std::path::PathBuf,
    bytes: &[u8],
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    let mut last = String::new();
    for _ in 0..64 {
        let path = candidate();
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(bytes) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("could not write dictation wav: {err}"));
                }
                return Ok(path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                last = err.to_string();
            }
            Err(err) => return Err(format!("could not create dictation wav: {err}")),
        }
    }
    Err(format!("no free dictation wav name: {last}"))
}

/// The `whisper-cli` invocation: hidden console, no inherited stdin, stdout
/// piped for the transcript, stderr discarded (progress spam nobody drains
/// would eventually fill the pipe and stall the child).
fn whisper_command(spec: &CommandSpec) -> std::process::Command {
    use std::process::Stdio;
    let mut command = std::process::Command::new(&spec.program);
    command
        .args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let _ = hide_console(&mut command);
    command
}

/// Applies [`CREATE_NO_WINDOW`] on Windows (no-op elsewhere) and returns the
/// bits applied.
///
/// `std` exposes `creation_flags` but no getter for it, so the return value is
/// the seam a test can assert the exact flag on.
fn hide_console(command: &mut std::process::Command) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
        CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    {
        let _ = command;
        0
    }
}

/// Runs `command` to completion or kills it at `timeout`, returning its
/// trimmed stdout.
///
/// Stdout is drained on its own thread so a transcript larger than the pipe
/// buffer cannot deadlock the child (and make the deadline meaningless).
/// The success path joins that thread and `wait`s on the child, so no process
/// handle, and no lock on the temp WAV, outlives a run; the timeout path kills
/// and `wait`s the child — releasing the WAV — and detaches the reader.
fn run_bounded(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Result<String, String> {
    use std::io::Read;
    // Piped here rather than by the caller: the drain thread below is the
    // only reason the deadline cannot be beaten by a full pipe.
    command.stdout(std::process::Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|err| format!("could not start whisper-cli: {err}"))?;
    let reader = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = pipe.read_to_string(&mut text);
            text
        })
    });
    let stop = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(err) => {
                stop(&mut child);
                // The reader is *detached*, never joined, on a failure path:
                // a grandchild can hold the pipe open long after the child we
                // killed is gone, and joining would re-introduce the wait the
                // deadline exists to prevent.
                drop(reader);
                return Err(format!("whisper-cli wait failed: {err}"));
            }
        }
        if std::time::Instant::now() >= deadline {
            stop(&mut child);
            drop(reader);
            return Err(format!(
                "whisper-cli timed out after {}s and was killed",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(WHISPER_POLL);
    };
    let text = reader
        .map(|reader| reader.join().unwrap_or_default())
        .unwrap_or_default();
    if !status.success() {
        return Err(match status.code() {
            Some(code) => format!("whisper-cli exited with code {code}"),
            None => "whisper-cli was terminated".to_owned(),
        });
    }
    Ok(text.trim().to_owned())
}
/// Store the transcription through the notes subsystem.
pub fn save_to_note(
    store: &mut crate::notes::NoteStore,
    name: &str,
    text: &str,
) -> Result<crate::notes::Note, String> {
    store.write(name, text)
}

/// Capture a bounded interval of default-device audio, returning mono samples.
/// Lab mode records intent and never opens the microphone.
pub fn capture_wasapi(duration: std::time::Duration) -> Result<(Vec<f32>, u32), String> {
    if zug_platform::skip_if_dry_run(
        "WASAPI capture",
        "IMMDeviceEnumerator IAudioClient IAudioCaptureClient",
    ) {
        return Ok((Vec::new(), 0));
    }
    #[cfg(windows)]
    {
        capture_windows(duration)
    }
    #[cfg(not(windows))]
    {
        let _ = duration;
        Err("WASAPI requires Windows".into())
    }
}
#[cfg(windows)]
fn capture_windows(duration: std::time::Duration) -> Result<(Vec<f32>, u32), String> {
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Media::Audio::{
        eCapture, eConsole, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };
    struct ComGuard {
        should_uninit: bool,
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: balances the `S_OK`/`S_FALSE` `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() }
            }
        }
    }
    // SAFETY: initializes COM for this thread; `RPC_E_CHANGED_MODE` reuses
    // the caller's apartment without incrementing the init count.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = if hr.is_ok() {
        ComGuard {
            should_uninit: true,
        }
    } else if hr == RPC_E_CHANGED_MODE {
        ComGuard {
            should_uninit: false,
        }
    } else {
        return Err(windows::core::Error::from(hr).to_string());
    };
    // SAFETY: all interfaces and mix format originate from WASAPI and are used on this thread.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map_err(|e| e.to_string())?;
        let client: IAudioClient = {
            use windows::core::Interface;
            #[repr(C)]
            struct DeviceVtable {
                base: windows::core::IUnknown_Vtbl,
                activate: unsafe extern "system" fn(
                    *mut std::ffi::c_void,
                    *const windows::core::GUID,
                    windows::Win32::System::Com::CLSCTX,
                    *const std::ffi::c_void,
                    *mut *mut std::ffi::c_void,
                ) -> windows::core::HRESULT,
            }
            let raw = device.as_raw();
            let vtable = *(raw as *const *const DeviceVtable);
            let mut result = std::ptr::null_mut();
            ((*vtable).activate)(
                raw,
                &IAudioClient::IID,
                CLSCTX_ALL,
                std::ptr::null(),
                &mut result,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            IAudioClient::from_raw(result)
        };
        let format = client.GetMixFormat().map_err(|e| e.to_string())?;
        if format.is_null() {
            return Err("missing WASAPI format".into());
        }
        let wave = std::ptr::read_unaligned(format);
        let float_format = wave.wFormatTag == 3
            || (wave.wFormatTag == 0xfffe
                && wave.cbSize >= 22
                && std::ptr::read_unaligned((format as *const u8).add(24).cast::<u32>()) == 3);
        let initialized =
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None);
        CoTaskMemFree(Some(format.cast()));
        initialized.map_err(|e| e.to_string())?;
        let channels = wave.nChannels as usize;
        let bits = wave.wBitsPerSample;

        let rate = wave.nSamplesPerSec;
        if channels == 0 || bits != 32 || !float_format {
            return Err("unsupported WASAPI mix format (requires 32-bit float)".into());
        }
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
        client.Start().map_err(|e| e.to_string())?;
        struct Stop<'a>(&'a IAudioClient);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                unsafe {
                    let _ = self.0.Stop();
                }
            }
        }
        let _stop = Stop(&client);
        let until = std::time::Instant::now() + duration;
        let mut samples = Vec::new();
        while std::time::Instant::now() < until {
            while capture.GetNextPacketSize().map_err(|e| e.to_string())? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0;
                let mut flags = 0;
                capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(|e| e.to_string())?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    samples.resize(samples.len() + frames as usize, 0.0);
                } else if !data.is_null() {
                    let input =
                        std::slice::from_raw_parts(data.cast::<f32>(), frames as usize * channels);
                    for frame in input.chunks_exact(channels) {
                        samples.push(frame.iter().sum::<f32>() / channels as f32);
                    }
                }
                capture.ReleaseBuffer(frames).map_err(|e| e.to_string())?;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok((samples, rate))
    }
}
/// Paste using an injected clipboard implementation and the prior foreground window.
pub fn paste_into_active(
    clipboard: &dyn crate::selection::Clipboard,
    hwnd: isize,
    text: &str,
) -> Result<(), String> {
    if zug_platform::skip_if_dry_run("ClipboardWrite", "dictation text") {
        let restored = zug_platform::restore_focus::restore_previous_foreground(hwnd);
        if !restored.restored {
            return Err("could not restore focus".into());
        }
        return if zug_platform::restore_focus::inject_paste_chord().ok {
            Ok(())
        } else {
            Err("paste failed".into())
        };
    }
    clipboard.write(text);
    if !zug_platform::restore_focus::restore_previous_foreground(hwnd).restored {
        return Err("could not restore focus".into());
    }
    if zug_platform::restore_focus::inject_paste_chord().ok {
        Ok(())
    } else {
        Err("paste failed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_pipeline_and_ring() {
        let mut key = PushToTalk::default();
        assert_eq!(key.key(true), Some(true));
        assert_eq!(key.key(true), None);
        assert_eq!(key.key(false), Some(false));
        let fake = FakeStt("hello".into());
        assert_eq!(transcribe(&fake, &[0.0], 16000, 0.1).unwrap(), None);
        let text = transcribe(&fake, &[0.5], 16000, 0.1).unwrap().unwrap();
        let mut history = History::new(1);
        history.push("old".into());
        history.push(text);
        assert_eq!(history.entries()[0], "hello");
    }

    #[test]
    fn dry_run_capture_whisper_cli_paste_and_note_are_safe() {
        // Shares the crate-wide lock with the other tests that clear the
        // dry-run log / flip process-wide lab mode (crate::run::RUN_SWITCH).
        let _guard = crate::run::RUN_SWITCH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev = zug_platform::lab_mode();
        zug_platform::set_lab_mode(true);
        zug_platform::log().clear();

        let captured = capture_wasapi(std::time::Duration::from_millis(50)).unwrap();
        assert_eq!(captured, (Vec::new(), 0));

        let cli = WhisperCliBackend {
            executable: std::path::PathBuf::from("whisper-cli.exe"),
            model: std::path::PathBuf::from("ggml-base.en.bin"),
        };
        assert_eq!(
            cli.command(std::path::Path::new("clip.wav")).program,
            cli.executable
        );
        assert_eq!(cli.transcribe(&[0.25, -0.25], 16_000).unwrap(), "");

        struct DummyClip;
        impl crate::selection::Clipboard for DummyClip {
            fn read(&self) -> String {
                String::new()
            }
            fn write(&self, _: &str) {}
        }
        assert!(paste_into_active(&DummyClip, 0x1234, "dictated text").is_ok());

        let entries = zug_platform::log().entries();
        assert!(entries.iter().any(|e| e.api == "WASAPI capture"));
        assert!(entries.iter().any(|e| e.api == "CreateProcessW"));
        assert!(entries.iter().any(|e| e.api == "ClipboardWrite"));
        assert!(entries.iter().any(|e| e.api == "SetForegroundWindow"));
        assert!(entries.iter().any(|e| e.api == "SendInput"));

        let mut notes = crate::notes::NoteStore::new("Voice Notes");
        let note = save_to_note(&mut notes, "voice-note.md", "remember tests").unwrap();
        assert_eq!(note.body, "remember tests");

        assert_eq!(catalog().len(), 3);
        let bytes = wav(&[0.5, -0.5], 16_000).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(bytes.len(), 48);

        zug_platform::log().clear();
        zug_platform::set_lab_mode(prev);
    }

    #[test]
    fn stale_wav_name_is_advanced_and_temp_file_is_removed() {
        let dir = std::env::temp_dir().join(format!("zug-dictation-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A stale file from a crashed run occupies the first candidate name.
        let stale = dir.join("clip-0.wav");
        std::fs::write(&stale, b"stale").unwrap();
        let mut seq = 0u32;
        let path = create_unique_wav(
            || {
                let path = dir.join(format!("clip-{seq}.wav"));
                seq += 1;
                path
            },
            &[1, 2, 3, 4],
        )
        .expect("collision must retry, not fail");
        assert_eq!(path.file_name().unwrap(), "clip-1.wav");
        assert_eq!(std::fs::read(&path).unwrap(), vec![1, 2, 3, 4]);
        // The stale file is left untouched, not truncated.
        assert_eq!(std::fs::read(&stale).unwrap(), b"stale");
        // The guard owns cleanup: dropping the WAV removes the file.
        let guard = TempWav { path: path.clone() };
        assert_eq!(guard.path(), path.as_path());
        drop(guard);
        assert!(!path.exists());
        let _ = std::fs::remove_file(&stale);
        let _ = std::fs::remove_dir(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn whisper_cli_runs_hidden_and_is_killed_at_its_deadline() {
        let spec = CommandSpec {
            program: std::path::PathBuf::from(r"C:\tools\whisper-cli.exe"),
            args: vec!["-m".into(), "ggml-base.en.bin".into(), "-nt".into()],
        };
        let command = whisper_command(&spec);
        // The documented `CREATE_NO_WINDOW` bit (0x0800_0000) is what keeps a
        // console program from flashing a window on every dictation.
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
        let mut probe = std::process::Command::new("cmd");
        assert_eq!(hide_console(&mut probe), CREATE_NO_WINDOW);
        assert_eq!(command.get_program(), spec.program.as_os_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            spec.args
                .iter()
                .map(std::ffi::OsString::as_os_str)
                .collect::<Vec<_>>()
        );

        // A child that outlives its bound is killed instead of waited on
        // forever: `ping` blocks for ~19 s, the deadline is 400 ms.
        let mut slow = std::process::Command::new("cmd");
        slow.args(["/C", "ping -n 20 127.0.0.1"]);
        let started = std::time::Instant::now();
        let err = run_bounded(&mut slow, std::time::Duration::from_millis(400))
            .expect_err("the deadline must kill the child");
        assert!(err.contains("timed out"), "{err}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "the kill must not wait for the child: {:?}",
            started.elapsed()
        );
    }

    #[cfg(windows)]
    #[test]
    fn bounded_run_returns_trimmed_stdout_and_reports_bad_exit_codes() {
        let mut ok = std::process::Command::new("cmd");
        ok.args(["/C", "echo   dictated text  "]);
        assert_eq!(
            run_bounded(&mut ok, std::time::Duration::from_secs(30)).unwrap(),
            "dictated text"
        );
        let mut bad = std::process::Command::new("cmd");
        bad.args(["/C", "exit 3"]);
        let err = run_bounded(&mut bad, std::time::Duration::from_secs(30)).unwrap_err();
        assert!(err.contains("code 3"), "{err}");
    }
}
