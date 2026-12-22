use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect,
    RoundRect, SelectObject, SetBkColor, SetBkMode, SetTextColor, BITMAPINFOHEADER,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DT_CENTER, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HBRUSH, HDC, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    GetWindowTextW, IsWindow, LoadCursorW, PostMessageW, RegisterClassExW, SendMessageW, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, CREATESTRUCTW, CS_HREDRAW,
    CS_VREDRAW, EN_CHANGE, ES_AUTOHSCROLL, ES_UPPERCASE, GWLP_USERDATA, HMENU, IDC_ARROW, IDC_HAND,
    SW_RESTORE, SW_SHOW, WM_APP, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFONT,
    WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};

use crate::settings::{AppSettings, CompositionPrefs, QualityProfile};
use crate::ui::theme::{
    apply_native_window_theme, format_hex_rgb, parse_hex_rgb, rgb_to_colorref, Theme, ThemeMode,
    UiConfig, ACCENT_PRESETS_RGB, DEFAULT_ACCENT_RGB,
};
use crate::ui::tray::to_wide_null;

pub const WM_SETTINGS_APPLIED: u32 = WM_APP + 15;

const BTN_TOGGLE_A: usize = 1;
const BTN_TOGGLE_S: usize = 2;
const BTN_PROFILE_CYCLE: usize = 3;
const BTN_LIMIT_DEC: usize = 4;
const BTN_LIMIT_INC: usize = 5;
const BTN_DUR_DEC: usize = 6;
const BTN_DUR_INC: usize = 7;
const BTN_RET_DEC: usize = 8;
const BTN_RET_INC: usize = 9;
const BTN_TOGGLE_STARTUP: usize = 10;
const BTN_SAVE: usize = 11;
const BTN_CANCEL: usize = 12;
const BTN_BATCH_DEC: usize = 13;
const BTN_BATCH_INC: usize = 14;
const BTN_THEME_MODE: usize = 15;
const BTN_RESET_APPEARANCE: usize = 16;

const BTN_SWATCH_BASE: usize = 100;
const IDC_HEX_EDIT: usize = 200;

const SIZE_PRESETS_MB: [usize; 7] = [5, 10, 12, 19, 32, 64, 128];
const RETENTION_PRESETS: [Option<usize>; 5] = [None, Some(25), Some(50), Some(100), Some(200)];

struct UiBtn {
    id: usize,
    label: String,
    rect: RECT,
    accent: bool,
    swatch_rgb: Option<u32>,
}

const NAV: usize = 30;
pub const SECTION_LIMITS: usize = 3;
const SECTIONS: [(&str, &[i32]); 5] = [
    ("Appearance", &[388, 434, 478]),
    ("Capture", &[204, 342]),
    ("Composition", &[112, 158]),
    ("Limits", &[296, 250]),
    ("Shortcuts", &[22, 66]),
];
// Map each original control row to the same position for painting and hit testing.
fn row_y(section: usize, row: i32) -> Option<i32> {
    SECTIONS[section]
        .1
        .iter()
        .position(|&id| id == row)
        .map(|i| 66 + 54 * i as i32)
}

struct SettingsWindowState {
    section: usize,
    owner_hwnd: HWND,
    theme: Theme,
    settings: AppSettings,
    comp_prefs: CompositionPrefs,
    hover_btn: Option<usize>,
    buttons: Vec<UiBtn>,
    font_bold: HFONT,
    font_regular: HFONT,
    hex_edit: HWND,
    edit_bg_brush: HBRUSH,
    updating_hex: bool,
    client_w: i32,
    client_h: i32,
}

impl SettingsWindowState {
    fn new(
        owner_hwnd: HWND,
        theme: Theme,
        settings: AppSettings,
        comp_prefs: CompositionPrefs,
    ) -> Self {
        let face = to_wide_null(UiConfig::FONT_FAMILY);
        let font_bold = unsafe {
            CreateFontW(
                -14,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                DEFAULT_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        let font_regular = unsafe {
            CreateFontW(
                -13,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                DEFAULT_QUALITY.0 as u32,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        let _ = std::mem::size_of::<BITMAPINFOHEADER>();
        let edit_bg_brush = unsafe { CreateSolidBrush(theme.surface) };
        let mut st = Self {
            owner_hwnd,
            theme,
            settings,
            comp_prefs,
            section: 0,
            hover_btn: None,
            buttons: Vec::new(),
            font_bold,
            font_regular,
            hex_edit: HWND::default(),
            edit_bg_brush,
            updating_hex: false,
            client_w: 460,
            client_h: 584,
        };
        st.rebuild_layout();
        st
    }

    fn refresh_live_theme(&mut self, hwnd: HWND) {
        self.theme = Theme::from_settings(&self.settings);
        unsafe {
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
            self.edit_bg_brush = CreateSolidBrush(self.theme.surface);
            apply_native_window_theme(hwnd, &self.theme, true);
            if !self.hex_edit.is_invalid() {
                let _ = InvalidateRect(self.hex_edit, None, true);
            }
        }
    }

    fn set_hex_edit_text(&mut self, hex: &str) {
        if !self.hex_edit.is_invalid() {
            self.updating_hex = true;
            let w = to_wide_null(hex);
            unsafe {
                let _ = SetWindowTextW(self.hex_edit, PCWSTR(w.as_ptr()));
            }
            self.updating_hex = false;
        }
    }

    fn rebuild_layout(&mut self) {
        self.buttons.clear();
        let right = self.client_w - 20;

        self.buttons.push(UiBtn {
            id: BTN_TOGGLE_A,
            label: if self.settings.intercept_win_shift_a {
                "Enabled".into()
            } else {
                "Disabled".into()
            },
            rect: RECT {
                left: right - 104,
                top: 22,
                right,
                bottom: 50,
            },
            accent: self.settings.intercept_win_shift_a,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_TOGGLE_S,
            label: if self.settings.intercept_win_shift_s {
                "EzSnip".into()
            } else {
                "Windows Default".into()
            },
            rect: RECT {
                left: right - 134,
                top: 66,
                right,
                bottom: 94,
            },
            accent: self.settings.intercept_win_shift_s,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_PROFILE_CYCLE,
            label: self.comp_prefs.profile.label().into(),
            rect: RECT {
                left: right - 134,
                top: 112,
                right,
                bottom: 140,
            },
            accent: true,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_LIMIT_DEC,
            label: "-".into(),
            rect: RECT {
                left: right - 134,
                top: 158,
                right: right - 102,
                bottom: 186,
            },
            accent: false,
            swatch_rgb: None,
        });
        self.buttons.push(UiBtn {
            id: BTN_LIMIT_INC,
            label: "+".into(),
            rect: RECT {
                left: right - 32,
                top: 158,
                right,
                bottom: 186,
            },
            accent: false,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_DUR_DEC,
            label: "-".into(),
            rect: RECT {
                left: right - 134,
                top: 204,
                right: right - 102,
                bottom: 232,
            },
            accent: false,
            swatch_rgb: None,
        });
        self.buttons.push(UiBtn {
            id: BTN_DUR_INC,
            label: "+".into(),
            rect: RECT {
                left: right - 32,
                top: 204,
                right,
                bottom: 232,
            },
            accent: false,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_RET_DEC,
            label: "-".into(),
            rect: RECT {
                left: right - 134,
                top: 250,
                right: right - 102,
                bottom: 278,
            },
            accent: false,
            swatch_rgb: None,
        });
        self.buttons.push(UiBtn {
            id: BTN_RET_INC,
            label: "+".into(),
            rect: RECT {
                left: right - 32,
                top: 250,
                right,
                bottom: 278,
            },
            accent: false,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_BATCH_DEC,
            label: "-".into(),
            rect: RECT {
                left: right - 134,
                top: 296,
                right: right - 102,
                bottom: 324,
            },
            accent: false,
            swatch_rgb: None,
        });
        self.buttons.push(UiBtn {
            id: BTN_BATCH_INC,
            label: "+".into(),
            rect: RECT {
                left: right - 32,
                top: 296,
                right,
                bottom: 324,
            },
            accent: false,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_TOGGLE_STARTUP,
            label: if self.settings.launch_at_startup {
                "On (Silent Tray)".into()
            } else {
                "Off".into()
            },
            rect: RECT {
                left: right - 134,
                top: 342,
                right,
                bottom: 370,
            },
            accent: self.settings.launch_at_startup,
            swatch_rgb: None,
        });

        self.buttons.push(UiBtn {
            id: BTN_THEME_MODE,
            label: self.settings.theme_mode.label().into(),
            rect: RECT {
                left: right - 134,
                top: 388,
                right,
                bottom: 416,
            },
            accent: true,
            swatch_rgb: None,
        });

        for (i, &rgb) in ACCENT_PRESETS_RGB.iter().enumerate() {
            let sx = right - 184 + (i as i32) * 30;
            self.buttons.push(UiBtn {
                id: BTN_SWATCH_BASE + i,
                label: String::new(),
                rect: RECT {
                    left: sx,
                    top: 436,
                    right: sx + 24,
                    bottom: 460,
                },
                accent: false,
                swatch_rgb: Some(rgb),
            });
        }

        self.buttons.push(UiBtn {
            id: BTN_RESET_APPEARANCE,
            label: "Reset Default".into(),
            rect: RECT {
                left: right - 110,
                top: 478,
                right,
                bottom: 504,
            },
            accent: false,
            swatch_rgb: None,
        });

        self.buttons.retain_mut(|btn| {
            let row = if btn.swatch_rgb.is_some() {
                434
            } else {
                btn.rect.top
            };
            let Some(y) = row_y(self.section, row) else {
                return false;
            };
            btn.rect.top += y - row;
            btn.rect.bottom += y - row;
            true
        });
        for (i, (label, _)) in SECTIONS.iter().enumerate() {
            let top = 18 + i as i32 * 40;
            self.buttons.push(UiBtn {
                id: NAV + i,
                label: label.to_string(),
                rect: RECT {
                    left: 12,
                    right: 156,
                    top,
                    bottom: top + 34,
                },
                accent: self.section == i,
                swatch_rgb: None,
            });
        }
        let bot_y = self.client_h - 46;
        self.buttons.push(UiBtn {
            id: BTN_CANCEL,
            label: "Cancel".into(),
            rect: RECT {
                left: right - 88,
                top: bot_y,
                right,
                bottom: bot_y + 32,
            },
            accent: false,
            swatch_rgb: None,
        });
        self.buttons.push(UiBtn {
            id: BTN_SAVE,
            label: "Save & Apply".into(),
            rect: RECT {
                left: right - 88 - 10 - 116,
                top: bot_y,
                right: right - 88 - 10,
                bottom: bot_y + 32,
            },
            accent: true,
            swatch_rgb: None,
        });
    }

    fn handle_button(&mut self, hwnd: HWND, id: usize) {
        match id {
            id if (NAV..NAV + SECTIONS.len()).contains(&id) => {
                self.section = id - NAV;
                unsafe {
                    let _ = ShowWindow(
                        self.hex_edit,
                        if self.section == 0 {
                            SW_SHOW
                        } else {
                            windows::Win32::UI::WindowsAndMessaging::SW_HIDE
                        },
                    );
                }
            }
            BTN_TOGGLE_A => {
                self.settings.intercept_win_shift_a = !self.settings.intercept_win_shift_a
            }
            BTN_TOGGLE_S => {
                self.settings.intercept_win_shift_s = !self.settings.intercept_win_shift_s
            }
            BTN_PROFILE_CYCLE => {
                self.comp_prefs.profile = match self.comp_prefs.profile {
                    QualityProfile::Balanced => QualityProfile::AiReadability,
                    QualityProfile::AiReadability => QualityProfile::Original,
                    QualityProfile::Original => QualityProfile::Compact,
                    QualityProfile::Compact => QualityProfile::Balanced,
                };
            }
            BTN_LIMIT_DEC | BTN_LIMIT_INC => {
                let cur_mb = (self.comp_prefs.max_png_bytes / 1_000_000).max(1);
                let idx = SIZE_PRESETS_MB
                    .iter()
                    .position(|&m| m >= cur_mb)
                    .unwrap_or(SIZE_PRESETS_MB.len() - 1);
                let next_idx = if id == BTN_LIMIT_DEC {
                    idx.saturating_sub(1)
                } else {
                    (idx + 1).min(SIZE_PRESETS_MB.len() - 1)
                };
                self.comp_prefs.max_png_bytes = SIZE_PRESETS_MB[next_idx] * 1_000_000;
            }
            BTN_DUR_DEC => {
                self.settings.notification_duration_ms = self
                    .settings
                    .notification_duration_ms
                    .saturating_sub(500)
                    .max(1000);
            }
            BTN_DUR_INC => {
                self.settings.notification_duration_ms =
                    (self.settings.notification_duration_ms + 500).min(10_000);
            }
            BTN_RET_DEC | BTN_RET_INC => {
                let idx = RETENTION_PRESETS
                    .iter()
                    .position(|&r| r == self.settings.max_session_items)
                    .unwrap_or(0);
                let next = if id == BTN_RET_DEC {
                    idx.saturating_sub(1)
                } else {
                    (idx + 1).min(RETENTION_PRESETS.len() - 1)
                };
                self.settings.max_session_items = RETENTION_PRESETS[next];
            }
            BTN_BATCH_DEC => {
                self.settings.max_batch_items =
                    self.settings.max_batch_items.saturating_sub(1).clamp(1, 30);
            }
            BTN_BATCH_INC => {
                self.settings.max_batch_items = (self.settings.max_batch_items + 1).clamp(1, 30);
            }
            BTN_TOGGLE_STARTUP => {
                self.settings.launch_at_startup = !self.settings.launch_at_startup;
            }
            BTN_THEME_MODE => {
                self.settings.theme_mode = self.settings.theme_mode.next();
                self.refresh_live_theme(hwnd);
            }
            BTN_RESET_APPEARANCE => {
                self.settings.theme_mode = ThemeMode::System;
                self.settings.accent_color_rgb = DEFAULT_ACCENT_RGB;
                self.set_hex_edit_text(&format_hex_rgb(DEFAULT_ACCENT_RGB));
                self.refresh_live_theme(hwnd);
            }
            id if (BTN_SWATCH_BASE..BTN_SWATCH_BASE + ACCENT_PRESETS_RGB.len()).contains(&id) => {
                let rgb = ACCENT_PRESETS_RGB[id - BTN_SWATCH_BASE];
                self.settings.accent_color_rgb = rgb;
                self.set_hex_edit_text(&format_hex_rgb(rgb));
                self.refresh_live_theme(hwnd);
            }
            BTN_CANCEL => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return;
            }
            BTN_SAVE => {
                let _ = self.settings.save(&AppSettings::default_path());
                let _ = self.comp_prefs.save(&CompositionPrefs::default_path());
                let _ = crate::settings::sync_windows_startup(self.settings.launch_at_startup);
                unsafe {
                    let _ =
                        PostMessageW(self.owner_hwnd, WM_SETTINGS_APPLIED, WPARAM(0), LPARAM(0));
                    let _ = DestroyWindow(hwnd);
                }
                return;
            }
            _ => {}
        }
        self.rebuild_layout();
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let w = self.client_w.max(1);
        let h = self.client_h.max(1);

        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp);

        let bg_brush = CreateSolidBrush(self.theme.bg);
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        FillRect(mem_dc, &full, bg_brush);
        let _ = DeleteObject(bg_brush);
        let _ = SetBkMode(mem_dc, TRANSPARENT);

        let old_font = SelectObject(mem_dc, self.font_bold);
        let _ = SetTextColor(mem_dc, self.theme.text_primary);

        let mut heading = RECT {
            left: 182,
            top: 12,
            right: w - 20,
            bottom: 50,
        };
        let _ = DrawTextW(
            mem_dc,
            &mut SECTIONS[self.section].0.encode_utf16().collect::<Vec<_>>(),
            &mut heading,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(mem_dc, self.font_regular);
        let rows = [
            (22, "Batch Capture (Win+Shift+A)"),
            (66, "Win+Shift+S Behavior"),
            (112, "Composition Quality Profile"),
            (158, "Max Combined PNG Size"),
            (204, "Notification Auto-Dismiss"),
            (250, "History Retention Limit"),
            (296, "Active Batch Limit (1-30)"),
            (342, "Launch at Windows Startup"),
            (388, "Appearance Theme"),
            (434, "Accent Color"),
            (478, "Hex color"),
        ];
        for (row, label) in rows {
            let Some(y) = row_y(self.section, row) else {
                continue;
            };
            let panel = RECT {
                left: 170,
                top: y - 11,
                right: w - 10,
                bottom: y + 39,
            };
            let brush = CreateSolidBrush(self.theme.surface);
            FillRect(mem_dc, &panel, brush);
            let _ = DeleteObject(brush);
            let mut r = RECT {
                left: 182,
                top: y,
                right: w - 160,
                bottom: y + 28,
            };
            let mut wide: Vec<u16> = label.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut wide,
                &mut r,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        }

        // Value readout labels between - and + buttons
        SelectObject(mem_dc, self.font_regular);
        let right = w - 20;
        let mb = (self.comp_prefs.max_png_bytes / 1_000_000).max(1);
        let dur = format!(
            "{:.1} s",
            self.settings.notification_duration_ms as f64 / 1000.0
        );
        let ret = match self.settings.max_session_items {
            Some(n) => format!("{n}"),
            None => "Unlimited".to_string(),
        };
        for (row, val) in [
            (158, format!("{mb} MB")),
            (204, dur),
            (250, ret),
            (
                296,
                format!("{} items", self.settings.max_batch_items.clamp(1, 30)),
            ),
        ] {
            let Some(y) = row_y(self.section, row) else {
                continue;
            };
            let mut vr = RECT {
                left: right - 100,
                top: y,
                right: right - 34,
                bottom: y + 28,
            };
            let mut wide: Vec<u16> = val.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut wide,
                &mut vr,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        let _ = SetTextColor(mem_dc, self.theme.text_secondary);
        let mut ref_rect = RECT {
            left: 20,
            top: h - 72,
            right: w - 20,
            bottom: h - 50,
        };
        let mut ref_wide: Vec<u16> =
            "Overlay: R/W/F/Tab Mode  •  N New Batch  •  S Save PNG  •  Esc Cancel"
                .encode_utf16()
                .collect();
        let _ = DrawTextW(
            mem_dc,
            &mut ref_wide,
            &mut ref_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        if self.section == 0 {
            let pv_rect = RECT {
                left: right - 216,
                top: 174,
                right: right - 118,
                bottom: 200,
            };
            let pv_brush = CreateSolidBrush(self.theme.accent);
            let pv_pen = CreatePen(PS_SOLID, 1, self.theme.accent_border);
            let ob = SelectObject(mem_dc, pv_brush);
            let op = SelectObject(mem_dc, pv_pen);
            let _ = RoundRect(
                mem_dc,
                pv_rect.left,
                pv_rect.top,
                pv_rect.right,
                pv_rect.bottom,
                UiConfig::BUTTON_RADIUS * 2,
                UiConfig::BUTTON_RADIUS * 2,
            );
            SelectObject(mem_dc, op);
            SelectObject(mem_dc, ob);
            let _ = DeleteObject(pv_brush);
            let _ = DeleteObject(pv_pen);
            let _ = SetTextColor(mem_dc, self.theme.accent_text);
            let mut pv_r = pv_rect;
            let mut pv_wide: Vec<u16> = "Preview".encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut pv_wide,
                &mut pv_r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        for btn in &self.buttons {
            let hovered = self.hover_btn == Some(btn.id);
            if let Some(rgb) = btn.swatch_rgb {
                let selected = self.settings.accent_color_rgb == rgb;
                let fill = rgb_to_colorref(rgb);
                let border = if selected || hovered {
                    self.theme.text_primary
                } else {
                    self.theme.border
                };
                let b_brush = CreateSolidBrush(fill);
                let b_pen = CreatePen(PS_SOLID, if selected { 2 } else { 1 }, border);
                let ob = SelectObject(mem_dc, b_brush);
                let op = SelectObject(mem_dc, b_pen);
                let _ = RoundRect(
                    mem_dc,
                    btn.rect.left,
                    btn.rect.top,
                    btn.rect.right,
                    btn.rect.bottom,
                    8,
                    8,
                );
                SelectObject(mem_dc, op);
                SelectObject(mem_dc, ob);
                let _ = DeleteObject(b_brush);
                let _ = DeleteObject(b_pen);
                continue;
            }
            let fill = if btn.id == BTN_SAVE && !hovered {
                self.theme.accent
            } else {
                self.theme.control_fill(btn.accent, hovered)
            };
            let border = if btn.accent {
                self.theme.accent_border
            } else {
                self.theme.border
            };
            let b_brush = CreateSolidBrush(fill);
            let b_pen = CreatePen(PS_SOLID, 1, border);
            let ob = SelectObject(mem_dc, b_brush);
            let op = SelectObject(mem_dc, b_pen);
            let _ = RoundRect(
                mem_dc,
                btn.rect.left,
                btn.rect.top,
                btn.rect.right,
                btn.rect.bottom,
                UiConfig::BUTTON_RADIUS * 2,
                UiConfig::BUTTON_RADIUS * 2,
            );
            SelectObject(mem_dc, op);
            SelectObject(mem_dc, ob);
            let _ = DeleteObject(b_brush);
            let _ = DeleteObject(b_pen);

            let _ = SetTextColor(
                mem_dc,
                if btn.id == BTN_SAVE && !hovered {
                    self.theme.accent_text
                } else {
                    self.theme.text_primary
                },
            );
            let mut r = btn.rect;
            let mut wide: Vec<u16> = btn.label.encode_utf16().collect();
            let _ = DrawTextW(
                mem_dc,
                &mut wide,
                &mut r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        SelectObject(mem_dc, old_font);

        let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(mem_bmp);
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

impl Drop for SettingsWindowState {
    fn drop(&mut self) {
        unsafe {
            if !self.edit_bg_brush.is_invalid() {
                let _ = DeleteObject(self.edit_bg_brush);
            }
            let _ = DeleteObject(self.font_bold);
            let _ = DeleteObject(self.font_regular);
        }
    }
}

#[derive(Default)]
pub struct SettingsWindowManager {
    hwnd: Option<HWND>,
}

impl SettingsWindowManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_or_focus_section(
        &mut self,
        owner_hwnd: HWND,
        theme: Theme,
        settings: AppSettings,
        comp_prefs: CompositionPrefs,
        section: usize,
    ) {
        let target_section = section.min(SECTIONS.len() - 1);
        if let Some(hwnd) = self.hwnd {
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsWindowState;
                    if !ptr.is_null() {
                        let st = &mut *ptr;
                        st.section = target_section;
                        if !st.hex_edit.is_invalid() {
                            let _ = ShowWindow(
                                st.hex_edit,
                                if target_section == 0 {
                                    SW_SHOW
                                } else {
                                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE
                                },
                            );
                        }
                        st.rebuild_layout();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                    return;
                }
            }
        }

        let class_name = to_wide_null("EzSnipSettingsWindowClass");
        let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };

        unsafe {
            RegisterClassExW(&wc);
            let mut state = Box::new(SettingsWindowState::new(
                owner_hwnd, theme, settings, comp_prefs,
            ));
            state.section = target_section;
            state.rebuild_layout();
            let state_ptr = Box::into_raw(state);
            let title = to_wide_null("EzSnip — Settings");

            let Ok(hwnd) = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                240,
                140,
                714,
                402,
                None,
                None,
                hinstance,
                Some(state_ptr as *const c_void),
            ) else {
                drop(Box::from_raw(state_ptr));
                return;
            };

            apply_native_window_theme(hwnd, &theme, true);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            self.hwnd = Some(hwnd);
        }
    }

    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }
}

impl Drop for SettingsWindowManager {
    fn drop(&mut self) {
        self.close();
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let st = &mut *(cs.lpCreateParams as *mut SettingsWindowState);
        st.client_w = r.right - r.left;
        st.client_h = r.bottom - r.top;
        let hex_initial = to_wide_null(&format_hex_rgb(st.settings.accent_color_rgb));
        let edit_class = to_wide_null("EDIT");
        if let Ok(hex_hwnd) = CreateWindowExW(
            Default::default(),
            PCWSTR(edit_class.as_ptr()),
            PCWSTR(hex_initial.as_ptr()),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    ES_AUTOHSCROLL as u32 | ES_UPPERCASE as u32,
                ),
            st.client_w - 20 - 306,
            175,
            82,
            24,
            hwnd,
            HMENU(IDC_HEX_EDIT as *mut c_void),
            cs.hInstance,
            None,
        ) {
            let _ = SendMessageW(
                hex_hwnd,
                WM_SETFONT,
                WPARAM(st.font_regular.0 as usize),
                LPARAM(1),
            );
            if st.section != 0 {
                let _ = ShowWindow(hex_hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
            }
            st.hex_edit = hex_hwnd;
        }
        st.rebuild_layout();
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsWindowState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(ptr));
        return LRESULT(0);
    }

    let state = &mut *ptr;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            state.paint(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let hit = state
                .buttons
                .iter()
                .find(|b| {
                    pt.x >= b.rect.left
                        && pt.x < b.rect.right
                        && pt.y >= b.rect.top
                        && pt.y < b.rect.bottom
                })
                .map(|b| b.id);
            if hit != state.hover_btn {
                state.hover_btn = hit;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let cursor_id = if state.hover_btn.is_some() {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            if let Ok(c) = LoadCursorW(None, cursor_id) {
                SetCursor(c);
            }
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            let pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            if let Some(btn_id) = state
                .buttons
                .iter()
                .find(|b| {
                    pt.x >= b.rect.left
                        && pt.x < b.rect.right
                        && pt.y >= b.rect.top
                        && pt.y < b.rect.bottom
                })
                .map(|b| b.id)
            {
                state.handle_button(hwnd, btn_id);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            SetTextColor(hdc, state.theme.text_primary);
            SetBkColor(hdc, state.theme.surface);
            LRESULT(state.edit_bg_brush.0 as isize)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == IDC_HEX_EDIT
                && code == EN_CHANGE
                && !state.updating_hex
                && !state.hex_edit.is_invalid()
            {
                let mut buf = [0u16; 16];
                let len = GetWindowTextW(state.hex_edit, &mut buf) as usize;
                let text = String::from_utf16_lossy(&buf[..len]);
                if let Some(rgb) = parse_hex_rgb(&text) {
                    if state.settings.accent_color_rgb != rgb {
                        state.settings.accent_color_rgb = rgb;
                        state.refresh_live_theme(hwnd);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
