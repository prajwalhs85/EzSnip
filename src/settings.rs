use std::fs;
use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ,
};

use crate::compose::BatchLayout;
use crate::ui::overlay::CaptureMode;
use crate::ui::theme::{format_hex_rgb, parse_hex_rgb, ThemeMode, DEFAULT_ACCENT_RGB};
use crate::ui::tray::to_wide_null;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityProfile {
    Balanced,
    AiReadability,
    Original,
    Compact,
}

impl QualityProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::AiReadability => "ai_readability",
            Self::Original => "original",
            Self::Compact => "compact",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::AiReadability => "AI Readability",
            Self::Original => "Original",
            Self::Compact => "Compact",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "ai_readability" => Self::AiReadability,
            "original" => Self::Original,
            "compact" => Self::Compact,
            _ => Self::Balanced,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionPrefs {
    pub profile: QualityProfile,
    pub max_png_bytes: usize,
}

impl Default for CompositionPrefs {
    fn default() -> Self {
        Self {
            profile: QualityProfile::Balanced,
            max_png_bytes: 19_000_000,
        }
    }
}

impl CompositionPrefs {
    pub fn default_path() -> PathBuf {
        AppSettings::default_path().with_file_name("composition.ini")
    }

    pub fn load(path: &Path) -> Self {
        let Ok(contents) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut prefs = Self::default();
        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "profile" => prefs.profile = QualityProfile::parse(v),
                    "max_png_bytes" => {
                        if let Ok(n) = v.trim().parse::<usize>() {
                            prefs.max_png_bytes = n.clamp(100_000, 128_000_000);
                        }
                    }
                    _ => {}
                }
            }
        }
        prefs
    }

    /// Saves `profile` and `max_png_bytes` to `composition.ini` while preserving any other keys.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create composition settings dir: {e}"))?;
        }
        let existing = fs::read_to_string(path).unwrap_or_default();
        let mut lines: Vec<String> = existing
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with("profile=") && !t.starts_with("max_png_bytes=")
            })
            .map(ToString::to_string)
            .collect();
        lines.push(format!("profile={}", self.profile.as_str()));
        lines.push(format!(
            "max_png_bytes={}",
            self.max_png_bytes.clamp(100_000, 128_000_000)
        ));
        let mut out = lines.join("\n");
        out.push('\n');
        fs::write(path, out).map_err(|e| format!("Failed to write composition.ini: {e}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub last_capture_mode: CaptureMode,
    /// Optional maximum number of items retained in the active history session (`None` = unlimited).
    pub max_session_items: Option<usize>,
    /// Optional EzSnip replacement for `Win+Shift+S` (default `false` -> Windows Snipping Tool).
    pub intercept_win_shift_s: bool,
    /// Batch capture shortcut `Win+Shift+A` (default `true`).
    pub intercept_win_shift_a: bool,
    pub automatic_scroll: bool,
    /// Preferred composition layout for batch captures.
    pub batch_layout: BatchLayout,
    /// Toast notification auto-dismiss duration in milliseconds (`1000..=10000`).
    pub notification_duration_ms: u32,
    /// Launch silently in system tray at Windows startup (`HKCU\...\Run`).
    pub launch_at_startup: bool,
    /// Active batch capacity limit (`1..=30`, default `10`). Independent of history retention.
    pub max_batch_items: usize,
    /// Appearance mode: System, Dark, or Light.
    pub theme_mode: ThemeMode,
    /// Accent color in `0x00RRGGBB` format (default `#F97316`).
    pub accent_color_rgb: u32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            last_capture_mode: CaptureMode::Region,
            max_session_items: None,
            intercept_win_shift_s: false,
            intercept_win_shift_a: true,
            automatic_scroll: true,
            batch_layout: BatchLayout::SmartGrid,
            notification_duration_ms: crate::ui::theme::UiConfig::NOTIFICATION_DURATION_MS,
            launch_at_startup: true,
            max_batch_items: 10,
            theme_mode: ThemeMode::System,
            accent_color_rgb: DEFAULT_ACCENT_RGB,
        }
    }
}

impl AppSettings {
    pub fn default_path() -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            PathBuf::from(local).join("EzSnip").join("settings.ini")
        } else {
            std::env::temp_dir().join("EzSnip").join("settings.ini")
        }
    }

    pub fn load(path: &Path) -> Self {
        let Ok(contents) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&contents)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create settings dir: {e}"))?;
        }
        fs::write(path, self.serialize()).map_err(|e| format!("Failed to write settings file: {e}"))
    }

    fn parse(contents: &str) -> Self {
        let mut settings = Self::default();
        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "last_capture_mode" => {
                        settings.last_capture_mode = match v.trim() {
                            "window" => CaptureMode::Window,
                            "fullscreen" => CaptureMode::Fullscreen,
                            _ => CaptureMode::Region,
                        };
                    }
                    "max_session_items" => {
                        if v.trim() == "none" || v.trim().is_empty() {
                            settings.max_session_items = None;
                        } else if let Ok(n) = v.trim().parse::<usize>() {
                            settings.max_session_items = if n > 0 { Some(n) } else { None };
                        }
                    }
                    "intercept_win_shift_s" => {
                        settings.intercept_win_shift_s = v.trim() == "true";
                    }
                    "automatic_scroll" => settings.automatic_scroll = v.trim() != "false",
                    "intercept_win_shift_a" => {
                        settings.intercept_win_shift_a = v.trim() != "false";
                    }
                    "batch_layout" => {
                        settings.batch_layout = match v.trim() {
                            "vertical" => BatchLayout::Vertical,
                            "horizontal" => BatchLayout::Horizontal,
                            _ => BatchLayout::SmartGrid,
                        };
                    }
                    "notification_duration_ms" => {
                        if let Ok(ms) = v.trim().parse::<u32>() {
                            settings.notification_duration_ms = ms.clamp(1000, 10_000);
                        }
                    }
                    "launch_at_startup" => {
                        settings.launch_at_startup = v.trim() == "true";
                    }
                    "max_batch_items" => {
                        if let Ok(n) = v.trim().parse::<usize>() {
                            settings.max_batch_items = n.clamp(1, 30);
                        }
                    }
                    "theme_mode" => {
                        settings.theme_mode = ThemeMode::parse(v);
                    }
                    "accent_color" => {
                        if let Some(rgb) = parse_hex_rgb(v) {
                            settings.accent_color_rgb = rgb;
                        }
                    }
                    _ => {}
                }
            }
        }
        settings
    }

    fn serialize(&self) -> String {
        let mode_str = match self.last_capture_mode {
            CaptureMode::Region => "region",
            CaptureMode::Window => "window",
            CaptureMode::Fullscreen => "fullscreen",
        };
        let retention_str = match self.max_session_items {
            Some(n) => n.to_string(),
            None => "none".to_string(),
        };
        let layout_str = match self.batch_layout {
            BatchLayout::SmartGrid => "smart_grid",
            BatchLayout::Vertical => "vertical",
            BatchLayout::Horizontal => "horizontal",
        };
        format!(
            "last_capture_mode={mode_str}\nmax_session_items={retention_str}\nintercept_win_shift_s={}\nintercept_win_shift_a={}\nautomatic_scroll={}\nbatch_layout={layout_str}\nnotification_duration_ms={}\nlaunch_at_startup={}\nmax_batch_items={}\ntheme_mode={}\naccent_color={}\n",
            self.intercept_win_shift_s,
            self.intercept_win_shift_a,
            self.automatic_scroll,
            self.notification_duration_ms.clamp(1000, 10_000),
            self.launch_at_startup,
            self.max_batch_items.clamp(1, 30),
            self.theme_mode.as_str(),
            format_hex_rgb(self.accent_color_rgb),
        )
    }
}

pub fn format_startup_command(exe: &Path) -> String {
    format!("\"{}\" --minimized", exe.display())
}

/// Registers or removes EzSnip from user-level Windows startup (`HKCU\...\Run`).
pub fn sync_windows_startup(enabled: bool) -> Result<(), String> {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = to_wide_null("EzSnip");

    // Prefer the per-user installation when a portable copy is also running.
    let command = if enabled {
        let installed = std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join(r"Programs\EzSnip\EzSnip.exe"));
        let exe = match installed.filter(|path| path.is_file()) {
            Some(path) => path,
            None => std::env::current_exe().map_err(|e| e.to_string())?,
        };
        Some(to_wide_null(&format_startup_command(&exe)))
    } else {
        None
    };

    unsafe {
        let mut hkey = HKEY::default();
        let open_res = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            PCWSTR::null(),
            Default::default(),
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if open_res.is_err() {
            return Err(format!("RegCreateKeyExW failed: {:?}", open_res));
        }

        let res = if let Some(cmd_wide) = command {
            let byte_len = (cmd_wide.len() * std::mem::size_of::<u16>()) as u32;
            let bytes =
                std::slice::from_raw_parts(cmd_wide.as_ptr() as *const u8, byte_len as usize);
            let set_res = RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(bytes));
            if set_res.is_ok() {
                Ok(())
            } else {
                Err(format!("RegSetValueExW failed: {:?}", set_res))
            }
        } else {
            let result = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            if result.is_ok() || result == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed: {result:?}"))
            }
        };

        let _ = RegCloseKey(hkey);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_limits() {
        for (raw, expected) in [("", 10), ("0", 1), ("1", 1), ("15", 15), ("31", 30)] {
            assert_eq!(
                AppSettings::parse(&format!("max_batch_items={raw}")).max_batch_items,
                expected
            );
        }
    }
    #[test]
    fn existing_settings_enable_automatic_scroll_unless_explicitly_disabled() {
        assert!(AppSettings::parse("intercept_win_shift_a=true").automatic_scroll);
        assert!(!AppSettings::parse("automatic_scroll=false").automatic_scroll);
    }

    #[test]
    fn default_startup_enabled_and_preserves_explicit_disable() {
        assert!(AppSettings::default().launch_at_startup);
        assert!(AppSettings::parse("intercept_win_shift_a=true").launch_at_startup);
        assert!(!AppSettings::parse("launch_at_startup=false").launch_at_startup);
        assert_eq!(
            format_startup_command(Path::new(r"C:\Program Files\EzSnip\EzSnip.exe")),
            r#""C:\Program Files\EzSnip\EzSnip.exe" --minimized"#
        );
    }

    #[test]
    fn settings_roundtrip_preserves_shortcuts_mode_and_layout() {
        let path = std::env::temp_dir().join(format!("ezsnip_settings_{}.ini", std::process::id()));
        let s = AppSettings {
            last_capture_mode: CaptureMode::Window,
            max_session_items: Some(50),
            intercept_win_shift_s: true,
            intercept_win_shift_a: false,
            automatic_scroll: false,
            batch_layout: BatchLayout::Horizontal,
            notification_duration_ms: 4500,
            launch_at_startup: true,
            max_batch_items: 22,
            theme_mode: ThemeMode::Dark,
            accent_color_rgb: 0x0022_C55E,
        };
        s.save(&path).unwrap();
        let loaded = AppSettings::load(&path);
        assert_eq!(loaded, s);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn composition_prefs_preserves_existing_keys() {
        let path =
            std::env::temp_dir().join(format!("ezsnip_comp_prefs_{}.ini", std::process::id()));
        fs::write(&path, "provider_edge=2048\nprofile=balanced\n").unwrap();
        let prefs = CompositionPrefs {
            profile: QualityProfile::AiReadability,
            max_png_bytes: 12_000_000,
        };
        prefs.save(&path).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("provider_edge=2048"));
        let loaded = CompositionPrefs::load(&path);
        assert_eq!(loaded, prefs);
        let _ = fs::remove_file(path);
    }
}
