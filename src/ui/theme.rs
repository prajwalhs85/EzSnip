use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

use crate::ui::tray::to_wide_null;

/// Centralized UI configuration constants for easy adjustment.
pub struct UiConfig;

impl UiConfig {
    pub const NOTIFICATION_DURATION_MS: u32 = 3000;
    pub const NOTIFICATION_WIDTH: i32 = 376;
    pub const NOTIFICATION_HEIGHT: i32 = 128;
    pub const NOTIFICATION_MARGIN: i32 = 16;
    pub const CORNER_RADIUS: i32 = 12;
    pub const BUTTON_RADIUS: i32 = 7;
    pub const THUMBNAIL_CACHE_CAPACITY: usize = 64;
    pub const THUMBNAIL_MAX_W: u32 = 160;
    pub const THUMBNAIL_MAX_H: u32 = 100;
    pub const FONT_FAMILY: &'static str = "Segoe UI";
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub is_dark: bool,
    pub transparency_enabled: bool,
    pub bg: COLORREF,
    pub surface: COLORREF,
    pub surface_alt: COLORREF,
    pub border: COLORREF,
    pub text_primary: COLORREF,
    pub text_secondary: COLORREF,
    pub accent: COLORREF,
    pub accent_border: COLORREF,
    pub success: COLORREF,
    pub warning: COLORREF,
    pub error: COLORREF,
}

impl Theme {
    pub fn dark() -> Self {
        // COLORREF is 0x00BBGGRR
        Self {
            is_dark: true,
            transparency_enabled: is_system_transparency_enabled(),
            bg: COLORREF(0x00201C1A),
            surface: COLORREF(0x002C2623),
            surface_alt: COLORREF(0x003B332F),
            border: COLORREF(0x00544A44),
            text_primary: COLORREF(0x00F5F5F5),
            text_secondary: COLORREF(0x00B8B0AA),
            accent: COLORREF(0x00D47800),        // #0078D4
            accent_border: COLORREF(0x00F8BD38), // #38BDF8
            success: COLORREF(0x006CE05A),       // #5AE06C
            warning: COLORREF(0x003BB5F5),       // #F5B53B
            error: COLORREF(0x005E5EEB),         // #EB5E5E
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            transparency_enabled: is_system_transparency_enabled(),
            bg: COLORREF(0x00F5F3F2),
            surface: COLORREF(0x00FFFFFF),
            surface_alt: COLORREF(0x00EAE6E4),
            border: COLORREF(0x00CCC6C2),
            text_primary: COLORREF(0x001E1C1A),
            text_secondary: COLORREF(0x005C5652),
            accent: COLORREF(0x00D47800),
            accent_border: COLORREF(0x00B55E00),
            success: COLORREF(0x002D8A2E),
            warning: COLORREF(0x00007A9E),
            error: COLORREF(0x002B2BC4),
        }
    }

    pub fn from_system() -> Self {
        if is_system_light_theme() {
            Self::light()
        } else {
            Self::dark()
        }
    }
}

/// Applies Windows 11 dark/light title bar, rounded corners, and native backdrop
/// with safe opaque fallback when transparency is disabled or unsupported.
pub fn apply_native_window_theme(hwnd: HWND, theme: &Theme, rounded_corners: bool) {
    unsafe {
        let dark_val: i32 = i32::from(theme.is_dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const i32 as *const std::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );

        if rounded_corners {
            // DWMWA_WINDOW_CORNER_PREFERENCE = 33, DWMWCP_ROUND = 2
            let corner_pref: u32 = 2;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(33),
                &corner_pref as *const u32 as *const std::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }

        // DWMWA_SYSTEMBACKDROP_TYPE = 38: DWMSBT_MAINWINDOW = 2, DWMSBT_NONE = 1 (opaque fallback)
        let backdrop: u32 = if theme.transparency_enabled { 2 } else { 1 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(38),
            &backdrop as *const u32 as *const std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn read_personalize_dword(name: &str, default_val: bool) -> bool {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = to_wide_null(name);
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;

    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };

    if status.is_ok() {
        data != 0
    } else {
        default_val
    }
}

/// Reads Windows `AppsUseLightTheme` (read-only) to follow system light/dark mode.
pub fn is_system_light_theme() -> bool {
    read_personalize_dword("AppsUseLightTheme", false)
}

/// Reads Windows `EnableTransparency` (read-only) for glass/backdrop vs opaque fallback.
pub fn is_system_transparency_enabled() -> bool {
    read_personalize_dword("EnableTransparency", true)
}
