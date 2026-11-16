//! Named-pipe transport for the automation pipe (LAB-02).
//!
//! One JSON object per connection, message-mode, synchronous. The pipe is a
//! current-user pipe on the local machine (`\\.\pipe\zug-lab-<name>`)
//! created with the default security descriptor, so only the same user can
//! connect. No elevation, no network, no registry.

use std::sync::Arc;
use std::time::Duration;

use crate::instance::LabInstance;
use crate::rpc::{handle_request, RpcRequest, RpcResponse};
use crate::state::LabAppState;

/// Starts the pipe loop for one instance.
pub fn spawn_transport(
    instance: Arc<LabInstance>,
    state: Arc<LabAppState>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("zug-lab-transport".to_owned())
        .spawn(move || loop_transport(&instance, &state))
        .expect("spawn lab transport")
}

/// Sends one request to an instance pipe (retrying while the server starts).
pub fn call_transport(pipe_name: &str, request: &RpcRequest) -> Result<RpcResponse, String> {
    #[cfg(windows)]
    {
        call_windows(pipe_name, request)
    }
    #[cfg(not(windows))]
    {
        let _ = (pipe_name, request);
        Err("named pipes require Windows".to_owned())
    }
}

#[cfg(windows)]
fn wide(name: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
fn loop_transport(instance: &Arc<LabInstance>, state: &Arc<LabAppState>) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
        PIPE_TYPE_MESSAGE, PIPE_WAIT,
    };
    let pipe_name = instance.config().pipe_name.clone();
    loop {
        let name_wide = wide(&pipe_name);
        let name = PCWSTR(name_wide.as_ptr());
        // SAFETY: name_wide lives until the call returns; the pipe is sync
        // duplex message-mode with default (current-user) security.
        let handle = unsafe {
            CreateNamedPipeW(
                name,
                FILE_FLAGS_AND_ATTRIBUTES(0x3),
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                1,
                65_536,
                65_536,
                0,
                None,
            )
        };
        if handle.is_invalid() || handle == INVALID_HANDLE_VALUE {
            instance
                .log()
                .warn("pipe", &[("error", "create failed".to_owned())]);
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        // SAFETY: handle is a valid pipe handle from the call above.
        if unsafe { ConnectNamedPipe(handle, None) }.is_err() {
            unsafe {
                let _ = DisconnectNamedPipe(handle);
                let _ = CloseHandle(handle);
            }
            continue;
        }
        let mut buffer = vec![0_u8; 65_536];
        let mut read = 0_u32;
        // SAFETY: buffer outlives the call; handle is connected.
        let read_ok = unsafe { ReadFile(handle, Some(&mut buffer), Some(&mut read), None) }.is_ok();
        if !read_ok {
            unsafe {
                let _ = DisconnectNamedPipe(handle);
                let _ = CloseHandle(handle);
            }
            continue;
        }
        buffer.truncate(read as usize);
        let text = String::from_utf8_lossy(&buffer).trim().to_owned();
        let response = match serde_json::from_str::<RpcRequest>(&text) {
            Ok(request) => {
                instance.log().info(
                    "rpc",
                    &[("cmd", request.cmd.clone()), ("pipe", pipe_name.clone())],
                );
                handle_request(&request, state, &instance.config().log_path())
            }
            Err(err) => RpcResponse::error(format!("invalid request JSON: {err}")),
        };
        let json = serde_json::to_string(&response)
            .unwrap_or_else(|_| r#"{"ok":false,"error":"encode failed"}"#.to_owned());
        let mut written = 0_u32;
        // SAFETY: json outlives the call; handle is connected.
        let _ = unsafe { WriteFile(handle, Some(json.as_bytes()), Some(&mut written), None) };
        unsafe {
            let _ = DisconnectNamedPipe(handle);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
fn loop_transport(instance: &Arc<LabInstance>, _state: &Arc<LabAppState>) {
    instance
        .log()
        .warn("pipe", &[("note", "named pipes need Windows".to_owned())]);
}

#[cfg(windows)]
fn call_windows(pipe_name: &str, request: &RpcRequest) -> Result<RpcResponse, String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Pipes::CallNamedPipeW;
    let json =
        serde_json::to_string(request).map_err(|err| format!("cannot encode request: {err}"))?;
    let mut output = vec![0_u8; 512 * 1024];
    let mut last_error = String::new();
    for _ in 0..50 {
        let name_wide = wide(pipe_name);
        let name = PCWSTR(name_wide.as_ptr());
        let mut read = 0_u32;
        // SAFETY: json and output outlive the call; name_wide does too.
        let ok = unsafe {
            CallNamedPipeW(
                name,
                Some(json.as_ptr().cast::<std::ffi::c_void>()),
                json.len() as u32,
                Some(output.as_mut_ptr().cast::<std::ffi::c_void>()),
                output.len() as u32,
                &mut read,
                0,
            )
            .as_bool()
        };
        if ok {
            output.truncate(read as usize);
            let text = String::from_utf8_lossy(&output);
            return serde_json::from_str(&text)
                .map_err(|err| format!("invalid pipe reply from {pipe_name}: {err}"));
        }
        let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
        last_error = format!("win32 {code}");
        if !matches!(code, 2 | 3 | 231) {
            return Err(format!("pipe {pipe_name} failed: {last_error}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!(
        "pipe {pipe_name} not reachable after retries ({last_error})"
    ))
}
