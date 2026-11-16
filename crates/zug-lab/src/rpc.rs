//! JSON-RPC automation protocol for lab instances (LAB-02, layout in LAB-04).
//!
//! One JSON object per request over the lab instance pipe. Commands:
//! `open`, `close`, `type`, `key`, `select`, `action`, `state`, `layout`,
//! `wait`, `logs`, `ping` (liveness) and `perf` (LAB-08 latency/memory snapshot).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::capture::{self, ShotResult};
use crate::instance::LabInstance;
use crate::layout::{build_layout, LayoutNode};
use crate::log::epoch_millis;
use crate::perf::{self, PerfSnapshot};
use crate::state::{LabAppState, StateSnapshot};

/// One automation request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcRequest {
    pub cmd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chord: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Shot destination (`shot` only). The app writes the PNG itself; the
    /// pipe carries only the request and a small [`ShotResult`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Shot scale, 1 or 2 (`shot` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u8>,
}

/// The reply to an [`RpcRequest`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<StateSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<LayoutNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perf: Option<PerfSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<ShotResult>,
}

impl RpcResponse {
    pub fn ok_with_state(state: StateSnapshot) -> Self {
        Self {
            ok: true,
            error: None,
            state: Some(state),
            layout: None,
            logs: None,
            idle: None,
            perf: None,
            shot: None,
        }
    }

    pub fn ok_with_layout(layout: LayoutNode) -> Self {
        Self {
            ok: true,
            error: None,
            state: None,
            layout: Some(layout),
            logs: None,
            idle: None,
            perf: None,
            shot: None,
        }
    }

    pub fn ok_with_perf(perf: PerfSnapshot) -> Self {
        Self {
            ok: true,
            error: None,
            state: None,
            layout: None,
            logs: None,
            idle: None,
            perf: Some(perf),
            shot: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(message.into()),
            state: None,
            layout: None,
            logs: None,
            idle: None,
            perf: None,
            shot: None,
        }
    }
}

/// Parses a `--since` duration (`"30s"`, `"500ms"`, `"5m"`, `"1h"`, plain
/// number = milliseconds) into milliseconds.
pub fn parse_duration_ms(text: &str) -> Result<u64, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("duration must not be empty".to_owned());
    }
    let (digits, multiplier) = if let Some(prefix) = text.strip_suffix("ms") {
        (prefix, 1_u64)
    } else if let Some(prefix) = text.strip_suffix('s') {
        (prefix, 1_000_u64)
    } else if let Some(prefix) = text.strip_suffix('m') {
        (prefix, 60_000_u64)
    } else if let Some(prefix) = text.strip_suffix('h') {
        (prefix, 3_600_000_u64)
    } else {
        (text, 1_u64)
    };
    let amount: u64 = digits
        .parse()
        .map_err(|_| format!("invalid duration {text:?} (expected e.g. 30s, 500ms, 5m)"))?;
    amount
        .checked_mul(multiplier)
        .ok_or_else(|| format!("duration {text:?} is too large"))
}

/// Reads `lab.log` lines not older than `since_ms` (all lines when omitted).
pub fn read_logs_since(log_path: &Path, since_ms: Option<u64>) -> Vec<String> {
    let raw = std::fs::read_to_string(log_path).unwrap_or_default();
    if raw.is_empty() {
        return Vec::new();
    }
    let lines: Vec<String> = raw.lines().map(str::to_owned).collect();
    let Some(since) = since_ms else {
        return lines;
    };
    let cutoff = epoch_millis().saturating_sub(since as u128);
    lines
        .into_iter()
        .filter(|line| match line_timestamp(line) {
            Some(millis) => millis >= cutoff,
            None => true,
        })
        .collect()
}

fn line_timestamp(line: &str) -> Option<u128> {
    let inner = line.strip_prefix('[')?.split(']').next()?;
    inner.trim().parse().ok()
}

/// Handles one request against `state`, recording perf samples (LAB-08).
///
/// `open` handling is the lab proxy for hotkey → visible/present and
/// `type`/`key` handling is keystroke → results; both are timed with
/// `QueryPerformanceCounter` and stored in [`perf::global`]. `perf` itself
/// is not recorded, so a snapshot never contains its own query time.
pub fn handle_request(request: &RpcRequest, state: &LabAppState, log_path: &Path) -> RpcResponse {
    let started = perf::qpc_now();
    let response = handle_request_inner(request, state, log_path);
    let elapsed = perf::elapsed_ms(started, perf::qpc_now(), perf::qpc_frequency());
    match request.cmd.as_str() {
        "open" => perf::global().record_open(elapsed),
        "type" | "key" => perf::global().record_type(elapsed),
        _ => {}
    }
    response
}

fn handle_request_inner(request: &RpcRequest, state: &LabAppState, log_path: &Path) -> RpcResponse {
    match request.cmd.as_str() {
        "open" => RpcResponse::ok_with_state(state.open()),
        "close" => RpcResponse::ok_with_state(state.close()),
        "type" => match request.text.as_deref() {
            Some(text) => match state.type_text(text) {
                Ok(snapshot) => RpcResponse::ok_with_state(snapshot),
                Err(err) => RpcResponse::error(err),
            },
            None => RpcResponse::error("type requires text".to_owned()),
        },
        "key" => match request.chord.as_deref() {
            Some(chord) => match state.press_key(chord) {
                Ok(snapshot) => RpcResponse::ok_with_state(snapshot),
                Err(err) => RpcResponse::error(err),
            },
            None => RpcResponse::error("key requires chord".to_owned()),
        },
        "select" => match request.index {
            Some(index) => match state.select(index) {
                Ok(snapshot) => RpcResponse::ok_with_state(snapshot),
                Err(err) => RpcResponse::error(err),
            },
            None => RpcResponse::error("select requires index".to_owned()),
        },
        "action" => match request.id.as_deref() {
            Some(id) => match state.invoke_action(id) {
                Ok(snapshot) => RpcResponse::ok_with_state(snapshot),
                Err(err) => RpcResponse::error(err),
            },
            None => RpcResponse::error("action requires id".to_owned()),
        },
        "state" | "ping" => RpcResponse::ok_with_state(state.snapshot()),
        "layout" => RpcResponse::ok_with_layout(build_layout(&state.snapshot())),
        "wait" => {
            let snapshot = state.snapshot();
            RpcResponse {
                ok: true,
                error: None,
                state: Some(snapshot),
                layout: None,
                logs: None,
                idle: Some(true),
                perf: None,
                shot: None,
            }
        }
        "logs" => RpcResponse {
            ok: true,
            error: None,
            state: None,
            layout: None,
            logs: Some(read_logs_since(log_path, request.since_ms)),
            idle: None,
            perf: None,
            shot: None,
        },
        "shot" => match request.path.as_deref() {
            None => RpcResponse::error("shot requires path".to_owned()),
            Some(path) => match capture::capture_shot(path, request.scale.unwrap_or(1)) {
                Ok(shot) => RpcResponse {
                    ok: true,
                    error: None,
                    state: None,
                    layout: None,
                    logs: None,
                    idle: None,
                    perf: None,
                    shot: Some(shot),
                },
                Err(err) => RpcResponse::error(err),
            },
        },
        "perf" => RpcResponse::ok_with_perf(perf::global().snapshot()),
        other => RpcResponse::error(format!("unknown command {other:?}")),
    }
}

/// Starts the pipe server thread for one lab instance.
///
/// The connection loop is implemented in the platform module; this entry
/// point keeps the call site platform-free.
pub fn spawn_pipe_server(
    instance: std::sync::Arc<LabInstance>,
    state: std::sync::Arc<LabAppState>,
) -> std::thread::JoinHandle<()> {
    crate::pipe::spawn_transport(instance, state)
}

/// Sends one request to a lab instance and returns its response.
///
/// See [`crate::pipe::call_transport`].
pub fn call_pipe(pipe_name: &str, request: &RpcRequest) -> Result<RpcResponse, String> {
    crate::pipe::call_transport(pipe_name, request)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(cmd: &str) -> RpcRequest {
        RpcRequest {
            cmd: cmd.to_owned(),
            text: None,
            chord: None,
            index: None,
            id: None,
            since_ms: None,
            timeout_ms: None,
            path: None,
            scale: None,
        }
    }

    #[test]
    fn parses_all_duration_units() {
        assert_eq!(parse_duration_ms("30s").expect("seconds"), 30_000);
        assert_eq!(parse_duration_ms("500ms").expect("millis"), 500);
        assert_eq!(parse_duration_ms("5m").expect("minutes"), 300_000);
        assert_eq!(parse_duration_ms("1h").expect("hours"), 3_600_000);
        assert_eq!(parse_duration_ms("250").expect("plain millis"), 250);
        assert_eq!(parse_duration_ms("0s").expect("zero"), 0);
    }

    #[test]
    fn rejects_bad_durations() {
        for text in ["", " ", "abc", "10x", "-5s", "s"] {
            assert!(
                parse_duration_ms(text).is_err(),
                "{text:?} should not parse as a duration"
            );
        }
    }

    #[test]
    fn dispatches_every_command() {
        let state = LabAppState::new();
        let log_path =
            std::env::temp_dir().join(format!("zug-lab-rpc-{}-dispatch.log", std::process::id()));
        std::fs::write(&log_path, b"[1] info started name=x\n").expect("write log");

        let response = handle_request(&request("open"), &state, &log_path);
        assert!(response.ok, "{response:?}");
        assert!(response.state.as_ref().is_some_and(|s| s.visible));

        let response = handle_request(
            &RpcRequest {
                cmd: "type".to_owned(),
                text: Some("hdr".to_owned()),
                ..request("type")
            },
            &state,
            &log_path,
        );
        assert!(response.ok, "{response:?}");
        assert_eq!(
            response.state.as_ref().map(|s| s.query.clone()),
            Some("hdr".to_owned())
        );

        let response = handle_request(&request("state"), &state, &log_path);
        assert!(response.ok, "{response:?}");
        assert_eq!(
            response
                .state
                .as_ref()
                .and_then(|s| s.rows.first())
                .map(|row| row.id.as_str()),
            Some("toggle-hdr")
        );

        let response = handle_request(
            &RpcRequest {
                cmd: "key".to_owned(),
                chord: Some("ctrl+k".to_owned()),
                ..request("key")
            },
            &state,
            &log_path,
        );
        assert!(response.ok, "{response:?}");
        assert_eq!(
            response.state.as_ref().map(|s| s.view.as_str()),
            Some("actions")
        );

        let response = handle_request(
            &RpcRequest {
                cmd: "action".to_owned(),
                id: Some("toggle-hdr".to_owned()),
                ..request("action")
            },
            &state,
            &log_path,
        );
        assert!(response.ok, "{response:?}");

        let response = handle_request(&request("wait"), &state, &log_path);
        assert!(response.ok, "{response:?}");
        assert_eq!(response.idle, Some(true));

        // Layout projects the same state onto the token window tree.
        let response = handle_request(&request("layout"), &state, &log_path);
        assert!(response.ok, "{response:?}");
        let layout = response.layout.expect("layout reply carries a tree");
        assert_eq!(layout.role, "window");
        assert_eq!(layout.bounds.width, 750.0);
        assert_eq!(layout.bounds.height, 474.0);
        let list = layout
            .children
            .iter()
            .find(|node| node.role == "list")
            .expect("list node in dump");
        assert!(list.children.iter().any(|node| node.role == "row"));
        assert!(response.state.is_none());

        let response = handle_request(&request("logs"), &state, &log_path);
        assert!(response.ok, "{response:?}");
        assert_eq!(response.logs.as_ref().map(Vec::len), Some(1));

        let response = handle_request(
            &RpcRequest {
                cmd: "select".to_owned(),
                index: Some(0),
                ..request("select")
            },
            &state,
            &log_path,
        );
        assert!(response.ok, "{response:?}");

        let response = handle_request(&request("close"), &state, &log_path);
        assert!(response.ok, "{response:?}");
        assert!(!response.state.expect("state").visible);

        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn errors_are_reported_as_failed_responses() {
        let state = LabAppState::new();
        let log_path = std::env::temp_dir().join("zug-lab-rpc-missing.log");

        let response = handle_request(&request("frobnicate"), &state, &log_path);
        assert!(!response.ok);
        assert!(response
            .error
            .as_deref()
            .is_some_and(|error| error.contains("unknown command")));

        let response = handle_request(
            &RpcRequest {
                cmd: "type".to_owned(),
                text: Some("hdr".to_owned()),
                ..request("type")
            },
            &state,
            &log_path,
        );
        assert!(!response.ok, "closed launcher refuses type");
        assert!(response
            .error
            .as_deref()
            .is_some_and(|e| e.contains("not open")));

        let response = handle_request(&request("type"), &state, &log_path);
        assert!(!response.ok);
        assert!(response
            .error
            .as_deref()
            .is_some_and(|e| e.contains("type requires")));
    }

    #[test]
    fn unknown_commands_do_not_touch_state() {
        let state = LabAppState::new();
        state.open();
        let before = state.snapshot();
        let response = handle_request(&request("unknown"), &state, Path::new("missing"));
        assert!(!response.ok);
        assert_eq!(state.snapshot(), before);
    }

    #[test]
    fn perf_reports_a_snapshot_with_sample_counts() {
        let state = LabAppState::new();
        let log_path = std::env::temp_dir().join("zug-lab-rpc-perf.log");
        // Drive one open+type through the recorder first, so the snapshot
        // carries the counts a live scenario asserts on.
        let _ = handle_request(&request("open"), &state, &log_path);
        let _ = handle_request(
            &RpcRequest {
                cmd: "type".to_owned(),
                text: Some("h".to_owned()),
                ..request("type")
            },
            &state,
            &log_path,
        );
        let response = handle_request(&request("perf"), &state, &log_path);
        assert!(response.ok, "{response:?}");
        let perf = response
            .perf
            .as_ref()
            .expect("perf reply carries a snapshot");
        assert!(perf.open_count >= 1, "open sample recorded");
        assert!(perf.type_count >= 1, "type sample recorded");
        assert!(perf.qpc_frequency > 0);
        assert!(perf.hotkey_to_present_ms >= 0.0 && perf.hotkey_to_present_ms.is_finite());
        assert_eq!(
            perf.hotkey_to_present_ms, perf.hotkey_to_visible_ms_p95,
            "present and visible share the lab p95"
        );
        assert_eq!(
            perf.keystroke_to_results_ms,
            perf.keystroke_to_results_ms_p95
        );
    }

    #[test]
    fn logs_since_filters_old_lines() {
        let dir = std::env::temp_dir().join(format!("zug-lab-rpc-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("lab.log");
        let now = epoch_millis();
        let old = now.saturating_sub(120_000);
        std::fs::write(&path, format!("[{old}] info old\n[{now}] info fresh\n"))
            .expect("write log");

        assert_eq!(read_logs_since(&path, None).len(), 2);
        let fresh = read_logs_since(&path, Some(30_000));
        assert_eq!(fresh.len(), 1);
        assert!(fresh[0].contains("fresh"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shot_dispatches_to_the_capture_hook() {
        let _guard = crate::capture::registry_test_lock()
            .lock()
            .expect("capture test lock");
        let state = LabAppState::new();
        let log_path = std::env::temp_dir().join("zug-lab-rpc-missing.log");

        // Without a path, shot is a protocol error (never touches the hook).
        let response = handle_request(&request("shot"), &state, &log_path);
        assert!(!response.ok);
        assert!(response
            .error
            .as_deref()
            .is_some_and(|e| e.contains("shot requires")));

        // Fake hook, so the RPC layer can be tested without a GPU.
        crate::capture::install_capture_hook(std::sync::Arc::new(
            |params: &crate::capture::ShotParams| {
                Ok(crate::capture::ShotResult {
                    path: params.path.display().to_string(),
                    scale: params.scale,
                    pixel_width: 1500,
                    pixel_height: 948,
                    bytes: 4096,
                    source: crate::capture::CAPTURE_SOURCE.to_owned(),
                })
            },
        ));
        let response = handle_request(
            &RpcRequest {
                cmd: "shot".to_owned(),
                path: Some("out.png".to_owned()),
                scale: Some(2),
                ..request("shot")
            },
            &state,
            &log_path,
        );
        assert!(response.ok, "{response:?}");
        let shot = response.shot.expect("shot reply carries the result");
        assert_eq!(shot.scale, 2);
        assert_eq!(shot.pixel_width, 1500);
        assert_eq!(shot.pixel_height, 948);

        // An unsupported scale is rejected before the hook runs.
        let response = handle_request(
            &RpcRequest {
                cmd: "shot".to_owned(),
                path: Some("out.png".to_owned()),
                scale: Some(3),
                ..request("shot")
            },
            &state,
            &log_path,
        );
        assert!(!response.ok);
        assert!(response
            .error
            .as_deref()
            .is_some_and(|e| e.contains("--scale")));

        crate::capture::clear_capture_registry_for_tests();
    }
}
