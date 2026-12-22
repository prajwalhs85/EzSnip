use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_LOG_BYTES: u64 = 512 * 1024;

static LOG_LOCK: Mutex<()> = Mutex::new(());

pub fn log_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("EzSnip").join("ezsnip.log")
    } else {
        std::env::temp_dir().join("EzSnip").join("ezsnip.log")
    }
}

/// Initializes bounded diagnostic logging on startup.
pub fn init() {
    log_info(
        "startup",
        &format!(
            "EzSnip v{} ({}) diagnostic logger initialized",
            env!("EZSNIP_VERSION"),
            env!("EZSNIP_BUILD_ID")
        ),
    );
}

/// Logs a diagnostic event for notification, tray, session, batch, or hook lifecycle.
/// Never records screenshot pixel data or unrelated keyboard input.
pub fn log_event(level: &str, component: &str, message: &str) {
    let Ok(_guard) = LOG_LOCK.lock() else {
        return;
    };

    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let backup = path.with_extension("log.1");
            let _ = fs::remove_file(&backup);
            let _ = fs::rename(&path, &backup);
        }
    }

    let lt = unsafe { GetLocalTime() };
    let line = format!(
        "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}] [{}] [{}] {}\n",
        lt.wYear, lt.wMonth, lt.wDay, lt.wHour, lt.wMinute, lt.wSecond, level, component, message
    );

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = file.write_all(line.as_bytes());
    }
}

pub fn log_error(component: &str, message: &str) {
    log_event("ERROR", component, message);
}

pub fn log_info(component: &str, message: &str) {
    log_event("INFO", component, message);
}

/// Opt-in diagnostic build. Metadata only, no titles, pixels or key data.
pub fn scroll_trace(message: impl FnOnce() -> String) {
    if option_env!("EZSNIP_S32_TRACE") == Some("1") {
        log_info("s32", &message())
    }
}
