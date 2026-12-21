use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect,
    RoundRect, SelectObject, SetBkMode, SetTextColor, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, IsWindow,
    LoadCursorW, PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, IDC_HAND,
    SW_RESTORE, SW_SHOW, WM_APP, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WNDCLASSEXW, WS_CAPTION, WS_OVERLAPPED,
    WS_SYSMENU,
};

use crate::settings::{AppSettings, CompositionPrefs, QualityProfile};
use crate::ui::theme::{apply_native_window_theme, Theme, UiConfig};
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

const SIZE_PRESETS_MB: [usize; 7] = [5, 10, 12, 19, 32, 64, 128];
const RETENTION_PRESETS: [Option<usize>; 5] = [None, Some(25), Some(50), Some(100), Some(200)];

struct UiBtn {
    id: usize,
    label: String,
    rect: RECT,
    accent: bool,
}

struct SettingsWindowState {
    owner_hwnd: HWND,
    theme: Theme,
    settings: AppSettings,
    comp_prefs: CompositionPrefs,
    hover_btn: Option<usize>,
    buttons: Vec<UiBtn>,
    font_bold: HFONT,
    font_regular: HFONT,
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
        let mut st = Self {
            owner_hwnd,
            theme,
            settings,
            comp_prefs,
            hover_btn: None,
            buttons: Vec::new(),
            font_bold,
            font_regular,
            client_w: 460,
            client_h: 446,
        };
        st.rebuild_layout();
        st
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
        });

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
        });
    }

    fn handle_button(&mut self, hwnd: HWND, id: usize) {
        match id {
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
                    self.settings.max_batch_items.saturating_sub(1).clamp(5, 30);
            }
            BTN_BATCH_INC => {
                self.settings.max_batch_items = (self.settings.max_batch_items + 1).clamp(5, 30);
            }
            BTN_TOGGLE_STARTUP => {
                self.settings.launch_at_startup = !self.settings.launch_at_startup;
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

        let rows = [
            (22, "Batch Capture (Win+Shift+A)"),
            (66, "Win+Shift+S Behavior"),
            (112, "Composition Quality Profile"),
            (158, "Max Combined PNG Size"),
            (204, "Notification Auto-Dismiss"),
            (250, "History Retention Limit"),
            (296, "Active Batch Limit (5-30)"),
            (342, "Launch at Windows Startup"),
        ];
        for (y, label) in rows {
            let mut r = RECT {
                left: 20,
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
        for (y, val) in [
            (158, format!("{mb} MB")),
            (204, dur),
            (250, ret),
            (
                296,
                format!("{} items", self.settings.max_batch_items.clamp(5, 30)),
            ),
        ] {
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

        for btn in &self.buttons {
            let hovered = self.hover_btn == Some(btn.id);
            let fill = if btn.accent || hovered {
                self.theme.accent
            } else {
                self.theme.surface_alt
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
                if btn.accent || hovered {
                    COLORREF(0x00FFFFFF)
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

    pub fn open_or_focus(
        &mut self,
        owner_hwnd: HWND,
        theme: Theme,
        settings: AppSettings,
        comp_prefs: CompositionPrefs,
    ) {
        if let Some(hwnd) = self.hwnd {
            unsafe {
                if IsWindow(hwnd).as_bool() {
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
            let state = Box::new(SettingsWindowState::new(
                owner_hwnd, theme, settings, comp_prefs,
            ));
            let state_ptr = Box::into_raw(state);
            let title = to_wide_null("EzSnip — Settings");

            let Ok(hwnd) = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                240,
                140,
                476,
                486,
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
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
