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
impl SttBackend for WhisperCliBackend {
    fn transcribe(&self, samples: &[f32], sample_rate: u32) -> Result<String, String> {
        if zug_platform::skip_if_dry_run("CreateProcessW", "whisper-cli transcription") {
            return Ok(String::new());
        }
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "zug-dictation-{}-{:?}.wav",
            std::process::id(),
            std::thread::current().id()
        ));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let guard = Cleanup(path);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&guard.0)
            .map_err(|e| e.to_string())?;
        file.write_all(&wav(samples, sample_rate)?)
            .map_err(|e| e.to_string())?;
        drop(file);
        let command = self.command(&guard.0);
        let output = std::process::Command::new(command.program)
            .args(command.args)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err("whisper-cli failed".into());
        }
        String::from_utf8(output.stdout)
            .map(|s| s.trim().to_owned())
            .map_err(|e| e.to_string())
    }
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
}
