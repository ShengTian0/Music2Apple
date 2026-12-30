use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use chrono::Local;
use serde::{Deserialize, Serialize};

pub const MAX_LOG_LINES: usize = 300;

/// Log severity level matching the frontend CSS classes (`log-INFO`, `log-WARNING`, `log-ERROR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    Debug,
    Info,
    Warning,
    Error,
}

impl LogLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warning => "WARNING",
            LogLevel::Error => "ERROR",
        }
    }
}

/// Single log line displayed in Web/Desktop consoles.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub level: String,
    pub text: String,
}

/// Thread-safe ring buffer logger shared across core operations, Web console, and Tauri desktop.
#[derive(Debug, Clone)]
pub struct LogBuffer {
    inner: Arc<Mutex<VecDeque<LogEntry>>>,
    max_lines: usize,
    min_console_level: LogLevel,
    echo_stderr: bool,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(MAX_LOG_LINES, false, LogLevel::Info)
    }
}

impl LogBuffer {
    pub fn new(max_lines: usize, echo_stderr: bool, min_console_level: LogLevel) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::with_capacity(max_lines.min(MAX_LOG_LINES)))),
            max_lines,
            min_console_level,
            echo_stderr,
        }
    }

    pub fn push(&self, level: LogLevel, message: impl AsRef<str>) {
        let now = Local::now();
        let msg = message.as_ref();
        let formatted_short = format!("{} [{}] {}", now.format("%H:%M:%S"), level.as_str(), msg);

        if self.echo_stderr && level >= self.min_console_level {
            eprintln!("{} [{}] {}", now.format("%Y-%m-%d %H:%M:%S"), level.as_str(), msg);
        }

        if level == LogLevel::Debug && self.min_console_level > LogLevel::Debug {
            return;
        }

        if let Ok(mut buf) = self.inner.lock() {
            while buf.len() >= self.max_lines {
                buf.pop_front();
            }
            buf.push_back(LogEntry {
                level: level.as_str().to_string(),
                text: formatted_short,
            });
        }
    }

    pub fn debug(&self, msg: impl AsRef<str>) {
        self.push(LogLevel::Debug, msg);
    }

    pub fn info(&self, msg: impl AsRef<str>) {
        self.push(LogLevel::Info, msg);
    }

    pub fn warn(&self, msg: impl AsRef<str>) {
        self.push(LogLevel::Warning, msg);
    }

    pub fn error(&self, msg: impl AsRef<str>) {
        self.push(LogLevel::Error, msg);
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        self.inner
            .lock()
            .map(|buf| buf.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut buf) = self.inner.lock() {
            buf.clear();
        }
    }
}
