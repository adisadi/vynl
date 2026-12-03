//! Lightweight, zero-unsafe structured file logger writing timestamped diagnostic
//! records to `~/.local/state/vynl/vynl.log` without polluting the TUI terminal.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum log file size before truncating on open (`2 MiB`).
pub const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

/// Severity level for diagnostic log entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// Informational lifecycle message.
    Info,
    /// Recoverable warning.
    Warn,
    /// Non-fatal runtime error.
    Error,
}

impl LogLevel {
    /// Returns the uppercase ASCII tag for this level.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Thread-safe append-only file logger backed by `AppPaths::log_file`.
#[derive(Debug)]
pub struct FileLogger {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileLogger {
    /// Creates a new [`FileLogger`] targeting `path`.
    ///
    /// Automatically rotates (truncates) the file if it already exceeds [`MAX_LOG_BYTES`].
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if let Ok(meta) = fs::metadata(&path)
            && meta.len() > MAX_LOG_BYTES
        {
            let _ = fs::write(&path, b"");
        }
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    /// Returns the destination log file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends a single timestamped line to the log file (best-effort; never panics).
    pub fn log(&self, level: LogLevel, target: &str, message: &str) {
        let Ok(_guard) = self.lock.lock() else {
            return;
        };
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return;
        };

        let epoch_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let sanitized = message.replace(['\r', '\n'], " ");
        let _ = writeln!(
            file,
            "[{epoch_secs}] [{}] [{target}] {sanitized}",
            level.as_str()
        );
    }

    /// Convenience helper for [`LogLevel::Info`].
    pub fn info(&self, target: &str, message: &str) {
        self.log(LogLevel::Info, target, message);
    }

    /// Convenience helper for [`LogLevel::Warn`].
    pub fn warn(&self, target: &str, message: &str) {
        self.log(LogLevel::Warn, target, message);
    }

    /// Convenience helper for [`LogLevel::Error`].
    pub fn error(&self, target: &str, message: &str) {
        self.log(LogLevel::Error, target, message);
    }
}

struct CrateLogBridge {
    file: FileLogger,
    last_librespot_error: Mutex<Option<String>>,
}

static LOG_BRIDGE: OnceLock<CrateLogBridge> = OnceLock::new();

impl log::Log for CrateLogBridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        let target = metadata.target();
        let relevant = target.starts_with("librespot") || target.starts_with("vynl");
        relevant && metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            log::Level::Error => LogLevel::Error,
            log::Level::Warn => LogLevel::Warn,
            log::Level::Info | log::Level::Debug | log::Level::Trace => LogLevel::Info,
        };
        let message = record.args().to_string();
        if record.level() == log::Level::Error
            && record.target().starts_with("librespot")
            && !message.starts_with("Skipping to next track")
            && let Ok(mut slot) = self.last_librespot_error.lock()
        {
            *slot = Some(message.clone());
        }
        self.file.log(level, record.target(), &message);
    }

    fn flush(&self) {}
}

/// Installs the global `log` crate bridge writing `librespot*` and `vynl*` records
/// into `path` (never stdout/stderr). Safe to call more than once.
pub fn install_log_bridge(path: impl Into<PathBuf>) {
    let bridge = LOG_BRIDGE.get_or_init(|| CrateLogBridge {
        file: FileLogger::new(path),
        last_librespot_error: Mutex::new(None),
    });
    if log::set_logger(bridge).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// Consumes the most recent `librespot` `ERROR` diagnostic captured by the log bridge,
/// if any, so UI toasts can explain why a track failed to load.
#[must_use]
pub fn take_last_librespot_error() -> Option<String> {
    let bridge = LOG_BRIDGE.get()?;
    bridge
        .last_librespot_error
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{CrateLogBridge, FileLogger, LogLevel};
    use log::Log as _;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn writes_sanitized_timestamped_lines_to_disk() {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("vynl-logger-test-{}-{seq}", std::process::id()));
        let path = dir.join("vynl.log");
        let logger = FileLogger::new(&path);

        logger.info("startup", "launched live TUI");
        logger.warn("spotify", "rate limited\nretrying");
        logger.log(LogLevel::Error, "player", "device offline");

        let content = fs::read_to_string(&path);
        assert!(content.is_ok());
        if let Ok(text) = content {
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 3);
            assert!(lines[0].contains("[INFO] [startup] launched live TUI"));
            assert!(lines[1].contains("[WARN] [spotify] rate limited retrying"));
            assert!(lines[2].contains("[ERROR] [player] device offline"));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crate_log_bridge_captures_librespot_root_error_without_overwriting_on_skip() {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("vynl-bridge-test-{}-{seq}", std::process::id()));
        let path = dir.join("vynl.log");
        let bridge = CrateLogBridge {
            file: FileLogger::new(&path),
            last_librespot_error: std::sync::Mutex::new(None),
        };

        let root_record = log::Record::builder()
            .args(format_args!(
                "Unable to load encrypted file: StatusCode(530)"
            ))
            .level(log::Level::Error)
            .target("librespot_playback::player")
            .build();
        bridge.log(&root_record);

        let skip_record = log::Record::builder()
            .args(format_args!(
                "Skipping to next track, unable to load track <spotify:track:abc>: ()"
            ))
            .level(log::Level::Error)
            .target("librespot_playback::player")
            .build();
        bridge.log(&skip_record);

        let captured = bridge
            .last_librespot_error
            .lock()
            .ok()
            .and_then(|mut s| s.take());
        assert_eq!(
            captured.as_deref(),
            Some("Unable to load encrypted file: StatusCode(530)")
        );

        let content = fs::read_to_string(&path);
        assert!(content.is_ok());
        if let Ok(text) = content {
            assert!(text.contains("[ERROR] [librespot_playback::player] Unable to load encrypted"));
            assert!(text.contains("Skipping to next track"));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
