use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

use crate::settings::AppSettings;
use crate::ui::tray::to_wide_null;

pub const DEFAULT_ACCENT_RGB: u32 = 0x00F9_7316; // #F97316 (Orange)

pub const ACCENT_PRESETS_RGB: [u32; 6] = [
    DEFAULT_ACCENT_RGB, // Orange #F97316
    0x0000_78D4,        // Windows Blue #0078D4
    0x0022_C55E,        // Emerald #22C55E
    0x008B_5CF6,        // Violet #8B5CF6
    0x00EC_4899,        // Pink #EC4899
    0x0006_B6D4,        // Cyan #06B6D4
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::System,
        }
    }
}

pub fn rgb_to_colorref(rgb: u32) -> COLORREF {
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    COLORREF((b << 16) | (g << 8) | r)
}

#[cfg(test)]
pub fn colorref_to_rgb(c: COLORREF) -> u32 {
    let r = c.0 & 0xFF;
    let g = (c.0 >> 8) & 0xFF;
    let b = (c.0 >> 16) & 0xFF;
    (r << 16) | (g << 8) | b
}

pub fn format_hex_rgb(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0x00FF_FFFF)
}

pub fn parse_hex_rgb(raw: &str) -> Option<u32> {
    let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

/// Computes readable foreground text (`#080808` or `#FAFAFA`) for any background color.
pub fn contrast_text_on(bg: COLORREF) -> COLORREF {
    let r = (bg.0 & 0xFF) as f32 / 255.0;
    let g = ((bg.0 >> 8) & 0xFF) as f32 / 255.0;
    let b = ((bg.0 >> 16) & 0xFF) as f32 / 255.0;
    let lin = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    if lum > 0.34 {
        rgb_to_colorref(0x0008_0808)
    } else {
        rgb_to_colorref(0x00FA_FAFA)
    }
}

fn adjust_accent_border(accent_rgb: u32, is_dark: bool) -> COLORREF {
    let r = ((accent_rgb >> 16) & 0xFF) as i32;
    let g = ((accent_rgb >> 8) & 0xFF) as i32;
    let b = (accent_rgb & 0xFF) as i32;
    let shift = if is_dark { 32 } else { -28 };
    let clamp = |v: i32| v.clamp(0, 255) as u32;
    let nr = clamp(r + shift);
    let ng = clamp(g + shift);
    let nb = clamp(b + shift);
    rgb_to_colorref((nr << 16) | (ng << 8) | nb)
}

/// Centralized UI configuration constants for easy adjustment.
pub struct UiConfig;

impl UiConfig {
    pub const NOTIFICATION_DURATION_MS: u32 = 3000;
    pub const NOTIFICATION_WIDTH: i32 = 376;
    pub const NOTIFICATION_HEIGHT: i32 = 128;
    pub const NOTIFICATION_MARGIN: i32 = 16;
    pub const CORNER_RADIUS: i32 = 8;
    pub const BUTTON_RADIUS: i32 = 4;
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
    pub accent_text: COLORREF,
    pub success: COLORREF,
    pub warning: COLORREF,
    pub error: COLORREF,
}

impl Theme {
    pub fn disabled_text(&self) -> COLORREF {
        let blend = |shift: u32| {
            (((self.text_secondary.0 >> shift & 255) * 7 + (self.surface.0 >> shift & 255) * 3)
                / 10)
                << shift
        };
        COLORREF(blend(0) | blend(8) | blend(16))
    }

    pub fn control_fill(&self, active: bool, hover: bool) -> COLORREF {
        if !active {
            return if hover {
                self.surface_alt
            } else {
                self.surface
            };
        }
        let weight: u32 = if hover { 24 } else { 14 };
        let channel = |shift: u32| {
            (((self.surface.0 >> shift & 255) * (100 - weight)
                + (self.accent.0 >> shift & 255) * weight)
                / 100)
                << shift
        };
        COLORREF(channel(0) | channel(8) | channel(16))
    }
    #[allow(dead_code)]
    pub fn dark() -> Self {
        Self::dark_with_accent(DEFAULT_ACCENT_RGB)
    }

    #[allow(dead_code)]
    pub fn light() -> Self {
        Self::light_with_accent(DEFAULT_ACCENT_RGB)
    }

    pub fn dark_with_accent(accent_rgb: u32) -> Self {
        let accent = rgb_to_colorref(accent_rgb);
        Self {
            is_dark: true,
            transparency_enabled: is_system_transparency_enabled(),
            bg: rgb_to_colorref(0x0008_0808), // 60% dominant #080808
            surface: rgb_to_colorref(0x0010_1010), // Raised surface #101010
            surface_alt: rgb_to_colorref(0x0016_1616),
            border: rgb_to_colorref(0x002A_2A2A), // Thin border #2A2A2A
            text_primary: rgb_to_colorref(0x00FA_FAFA), // 30% secondary #FAFAFA
            text_secondary: rgb_to_colorref(0x00A1_A1AA),
            accent,
            accent_border: adjust_accent_border(accent_rgb, true),
            accent_text: contrast_text_on(accent),
            success: rgb_to_colorref(0x004A_DE80),
            warning: rgb_to_colorref(0x00FB_BF24),
            error: rgb_to_colorref(0x00F8_7171),
        }
    }

    pub fn light_with_accent(accent_rgb: u32) -> Self {
        let accent = rgb_to_colorref(accent_rgb);
        Self {
            is_dark: false,
            transparency_enabled: is_system_transparency_enabled(),
            bg: rgb_to_colorref(0x00FA_FAFA), // 60% dominant #FAFAFA
            surface: rgb_to_colorref(0x00FF_FFFF), // Raised surface #FFFFFF
            surface_alt: rgb_to_colorref(0x00F1_F1F3),
            border: rgb_to_colorref(0x00D4_D4D8), // Thin border #D4D4D8
            text_primary: rgb_to_colorref(0x0008_0808), // 30% secondary #080808
            text_secondary: rgb_to_colorref(0x0052_525B), // Muted #52525B
            accent,
            accent_border: adjust_accent_border(accent_rgb, false),
            accent_text: contrast_text_on(accent),
            success: rgb_to_colorref(0x0016_A34A),
            warning: rgb_to_colorref(0x00B4_5309),
            error: rgb_to_colorref(0x00DC_2626),
        }
    }

    pub fn resolve(mode: ThemeMode, accent_rgb: u32) -> Self {
        let use_light = match mode {
            ThemeMode::System => is_system_light_theme(),
            ThemeMode::Dark => false,
            ThemeMode::Light => true,
        };
        if use_light {
            Self::light_with_accent(accent_rgb)
        } else {
            Self::dark_with_accent(accent_rgb)
        }
    }

    pub fn from_settings(settings: &AppSettings) -> Self {
        Self::resolve(settings.theme_mode, settings.accent_color_rgb)
    }

    #[allow(dead_code)]
    pub fn from_system() -> Self {
        Self::resolve(ThemeMode::System, DEFAULT_ACCENT_RGB)
    }
}

/// Applies Windows 11 dark/light title bar, rounded corners, and native backdrop
/// with safe opaque fallback when transparency is disabled or unsupported.
pub fn apply_native_window_theme(hwnd: HWND, theme: &Theme, rounded_corners: bool) {
    apply_material(hwnd, theme, rounded_corners, 2);
}

/// Request the transient DWM backdrop for short-lived notifications.
pub fn apply_toast_theme(hwnd: HWND, theme: &Theme) {
    apply_material(hwnd, theme, true, 3);
}

fn apply_material(hwnd: HWND, theme: &Theme, rounded_corners: bool, material: u32) {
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

        // DWMWA_BORDER_COLOR on Windows 11. Older builds retain the system frame.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(34),
            std::ptr::from_ref(&theme.border).cast(),
            std::mem::size_of::<COLORREF>() as u32,
        );
        // The GDI client stays fully painted even on systems without DWM materials.
        let set_backdrop = |value: u32| {
            DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(38),
                std::ptr::from_ref(&value).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if !theme.transparency_enabled || set_backdrop(material).is_err() {
            let _ = set_backdrop(1); // DWMSBT_NONE
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_60_30_10_and_contrast_helpers() {
        let dark = Theme::dark_with_accent(DEFAULT_ACCENT_RGB);
        assert_eq!(colorref_to_rgb(dark.bg), 0x0008_0808);
        assert_eq!(colorref_to_rgb(dark.surface), 0x0010_1010);
        assert_eq!(colorref_to_rgb(dark.text_primary), 0x00FA_FAFA);
        assert_eq!(colorref_to_rgb(dark.accent), 0x00F9_7316);

        let light = Theme::light_with_accent(DEFAULT_ACCENT_RGB);
        assert_eq!(colorref_to_rgb(light.bg), 0x00FA_FAFA);
        assert_eq!(colorref_to_rgb(light.text_primary), 0x0008_0808);

        assert_eq!(parse_hex_rgb("#f97316"), Some(0x00F9_7316));
        assert_eq!(parse_hex_rgb("0078D4"), Some(0x0000_78D4));
        assert_eq!(parse_hex_rgb("#12345"), None);
        assert_eq!(format_hex_rgb(0x00F9_7316), "#F97316");

        // Bright yellow accent gets dark text; deep navy gets light text.
        assert_eq!(
            colorref_to_rgb(contrast_text_on(rgb_to_colorref(0x00FA_CC15))),
            0x0008_0808
        );
        assert_eq!(
            colorref_to_rgb(contrast_text_on(rgb_to_colorref(0x001E_3A8A))),
            0x00FA_FAFA
        );
    }
}
