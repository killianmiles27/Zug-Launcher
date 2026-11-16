//! `cargo xtask check` — the gate every worker runs before reporting done
//! (AGENTS.md §2.6, §5).
//!
//! Steps, cheapest first:
//!
//! 1. `cargo fmt --all -- --check`
//! 2. `cargo clippy --workspace --all-targets -- -D warnings`
//! 3. `cargo test --workspace`
//! 4. `cargo xtask spec check`
//! 5. `cargo xtask perf --smoke`
//! 6. `cargo xtask lab --selftest`
//! 7. `cargo xtask ui-lint` (synthetic healthy dump, LAB-04)
//!
//! Ranking and scenario steps join this list with LAB-05/LAB-07.

use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

/// One gate step.
struct Step {
    name: &'static str,
    command: &'static str,
    args: &'static [&'static str],
}

const STEPS: &[Step] = &[
    Step {
        name: "fmt",
        command: "cargo",
        args: &["fmt", "--all", "--", "--check"],
    },
    Step {
        name: "clippy",
        command: "cargo",
        args: &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    },
    Step {
        name: "test",
        command: "cargo",
        args: &["test", "--workspace"],
    },
    Step {
        name: "spec",
        command: "<xtask>",
        args: &["spec", "check"],
    },
    Step {
        name: "perf",
        command: "<xtask>",
        args: &["perf", "--smoke"],
    },
    Step {
        name: "lab-selftest",
        command: "<xtask>",
        args: &["lab", "--selftest"],
    },
    Step {
        name: "ui-lint",
        command: "<xtask>",
        args: &["ui-lint"],
    },
];

/// Entry point for `cargo xtask check`.
pub fn main() -> ExitCode {
    let root = workspace_root();
    println!("xtask check in {}", root.display());

    let mut failed: Vec<&'static str> = Vec::new();
    for step in STEPS {
        let started = Instant::now();
        println!("\n== {} ==", step.name);

        // `<xtask>` runs this very binary, so `spec`, `lab` and `ui-lint`
        // never pay for a second `cargo` invocation (and never pick up a
        // different profile).
        let mut command = match step.command {
            "<xtask>" => match std::env::current_exe() {
                Ok(exe) => Command::new(exe),
                Err(err) => {
                    eprintln!("cannot locate xtask.exe: {err}");
                    return ExitCode::from(1);
                }
            },
            other => Command::new(other),
        };
        let status = command
            .args(step.args)
            .current_dir(&root)
            .stdin(Stdio::null())
            .status();

        match status {
            Ok(status) if status.success() => {
                println!(
                    "-- {} ok ({:.1}s)",
                    step.name,
                    started.elapsed().as_secs_f32()
                );
            }
            Ok(status) => {
                println!(
                    "-- {} FAILED (exit {}) after {:.1}s",
                    step.name,
                    status.code().unwrap_or(-1),
                    started.elapsed().as_secs_f32()
                );
                failed.push(step.name);
            }
            Err(err) => {
                println!("-- {} FAILED to run: {err}", step.name);
                failed.push(step.name);
            }
        }
    }

    if failed.is_empty() {
        println!("\nxtask check passed");
        ExitCode::SUCCESS
    } else {
        eprintln!("\nxtask check failed: {}", failed.join(", "));
        ExitCode::from(1)
    }
}

fn workspace_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in <root>/xtask")
        .to_path_buf()
}
