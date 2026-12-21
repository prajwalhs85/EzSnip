use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetDC, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, ReleaseDC, RoundRect, SelectObject,
    SetBkMode, SetTextColor, SetWindowRgn, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DIB_RGB_COLORS,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL,
    FW_SEMIBOLD, HBITMAP, HDC, HFONT, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, IsWindow,
    KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SetCursor, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_APP, WM_CREATE, WM_DESTROY,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_TIMER,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::CapturedImage;
use crate::logger::log_error;
use crate::ui::icons::{
    draw_tabler_icon, ICON_ARROW_BACK_UP, ICON_DOWNLOAD, ICON_EYE, ICON_LAYOUT_GRID,
    ICON_SQUARE_PLUS,
};
use crate::ui::theme::{apply_native_window_theme, Theme, UiConfig};
use crate::ui::tray::to_wide_null;

fn format_file_size(bytes: usize) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
}

unsafe fn draw_toast_icon(hdc: HDC, id: usize, x: i32, y: i32, color: COLORREF) {
    let icon = match id {
        BTN_PREVIEW => ICON_EYE,
        BTN_SAVE => ICON_DOWNLOAD,
        BTN_COLLECTION => ICON_LAYOUT_GRID,
        BTN_UNDO_BATCH => ICON_ARROW_BACK_UP,
        BTN_NEW_BATCH => ICON_SQUARE_PLUS,
        _ => return,
    };
    draw_tabler_icon(hdc, icon, x, y, 11, 1, color);
}

pub const WM_NOTIFICATION_ACTION: u32 = WM_APP + 10;
pub const NOTIFY_ACTION_PREVIEW: usize = 1;
pub const NOTIFY_ACTION_SAVE: usize = 2;
pub const NOTIFY_ACTION_COLLECTION: usize = 3;
pub const NOTIFY_ACTION_UNDO_BATCH: usize = 4;
pub const NOTIFY_ACTION_NEW_BATCH: usize = 5;

const TIMER_DISMISS: usize = 1;
const BTN_PREVIEW: usize = 1;
const BTN_SAVE: usize = 2;
const BTN_COLLECTION: usize = 3;
const BTN_CLOSE: usize = 4;
const BTN_UNDO_BATCH: usize = 5;
const BTN_NEW_BATCH: usize = 6;

pub enum NotificationContent {
    Success {
        png_bytes: Option<u64>,
        item_id: u64,
        thumbnail: CapturedImage,
        width: u32,
        height: u32,
        clipboard_ok: bool,
        clipboard_status: String,
        session_count: usize,
        duplicate_of: Option<u64>,
    },
    BatchSuccess {
        thumbnail: CapturedImage,
        width: u32,
        height: u32,
        clipboard_ok: bool,
        clipboard_status: String,
        batch_count: usize,
        batch_limit: usize,
        page_count: usize,
        generation: u64,
        png_bytes: usize,
    },
    Error {
        title: String,
        message: String,
    },
}

struct ToastButton {
    id: usize,
    label: &'static str,
    rect: RECT,
}

struct ToastState {
    owner_hwnd: HWND,
    theme: Theme,
    content: NotificationContent,
    thumb_dc: Option<HDC>,
    thumb_bmp: Option<HBITMAP>,
    thumb_w: i32,
    thumb_h: i32,
    font_bold: HFONT,
    font_regular: HFONT,
    buttons: Vec<ToastButton>,
    hover_btn: Option<usize>,
}

impl ToastState {
    fn new(owner_hwnd: HWND, theme: Theme, content: NotificationContent) -> Self {
        let (thumb_dc, thumb_bmp, thumb_w, thumb_h) = match &content {
            NotificationContent::Success { thumbnail, .. }
            | NotificationContent::BatchSuccess { thumbnail, .. } => unsafe {
                let screen_dc = GetDC(HWND::default());
                let dc = CreateCompatibleDC(screen_dc);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: thumbnail.width as i32,
                        biHeight: -(thumbnail.height as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    bmiColors: [Default::default()],
                };
                let mut ptr: *mut c_void = std::ptr::null_mut();
                let bmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0);
                ReleaseDC(HWND::default(), screen_dc);
                if let Ok(hbmp) = bmp {
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(
                            thumbnail.bgra.as_ptr(),
                            ptr as *mut u8,
                            thumbnail.bgra.len(),
                        );
                        SelectObject(dc, hbmp);
                        (
                            Some(dc),
                            Some(hbmp),
                            thumbnail.width as i32,
                            thumbnail.height as i32,
                        )
                    } else {
                        let _ = DeleteObject(hbmp);
                        let _ = DeleteDC(dc);
                        (None, None, 0, 0)
                    }
                } else {
                    let _ = DeleteDC(dc);
                    (None, None, 0, 0)
                }
            },
            NotificationContent::Error { .. } => (None, None, 0, 0),
        };

        let face = to_wide_null("Segoe UI");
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
                -12,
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

        let w = UiConfig::NOTIFICATION_WIDTH;
        let h = UiConfig::NOTIFICATION_HEIGHT;
        let mut buttons = vec![ToastButton {
            id: BTN_CLOSE,
            label: "×",
            rect: RECT {
                left: w - 30,
                top: 8,
                right: w - 8,
                bottom: 28,
            },
        }];

        match content {
            NotificationContent::Success { .. } => {
                let btn_y = h - 34;
                let btn_h = 24;
                buttons.push(ToastButton {
                    id: BTN_PREVIEW,
                    label: "Preview",
                    rect: RECT {
                        left: 112,
                        top: btn_y,
                        right: 178,
                        bottom: btn_y + btn_h,
                    },
                });
                buttons.push(ToastButton {
                    id: BTN_SAVE,
                    label: "Save",
                    rect: RECT {
                        left: 184,
                        top: btn_y,
                        right: 242,
                        bottom: btn_y + btn_h,
                    },
                });
                buttons.push(ToastButton {
                    id: BTN_COLLECTION,
                    label: "Collection",
                    rect: RECT {
                        left: 248,
                        top: btn_y,
                        right: w - 12,
                        bottom: btn_y + btn_h,
                    },
                });
            }
            NotificationContent::BatchSuccess { page_count, .. } => {
                let btn_y = h - 34;
                let btn_h = 24;
                buttons.push(ToastButton {
                    id: BTN_PREVIEW,
                    label: if page_count > 1 { "Pages" } else { "Preview" },
                    rect: RECT {
                        left: 112,
                        top: btn_y,
                        right: 176,
                        bottom: btn_y + btn_h,
                    },
                });
                buttons.push(ToastButton {
                    id: BTN_UNDO_BATCH,
                    label: "Undo Last",
                    rect: RECT {
                        left: 182,
                        top: btn_y,
                        right: 258,
                        bottom: btn_y + btn_h,
                    },
                });
                buttons.push(ToastButton {
                    id: BTN_NEW_BATCH,
                    label: "New Batch",
                    rect: RECT {
                        left: 264,
                        top: btn_y,
                        right: w - 12,
                        bottom: btn_y + btn_h,
                    },
                });
            }
            NotificationContent::Error { .. } => {}
        }

        Self {
            owner_hwnd,
            theme,
            content,
            thumb_dc,
            thumb_bmp,
            thumb_w,
            thumb_h,
            font_bold,
            font_regular,
            buttons,
            hover_btn: None,
        }
    }

    fn hit_test(&self, pt: POINT) -> Option<usize> {
        self.buttons
            .iter()
            .find(|b| {
                pt.x >= b.rect.left
                    && pt.x < b.rect.right
                    && pt.y >= b.rect.top
                    && pt.y < b.rect.bottom
            })
            .map(|b| b.id)
    }

    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let w = UiConfig::NOTIFICATION_WIDTH;
        let h = UiConfig::NOTIFICATION_HEIGHT;

        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = windows::Win32::Graphics::Gdi::CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp);

        // Background & rounded border
        let bg_brush = CreateSolidBrush(self.theme.bg);
        let full_rect = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        FillRect(mem_dc, &full_rect, bg_brush);
        let _ = DeleteObject(bg_brush);

        let border_pen = CreatePen(PS_SOLID, 1, self.theme.border);
        let surface_brush = CreateSolidBrush(self.theme.surface);
        let old_pen = SelectObject(mem_dc, border_pen);
        let old_brush = SelectObject(mem_dc, surface_brush);
        let _ = RoundRect(
            mem_dc,
            0,
            0,
            w - 1,
            h - 1,
            UiConfig::CORNER_RADIUS * 2,
            UiConfig::CORNER_RADIUS * 2,
        );
        SelectObject(mem_dc, old_brush);
        SelectObject(mem_dc, old_pen);
        let _ = DeleteObject(surface_brush);
        let _ = DeleteObject(border_pen);

        let _ = SetBkMode(mem_dc, TRANSPARENT);

        match &self.content {
            NotificationContent::Success {
                png_bytes,
                width,
                height,
                clipboard_ok,
                clipboard_status,
                session_count,
                duplicate_of,
                ..
            } => {
                // Thumbnail box on the left
                let box_x = 12;
                let box_y = 14;
                let box_w = 88;
                let box_h = 96;
                let thumb_bg = CreateSolidBrush(self.theme.surface_alt);
                let thumb_rect = RECT {
                    left: box_x,
                    top: box_y,
                    right: box_x + box_w,
                    bottom: box_y + box_h,
                };
                FillRect(mem_dc, &thumb_rect, thumb_bg);
                let _ = DeleteObject(thumb_bg);

                if let Some(tdc) = self.thumb_dc {
                    let scale = (box_w as f64 / self.thumb_w.max(1) as f64)
                        .min(box_h as f64 / self.thumb_h.max(1) as f64)
                        .min(1.0);
                    let dw = ((self.thumb_w as f64 * scale).round() as i32).max(1);
                    let dh = ((self.thumb_h as f64 * scale).round() as i32).max(1);
                    let dx = box_x + (box_w - dw) / 2;
                    let dy = box_y + (box_h - dh) / 2;
                    let _ = windows::Win32::Graphics::Gdi::StretchBlt(
                        mem_dc,
                        dx,
                        dy,
                        dw,
                        dh,
                        tdc,
                        0,
                        0,
                        self.thumb_w,
                        self.thumb_h,
                        SRCCOPY,
                    );
                }

                // Line 1: Dimensions
                let old_font = SelectObject(mem_dc, self.font_bold);
                let _ = SetTextColor(mem_dc, self.theme.text_primary);
                let mut r1 = RECT {
                    left: 112,
                    top: 12,
                    right: w - 34,
                    bottom: 32,
                };
                let mut t1: Vec<u16> = format!(
                    "{width}×{height} • {} B • 1 page",
                    png_bytes.map_or_else(|| "?".into(), |n| n.to_string())
                )
                .encode_utf16()
                .collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t1,
                    &mut r1,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                // Line 2: Clipboard status
                SelectObject(mem_dc, self.font_regular);
                let status_color = if *clipboard_ok {
                    self.theme.success
                } else {
                    self.theme.error
                };
                let _ = SetTextColor(mem_dc, status_color);
                let mut r2 = RECT {
                    left: 112,
                    top: 34,
                    right: w - 12,
                    bottom: 52,
                };
                let mut t2: Vec<u16> = clipboard_status.encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t2,
                    &mut r2,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                // Line 3: Session count (+ duplicate indicator)
                let sess_color = if duplicate_of.is_some() {
                    self.theme.warning
                } else {
                    self.theme.text_secondary
                };
                let _ = SetTextColor(mem_dc, sess_color);
                let sess_text = match (duplicate_of, png_bytes) {
                    (Some(orig), Some(b)) => format!(
                        "Session: {session_count} • Dup #{orig} • {}",
                        format_file_size(*b as usize)
                    ),
                    (Some(orig), None) => {
                        format!("Session: {session_count} • Duplicate of #{orig}")
                    }
                    (None, Some(b)) => format!(
                        "Session: {session_count} • {}",
                        format_file_size(*b as usize)
                    ),
                    (None, None) => format!("Session: {session_count} in collection"),
                };
                let mut r3 = RECT {
                    left: 112,
                    top: 54,
                    right: w - 12,
                    bottom: 74,
                };
                let mut t3: Vec<u16> = sess_text.encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t3,
                    &mut r3,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(mem_dc, old_font);
            }
            NotificationContent::BatchSuccess {
                width,
                height,
                clipboard_ok,
                clipboard_status,
                batch_count,
                batch_limit,
                page_count,
                png_bytes,
                ..
            } => {
                let box_x = 12;
                let box_y = 14;
                let box_w = 88;
                let box_h = 96;
                let thumb_bg = CreateSolidBrush(self.theme.surface_alt);
                let thumb_rect = RECT {
                    left: box_x,
                    top: box_y,
                    right: box_x + box_w,
                    bottom: box_y + box_h,
                };
                FillRect(mem_dc, &thumb_rect, thumb_bg);
                let _ = DeleteObject(thumb_bg);

                if let Some(tdc) = self.thumb_dc {
                    let scale = (box_w as f64 / self.thumb_w.max(1) as f64)
                        .min(box_h as f64 / self.thumb_h.max(1) as f64)
                        .min(1.0);
                    let dw = ((self.thumb_w as f64 * scale).round() as i32).max(1);
                    let dh = ((self.thumb_h as f64 * scale).round() as i32).max(1);
                    let dx = box_x + (box_w - dw) / 2;
                    let dy = box_y + (box_h - dh) / 2;
                    let _ = windows::Win32::Graphics::Gdi::StretchBlt(
                        mem_dc,
                        dx,
                        dy,
                        dw,
                        dh,
                        tdc,
                        0,
                        0,
                        self.thumb_w,
                        self.thumb_h,
                        SRCCOPY,
                    );
                }

                let old_font = SelectObject(mem_dc, self.font_bold);
                let _ = SetTextColor(mem_dc, self.theme.text_primary);
                let mut r1 = RECT {
                    left: 112,
                    top: 12,
                    right: w - 34,
                    bottom: 32,
                };
                let title_str = if *batch_count >= *batch_limit {
                    format!("{batch_count}/{batch_limit} (Full) • 1/{page_count} pages")
                } else {
                    format!("{batch_count}/{batch_limit} captures • 1/{page_count} pages")
                };
                let mut t1: Vec<u16> = title_str.encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t1,
                    &mut r1,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                SelectObject(mem_dc, self.font_regular);
                let status_color = if *clipboard_ok {
                    self.theme.success
                } else {
                    self.theme.error
                };
                let _ = SetTextColor(mem_dc, status_color);
                let mut r2 = RECT {
                    left: 112,
                    top: 34,
                    right: w - 12,
                    bottom: 52,
                };
                let mut t2: Vec<u16> = clipboard_status.encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t2,
                    &mut r2,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                let _ = SetTextColor(mem_dc, self.theme.text_secondary);
                let mut r3 = RECT {
                    left: 112,
                    top: 54,
                    right: w - 12,
                    bottom: 74,
                };
                let mut t3: Vec<u16> = format!(
                    "{width} × {height}  •  {} PNG",
                    format_file_size(*png_bytes)
                )
                .encode_utf16()
                .collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t3,
                    &mut r3,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(mem_dc, old_font);
            }
            NotificationContent::Error { title, message } => {
                let old_font = SelectObject(mem_dc, self.font_bold);
                let _ = SetTextColor(mem_dc, self.theme.error);
                let mut r1 = RECT {
                    left: 16,
                    top: 16,
                    right: w - 36,
                    bottom: 38,
                };
                let mut t1: Vec<u16> = title.encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t1,
                    &mut r1,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                SelectObject(mem_dc, self.font_regular);
                let _ = SetTextColor(mem_dc, self.theme.text_primary);
                let mut r2 = RECT {
                    left: 16,
                    top: 44,
                    right: w - 16,
                    bottom: h - 16,
                };
                let mut t2: Vec<u16> = message.encode_utf16().collect();
                let _ = DrawTextW(
                    mem_dc,
                    &mut t2,
                    &mut r2,
                    DT_LEFT | windows::Win32::Graphics::Gdi::DT_WORDBREAK,
                );
                SelectObject(mem_dc, old_font);
            }
        }

        // Draw buttons
        let old_font = SelectObject(mem_dc, self.font_regular);
        for btn in &self.buttons {
            let hovered = self.hover_btn == Some(btn.id);
            if btn.id != BTN_CLOSE || hovered {
                let fill = if hovered {
                    self.theme.accent
                } else {
                    self.theme.surface_alt
                };
                let b_brush = CreateSolidBrush(fill);
                let b_pen = CreatePen(PS_SOLID, 1, self.theme.border);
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
            }

            let txt_col = if hovered {
                windows::Win32::Foundation::COLORREF(0x00FFFFFF)
            } else if btn.id == BTN_CLOSE {
                self.theme.text_secondary
            } else {
                self.theme.text_primary
            };
            if btn.id != BTN_CLOSE {
                draw_toast_icon(mem_dc, btn.id, btn.rect.left + 6, btn.rect.top + 7, txt_col);
            }
            let _ = SetTextColor(mem_dc, txt_col);
            let mut r = if btn.id != BTN_CLOSE {
                RECT {
                    left: btn.rect.left + 16,
                    top: btn.rect.top,
                    right: btn.rect.right - 2,
                    bottom: btn.rect.bottom,
                }
            } else {
                btn.rect
            };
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

impl Drop for ToastState {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font_bold);
            let _ = DeleteObject(self.font_regular);
            if let Some(bmp) = self.thumb_bmp.take() {
                let _ = DeleteObject(bmp);
            }
            if let Some(dc) = self.thumb_dc.take() {
                let _ = DeleteDC(dc);
            }
        }
    }
}

#[derive(Default)]
pub struct NotificationManager {
    active_hwnd: Option<HWND>,
}

impl NotificationManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hides and destroys any currently visible notification immediately.
    /// Must be called before starting a subsequent screen capture.
    pub fn hide(&mut self) {
        if let Some(hwnd) = self.active_hwnd.take() {
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }

    pub fn show(
        &mut self,
        owner_hwnd: HWND,
        theme: Theme,
        content: NotificationContent,
        duration_ms: u32,
    ) {
        self.hide();

        let class_name = to_wide_null("EzSnipToastClass");
        let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(toast_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };

        unsafe {
            RegisterClassExW(&wc);

            let mut cursor_pt = POINT::default();
            let _ = GetCursorPos(&mut cursor_pt);
            let hmon = MonitorFromPoint(cursor_pt, MONITOR_DEFAULTTOPRIMARY);
            let mut mon_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let work_area = if GetMonitorInfoW(hmon, &mut mon_info).as_bool() {
                mon_info.rcWork
            } else {
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                }
            };

            let w = UiConfig::NOTIFICATION_WIDTH;
            let h = UiConfig::NOTIFICATION_HEIGHT;
            let x = work_area.right - w - UiConfig::NOTIFICATION_MARGIN;
            let y = work_area.bottom - h - UiConfig::NOTIFICATION_MARGIN;

            let state = Box::new(ToastState::new(owner_hwnd, theme, content));
            let state_ptr = Box::into_raw(state);

            let title = to_wide_null("EzSnip Notification");
            let hwnd = match CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                hinstance,
                Some(state_ptr as *const c_void),
            ) {
                Ok(h) => h,
                Err(e) => {
                    log_error("notification", &format!("CreateWindowExW failed: {e}"));
                    drop(Box::from_raw(state_ptr));
                    return;
                }
            };

            let rgn = CreateRoundRectRgn(
                0,
                0,
                w + 1,
                h + 1,
                UiConfig::CORNER_RADIUS * 2,
                UiConfig::CORNER_RADIUS * 2,
            );
            let _ = SetWindowRgn(hwnd, rgn, true);
            apply_native_window_theme(hwnd, &theme, true);

            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if let Err(e) = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) {
                log_error(
                    "notification",
                    &format!("SetWindowPos(HWND_TOPMOST) failed: {e}"),
                );
            }
            let _ = InvalidateRect(hwnd, None, false);
            let _ = UpdateWindow(hwnd);

            if SetTimer(hwnd, TIMER_DISMISS, duration_ms.clamp(1000, 10_000), None) == 0 {
                log_error("notification", "SetTimer(TIMER_DISMISS) failed");
            }
            self.active_hwnd = Some(hwnd);
        }
    }
}

impl Drop for NotificationManager {
    fn drop(&mut self) {
        self.hide();
    }
}

unsafe extern "system" fn toast_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ToastState;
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
        WM_TIMER => {
            if wparam.0 == TIMER_DISMISS {
                let _ = KillTimer(hwnd, TIMER_DISMISS);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let hit = state.hit_test(pt);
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
            if let Some(btn_id) = state.hit_test(pt) {
                let (item_id, is_batch) = match &state.content {
                    NotificationContent::Success { item_id, .. } => (*item_id as isize, false),
                    NotificationContent::BatchSuccess { .. } => (0, true),
                    NotificationContent::Error { .. } => (0, false),
                };
                match btn_id {
                    BTN_PREVIEW => {
                        let action = if is_batch {
                            NOTIFY_ACTION_COLLECTION
                        } else {
                            NOTIFY_ACTION_PREVIEW
                        };
                        let _ = PostMessageW(
                            state.owner_hwnd,
                            WM_NOTIFICATION_ACTION,
                            WPARAM(action),
                            LPARAM(item_id),
                        );
                    }
                    BTN_SAVE => {
                        let _ = PostMessageW(
                            state.owner_hwnd,
                            WM_NOTIFICATION_ACTION,
                            WPARAM(NOTIFY_ACTION_SAVE),
                            LPARAM(item_id),
                        );
                    }
                    BTN_COLLECTION => {
                        let _ = PostMessageW(
                            state.owner_hwnd,
                            WM_NOTIFICATION_ACTION,
                            WPARAM(NOTIFY_ACTION_COLLECTION),
                            LPARAM(0),
                        );
                    }
                    BTN_UNDO_BATCH => {
                        let _ = PostMessageW(
                            state.owner_hwnd,
                            WM_NOTIFICATION_ACTION,
                            WPARAM(NOTIFY_ACTION_UNDO_BATCH),
                            LPARAM(0),
                        );
                    }
                    BTN_NEW_BATCH => {
                        if let NotificationContent::BatchSuccess { generation, .. } = &state.content
                        {
                            post_new_batch(state.owner_hwnd, *generation);
                        }
                    }
                    BTN_CLOSE => {}
                    _ => {}
                }
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_DISMISS);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
pub(crate) fn post_new_batch(owner: HWND, generation: u64) {
    crate::logger::log_info("notification", "New Batch click: posting");
    let result = unsafe {
        PostMessageW(
            owner,
            WM_NOTIFICATION_ACTION,
            WPARAM(NOTIFY_ACTION_NEW_BATCH),
            LPARAM(generation as isize),
        )
    };
    crate::logger::log_info("notification", &format!("New Batch post: {result:?}"));
}
