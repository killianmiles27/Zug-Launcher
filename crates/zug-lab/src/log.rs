//! `lab.log` — the line-per-event transcript a human (or `xtask`) reads.
//!
//! Every line is `[<epoch-ms>] <level> <event> <key=value ...>`, written with a
//! single `write_all` so two lab instances in different processes never
//! interleave inside a line. The file is truncated when an instance starts, so
//! `cargo xtask lab --selftest` always reads this run's evidence.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::LabError;

/// Append-only lab transcript.
#[derive(Debug)]
pub struct LabLog {
    path: PathBuf,
    file: Mutex<File>,
    /// Mirror to stderr, so a foreground `zug --lab` run is readable too.
    mirror_stderr: bool,
}

impl LabLog {
    /// Creates (or truncates) `<data_dir>/lab.log` and writes the banner.
    pub fn create(path: &Path, mirror_stderr: bool) -> Result<Self, LabError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                LabError::new(format!("cannot create {}: {err}", parent.display()))
            })?;
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
            .map_err(|err| LabError::new(format!("cannot open {}: {err}", path.display())))?;
        Ok(Self {
            path: path.to_path_buf(),
            file: Mutex::new(file),
            mirror_stderr,
        })
    }

    /// Where this log is written.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one `info` line.
    pub fn info(&self, event: &str, fields: &[(&str, String)]) {
        self.line("info", event, fields);
    }

    /// Appends one `warn` line.
    pub fn warn(&self, event: &str, fields: &[(&str, String)]) {
        self.line("warn", event, fields);
    }

    /// Appends one `error` line.
    pub fn error(&self, event: &str, fields: &[(&str, String)]) {
        self.line("error", event, fields);
    }

    /// Appends a pre-rendered line (used for dry-run/platform evidence).
    fn line(&self, level: &str, event: &str, fields: &[(&str, String)]) {
        let rendered = format_line(level, event, fields);
        {
            let mut file = self.file.lock().expect("lab log mutex poisoned");
            let _ = file.write_all(rendered.as_bytes());
            let _ = file.flush();
        }
        if self.mirror_stderr {
            let _ = std::io::stderr().write_all(rendered.as_bytes());
        }
    }

    /// Copies entries collected by [`zug_platform::log`] and
    /// [`zug_platform::applied`] into the transcript, then drains both.
    ///
    /// Called after each lab step and once at shutdown, so the file is the
    /// single place a scenario asserts on Win32 behaviour.
    pub fn drain_platform_logs(&self) {
        for effect in zug_platform::log().take() {
            self.info("dry-run", &[("api", effect.api), ("detail", effect.detail)]);
        }
        for effect in zug_platform::applied().take() {
            self.info("applied", &[("api", effect.api), ("detail", effect.detail)]);
        }
    }

    /// Flushes the file handle (best-effort; used before a forced exit).
    pub fn flush(&self) {
        let mut file = self.file.lock().expect("lab log mutex poisoned");
        let _ = file.flush();
    }
}

/// `[<epoch-ms>] <level> <event> k=v k=v\n`
fn format_line(level: &str, event: &str, fields: &[(&str, String)]) -> String {
    let mut line = String::with_capacity(96);
    let _ = write!(line, "[{}] {level} {event}", epoch_millis());
    for (key, value) in fields {
        if value.contains(' ') {
            let _ = write!(line, " {key}=\"{value}\"");
        } else {
            let _ = write!(line, " {key}={value}");
        }
    }
    line.push('\n');
    line
}

/// Milliseconds since the Unix epoch (wall clock; log timestamps only).
pub fn epoch_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_log_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zug-lab-log-{}-{name}", std::process::id()));
        dir.join("lab.log")
    }

    #[test]
    fn writes_one_line_per_event_with_quoted_spaces() {
        let path = temp_log_path("lines");
        let log = LabLog::create(&path, false).expect("create log");
        log.info("started", &[("name", "srch-02".to_owned())]);
        log.info("window", &[("size", "750x474".to_owned())]);
        log.warn("slow", &[("reason", "two words".to_owned())]);
        log.flush();

        let text = std::fs::read_to_string(&path).expect("read log");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("] info started name=srch-02"), "{text}");
        assert!(lines[1].contains("info window size=750x474"), "{text}");
        assert!(
            lines[2].contains("warn slow reason=\"two words\""),
            "{text}"
        );
        assert!(lines[0].starts_with('['), "{text}");

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn create_truncates_the_previous_run() {
        let path = temp_log_path("truncate");
        {
            let log = LabLog::create(&path, false).expect("create log");
            log.info("first", &[]);
            log.flush();
        }
        let log = LabLog::create(&path, false).expect("recreate log");
        log.info("second", &[]);
        log.flush();

        let text = std::fs::read_to_string(&path).expect("read log");
        assert!(!text.contains("first"), "{text}");
        assert!(text.contains("second"), "{text}");

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn drain_moves_platform_entries_into_the_transcript() {
        let _guard = crate::PLATFORM_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = temp_log_path("drain");
        let log = LabLog::create(&path, false).expect("create log");
        zug_platform::log().record_intent("RegisterHotKey", "id=1 VK_SPACE");
        zug_platform::applied().record("SetWindowLongPtrW", "hwnd=0x1");
        log.drain_platform_logs();
        log.flush();

        let text = std::fs::read_to_string(&path).expect("read log");
        assert!(
            text.contains("dry-run api=RegisterHotKey detail=\"id=1 VK_SPACE\""),
            "{text}"
        );
        assert!(text.contains("applied api=SetWindowLongPtrW"), "{text}");
        assert!(
            zug_platform::log().is_empty() && zug_platform::applied().is_empty(),
            "drain empties the platform buffers"
        );

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn epoch_millis_is_current() {
        let now = epoch_millis();
        assert!(now > 1_700_000_000_000, "epoch millis look wrong: {now}");
    }
}
