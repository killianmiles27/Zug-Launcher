//! `zugctl` — drive a lab instance through its named pipe (LAB-02, layout in LAB-04).
//!
//! ```powershell
//! zugctl --lab srch-02 open
//! zugctl --lab srch-02 type "hdr"
//! zugctl --lab srch-02 key ctrl+k
//! zugctl --lab srch-02 state --json
//! zugctl --lab srch-02 layout --json
//! zugctl --lab srch-02 perf --json
//! ```
//!
//! Everything a person can do with the keyboard, an agent can do here:
//! open/close the launcher, type a query, send key chords (`ctrl+k`, `down`,
//! `enter`, `esc`, `tab`, `shift+tab`, `ctrl+1`, …), move the selection,
//! invoke an action, read state, wait until idle and read the lab log.
//! LAB-08 adds `perf`: hotkey→present, keystroke→results, frame times and
//! RSS per process (see `docs/spec/perf-budgets.toml`).

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use zug_lab::{call_pipe, parse_duration_ms, LabConfig, RpcRequest};

#[derive(Parser, Debug)]
#[command(
    name = "zugctl",
    about = "Drive a lab zug instance over its named pipe (LAB-02 + LAB-04)"
)]
struct Cli {
    /// Lab instance name (or `ZUG_LAB`).
    #[arg(long, value_name = "NAME")]
    lab: Option<String>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Show the launcher.
    Open,
    /// Hide the launcher.
    Close,
    /// Append text to the query.
    Type {
        /// Text to type.
        text: String,
    },
    /// Send a key chord (`ctrl+k`, `down`, `enter`, `esc`, …).
    Key {
        /// Key chord.
        chord: String,
    },
    /// Move the selection to an index.
    Select {
        /// Row index.
        index: usize,
    },
    /// Invoke an action by id.
    Action {
        /// Action or row id.
        id: String,
    },
    /// Print query, selection, sections, rows (with scores), toasts and view.
    State {
        /// Print as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Dump the layout element tree for `cargo xtask ui-lint`.
    Layout {
        /// Print as JSON (what `ui-lint` reads).
        #[arg(long)]
        json: bool,
    },
    /// Wait until the launcher is idle.
    Wait {
        /// Wait for idle (required).
        #[arg(long)]
        idle: bool,
        /// Timeout in milliseconds.
        #[arg(long, value_name = "MS")]
        timeout: Option<u64>,
    },
    /// Print the lab log (with dry-run Win32 calls).
    Logs {
        /// Only lines newer than this duration (`30s`, `500ms`, …).
        #[arg(long, value_name = "DUR")]
        since: Option<String>,
    },
    /// Print latency and memory numbers vs Perf Budgets (LAB-08).
    Perf {
        /// Print as JSON (hotkey→present, keystroke→results, frame times, RSS).
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!("zugctl: {err}");
            ExitCode::from(1)
        }
    }
}

fn run(cli: &Cli) -> Result<u8, String> {
    let env_lab = std::env::var("ZUG_LAB").ok();
    let name = cli
        .lab
        .as_deref()
        .or(env_lab.as_deref())
        .ok_or_else(|| "pass --lab <name> or set ZUG_LAB".to_owned())?;
    let config = LabConfig::new(name).map_err(|err| err.message().to_owned())?;

    let request = match &cli.command {
        Commands::Open => request("open"),
        Commands::Close => request("close"),
        Commands::Type { text } => RpcRequest {
            text: Some(text.clone()),
            ..request("type")
        },
        Commands::Key { chord } => RpcRequest {
            chord: Some(chord.clone()),
            ..request("key")
        },
        Commands::Select { index } => RpcRequest {
            index: Some(*index),
            ..request("select")
        },
        Commands::Action { id } => RpcRequest {
            id: Some(id.clone()),
            ..request("action")
        },
        Commands::State { .. } => request("state"),
        Commands::Layout { .. } => request("layout"),
        Commands::Perf { .. } => request("perf"),
        Commands::Wait { idle, timeout } => {
            if !idle {
                eprintln!("zugctl: wait requires --idle");
                return Ok(2);
            }
            RpcRequest {
                timeout_ms: *timeout,
                ..request("wait")
            }
        }
        Commands::Logs { since } => {
            let since_ms = since.as_deref().map(parse_duration_ms).transpose()?;
            RpcRequest {
                since_ms,
                ..request("logs")
            }
        }
    };

    let response = call_pipe(&config.pipe_name, &request)?;
    if !response.ok {
        let message = response
            .error
            .clone()
            .unwrap_or_else(|| "request failed".to_owned());
        eprintln!("zugctl: {message}");
        // Still print the envelope for callers that parse stdout.
        println!(
            "{}",
            serde_json::to_string_pretty(&response).unwrap_or_else(|_| message.clone())
        );
        return Ok(1);
    }

    match &cli.command {
        Commands::State { .. } => {
            let state = response
                .state
                .ok_or_else(|| "state reply carried no state".to_owned())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&state).map_err(|err| err.to_string())?
            );
        }
        Commands::Layout { .. } => {
            let layout = response
                .layout
                .ok_or_else(|| "layout reply carried no layout".to_owned())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&layout).map_err(|err| err.to_string())?
            );
        }
        Commands::Perf { json } => {
            let perf = response
                .perf
                .ok_or_else(|| "perf reply carried no snapshot".to_owned())?;
            if *json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&perf).map_err(|err| err.to_string())?
                );
            } else {
                print_perf_human(&perf);
            }
        }
        Commands::Logs { .. } => {
            let lines = response.logs.unwrap_or_default();
            for line in &lines {
                println!("{line}");
            }
        }
        Commands::Wait { .. } => {
            let idle = response.idle.unwrap_or(true);
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({"idle": idle}))
                    .map_err(|err| err.to_string())?
            );
        }
        _ => {
            println!(
                "{}",
                serde_json::to_string_pretty(&response).map_err(|err| err.to_string())?
            );
        }
    }
    Ok(0)
}

fn request(cmd: &str) -> RpcRequest {
    RpcRequest {
        cmd: cmd.to_owned(),
        text: None,
        chord: None,
        index: None,
        id: None,
        since_ms: None,
        timeout_ms: None,
    }
}

/// One-line-per-metric human summary (the `--json` form is the contract).
fn print_perf_human(perf: &zug_lab::perf::PerfSnapshot) {
    println!(
        "hotkey_to_present_ms (p95): {:.3}",
        perf.hotkey_to_present_ms
    );
    println!(
        "keystroke_to_results_ms (p95): {:.3}",
        perf.keystroke_to_results_ms
    );
    if let Some(cold_start_ms) = perf.cold_start_ms {
        println!("cold_start_ms: {cold_start_ms:.1}");
    } else {
        println!("cold_start_ms: (not recorded)");
    }
    println!(
        "frame_p95_ms: {:.2} (n={}, qpc={})",
        perf.frame_p95_ms, perf.frame_count, perf.qpc_frequency
    );
    println!(
        "rss_mb: {:.1} (private {:.1}, total {:.1} MiB)",
        perf.rss_mb, perf.private_mb, perf.total_rss_mb
    );
    for process in &perf.processes {
        println!(
            "  process {}: {:.1} MiB rss, {:.1} MiB private",
            process.name, process.rss_mb, process.private_mb
        );
    }
    println!(
        "samples: open={} type={} uptime_ms={}",
        perf.open_count, perf.type_count, perf.uptime_ms
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_requests_for_each_command() {
        let cli =
            Cli::try_parse_from(["zugctl", "--lab", "srch-02", "type", "hdr"]).expect("parse type");
        assert!(matches!(
            cli.command,
            Commands::Type { ref text } if text == "hdr"
        ));

        let cli = Cli::try_parse_from(["zugctl", "--lab", "srch-02", "key", "ctrl+k"])
            .expect("parse key");
        assert!(matches!(
            cli.command,
            Commands::Key { ref chord } if chord == "ctrl+k"
        ));

        let cli = Cli::try_parse_from(["zugctl", "--lab", "srch-02", "select", "2"])
            .expect("parse select");
        assert!(matches!(cli.command, Commands::Select { index: 2 }));

        let cli = Cli::try_parse_from(["zugctl", "--lab", "srch-02", "state", "--json"])
            .expect("parse state");
        assert!(matches!(cli.command, Commands::State { json: true }));

        let cli = Cli::try_parse_from(["zugctl", "--lab", "srch-02", "layout", "--json"])
            .expect("parse layout");
        assert!(matches!(cli.command, Commands::Layout { json: true }));

        let cli = Cli::try_parse_from(["zugctl", "--lab", "srch-02", "perf", "--json"])
            .expect("parse perf");
        assert!(matches!(cli.command, Commands::Perf { json: true }));

        let cli = Cli::try_parse_from(["zugctl", "--lab", "srch-02", "wait", "--idle"])
            .expect("parse wait");
        assert!(matches!(cli.command, Commands::Wait { idle: true, .. }));

        let cli = Cli::try_parse_from(["zugctl", "--lab", "srch-02", "logs", "--since", "30s"])
            .expect("parse logs");
        assert!(matches!(
            cli.command,
            Commands::Logs {
                since: Some(ref s)
            } if s == "30s"
        ));
    }
}
