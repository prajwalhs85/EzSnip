use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, GetDC, GetMonitorInfoW,
    GetStockObject, InvalidateRect, MonitorFromPoint, ReleaseDC, RoundRect, SelectObject,
    SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, DIB_RGB_COLORS,
    DT_CENTER, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_SEMIBOLD, HBITMAP, HDC, HFONT, HOLLOW_BRUSH,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, ReleaseCapture, SetCapture, VK_1, VK_2, VK_3, VK_ESCAPE, VK_F, VK_L, VK_N, VK_R,
    VK_RETURN, VK_S, VK_TAB, VK_W,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, LoadCursorW, PostQuitMessage, RegisterClassExW, SetWindowPos, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, MSG,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETFOCUS,
    WM_SYSKEYDOWN, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::{find_window_at, CapturedImage, Rect, VirtualScreenSnapshot};
use crate::ui::theme::{Theme, UiConfig};
use crate::ui::tray::to_wide_null;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Region,
    Window,
    Fullscreen,
}

fn key_mode(current: CaptureMode, vk: u16) -> Option<CaptureMode> {
    if vk == VK_TAB.0 {
        Some(if current == CaptureMode::Region {
            CaptureMode::Window
        } else {
            CaptureMode::Region
        })
    } else if vk == VK_R.0 || vk == VK_1.0 {
        Some(CaptureMode::Region)
    } else if vk == VK_W.0 || vk == VK_2.0 {
        Some(CaptureMode::Window)
    } else if vk == VK_F.0 || vk == VK_3.0 {
        Some(CaptureMode::Fullscreen)
    } else {
        None
    }
}
#[test]
fn overlay_mode_keys() {
    use CaptureMode::*;
    assert_eq!(key_mode(Region, VK_TAB.0), Some(Window));
    assert_eq!(key_mode(Window, VK_TAB.0), Some(Region));
    assert_eq!(key_mode(Window, VK_R.0), Some(Region));
    assert_eq!(key_mode(Region, VK_W.0), Some(Window));
    assert_eq!(key_mode(Window, VK_F.0), Some(Fullscreen));
}

// Restrict diagnostics to supported controls during an active capture.
fn shortcut(vk: u16) -> Option<&'static str> {
    [
        (VK_TAB, "Tab"),
        (VK_ESCAPE, "Esc"),
        (VK_R, "R"),
        (VK_W, "W"),
        (VK_S, "S"),
        (VK_F, "F"),
        (VK_N, "N"),
        (VK_L, "L"),
        (VK_RETURN, "Enter"),
        (VK_1, "1"),
        (VK_2, "2"),
        (VK_3, "3"),
    ]
    .into_iter()
    .find_map(|(key, name)| (key.0 == vk).then_some(name))
}
fn trace_focus(hwnd: HWND, event: &str) {
    unsafe {
        crate::logger::log_info(
            "overlay",
            &format!(
                "{event} foreground={} focus={}",
                GetForegroundWindow() == hwnd,
                GetFocus() == hwnd
            ),
        );
    }
}
fn key_toggles_new_batch(vk: u16) -> bool {
    vk == VK_N.0
}

#[test]
fn overlay_new_batch_toggle_and_hints() {
    assert!(key_toggles_new_batch(VK_N.0));
    assert!(!key_toggles_new_batch(VK_TAB.0));
    assert_eq!(key_mode(CaptureMode::Region, VK_N.0), None);
}

#[test]
fn toolbar_layout_icon_only_controls_and_new_batch_toggle() {
    let bounds = Rect::new(0, 0, 1920, 1080);
    let (_tr_norm, btns_norm) = build_toolbar_layout(bounds, false);
    assert_eq!(btns_norm.len(), 5);
    assert!(!btns_norm.iter().any(|b| b.id == BTN_NEW_BATCH));
    assert!(!btns_norm.iter().any(|b| b.id == BTN_SCROLL));

    let (_tr_batch, btns_batch) = build_toolbar_layout(bounds, true);
    assert_eq!(btns_batch.len(), 6);
    let new_btn = btns_batch.iter().find(|b| b.id == BTN_NEW_BATCH).unwrap();
    assert_eq!(new_btn.tooltip, "New Batch (N)");
    assert!(!btns_batch.iter().any(|b| b.id == BTN_SCROLL));
    for b in &btns_batch {
        assert_eq!(b.rect.right - b.rect.left, 40);
        assert_eq!(b.rect.bottom - b.rect.top, 38);
    }
}
#[derive(Debug, Clone)]
pub struct CaptureResult {
    pub image: CapturedImage,
    pub save_png: bool,
    pub new_batch: bool,
    pub scroll: Option<Rect>,
}

struct ToolbarButton {
    id: usize,
    tooltip: &'static str,
    rect: RECT,
}

const BTN_REGION: usize = 1;
const BTN_WINDOW: usize = 2;
const BTN_FULLSCREEN: usize = 3;
const BTN_SAVE_PNG: usize = 4;
const BTN_CANCEL: usize = 5;
const BTN_NEW_BATCH: usize = 6;
const SCROLL_AVAILABLE: bool = false;
const BTN_SCROLL: usize = 7;

struct OverlayState {
    previous: Option<super::focus::Target>,
    snapshot: VirtualScreenSnapshot,
    batch_usage: Option<(usize, usize)>,
    scroll_enabled: bool,
    mode: CaptureMode,
    allow_new_batch: bool,
    new_batch: bool,
    save_png_after: bool,
    dragging: bool,
    drag_start: POINT,
    drag_current: POINT,
    hover_point: POINT,
    hover_btn: Option<usize>,
    selection: Option<Rect>,
    result: Option<CaptureResult>,
    cancelled: bool,

    orig_dc: HDC,
    orig_bmp: HBITMAP,
    dim_dc: HDC,
    dim_bmp: HBITMAP,
    back_dc: HDC,
    back_bmp: HBITMAP,
    font: HFONT,
    theme: Theme,

    buttons: Vec<ToolbarButton>,
    toolbar_rect: RECT,
}

impl OverlayState {
    fn new(
        snapshot: VirtualScreenSnapshot,
        initial_mode: CaptureMode,
        allow_new_batch: bool,
        theme: Theme,
    ) -> Result<Self, String> {
        let w = snapshot.bounds.width();
        let h = snapshot.bounds.height();

        unsafe {
            let screen_dc = GetDC(HWND::default());
            if screen_dc.is_invalid() {
                return Err("GetDC failed for overlay".to_string());
            }

            let orig_dc = CreateCompatibleDC(screen_dc);
            let dim_dc = CreateCompatibleDC(screen_dc);
            let back_dc = CreateCompatibleDC(screen_dc);

            let (orig_bmp, orig_ptr) = create_top_down_dib(screen_dc, w, h)?;
            let (dim_bmp, dim_ptr) = create_top_down_dib(screen_dc, w, h)?;
            let (back_bmp, _) = create_top_down_dib(screen_dc, w, h)?;

            ReleaseDC(HWND::default(), screen_dc);

            let byte_len = snapshot.image.bgra.len();
            std::ptr::copy_nonoverlapping(snapshot.image.bgra.as_ptr(), orig_ptr, byte_len);

            // Create dimmed background (45% brightness) for unselected areas.
            let dim_slice = std::slice::from_raw_parts_mut(dim_ptr, byte_len);
            for (dst, &src) in dim_slice.iter_mut().zip(snapshot.image.bgra.iter()) {
                *dst = ((src as u16 * 115) / 255) as u8;
            }

            SelectObject(orig_dc, orig_bmp);
            SelectObject(dim_dc, dim_bmp);
            SelectObject(back_dc, back_bmp);

            let font_face = to_wide_null(UiConfig::FONT_FAMILY);
            let font = CreateFontW(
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
                PCWSTR(font_face.as_ptr()),
            );

            let (toolbar_rect, buttons) = build_toolbar_layout(snapshot.bounds, allow_new_batch);

            let mut state = Self {
                previous: None,
                snapshot,
                mode: initial_mode,
                batch_usage: None,
                scroll_enabled: false,
                allow_new_batch,
                new_batch: false,
                save_png_after: false,
                dragging: false,
                drag_start: POINT::default(),
                drag_current: POINT::default(),
                hover_point: POINT::default(),
                hover_btn: None,
                selection: None,
                result: None,
                cancelled: false,
                orig_dc,
                orig_bmp,
                dim_dc,
                dim_bmp,
                back_dc,
                back_bmp,
                font,
                theme,
                buttons,
                toolbar_rect,
            };

            if initial_mode == CaptureMode::Fullscreen {
                state.selection = Some(monitor_rect_at(0, 0).unwrap_or(state.snapshot.bounds));
            }

            Ok(state)
        }
    }

    fn client_to_virtual(&self, pt: POINT) -> POINT {
        POINT {
            x: self.snapshot.bounds.left + pt.x,
            y: self.snapshot.bounds.top + pt.y,
        }
    }

    fn update_hover(&mut self, client_pt: POINT) {
        self.hover_point = client_pt;
        self.hover_btn = self.hit_test_toolbar(client_pt);
        let vpt = self.client_to_virtual(client_pt);
        match self.mode {
            CaptureMode::Region => {
                if self.dragging {
                    self.drag_current = client_pt;
                    let r = Rect::new(
                        self.snapshot.bounds.left + self.drag_start.x,
                        self.snapshot.bounds.top + self.drag_start.y,
                        vpt.x,
                        vpt.y,
                    )
                    .normalized();
                    self.selection = if r.width() >= 2 && r.height() >= 2 {
                        Some(r)
                    } else {
                        None
                    };
                }
            }
            CaptureMode::Window => {
                self.selection = find_window_at(&self.snapshot.windows, vpt.x, vpt.y);
            }
            CaptureMode::Fullscreen => {
                self.selection = monitor_rect_at(vpt.x, vpt.y).or(Some(self.snapshot.bounds));
            }
        }
    }

    fn complete_with_rect(&mut self, hwnd: HWND, rect: Rect) {
        if let Some(cropped) =
            self.snapshot
                .image
                .crop(self.snapshot.bounds.left, self.snapshot.bounds.top, rect)
        {
            if self.allow_new_batch {
                crate::logger::log_info(
                    "overlay",
                    &format!(
                        "selection scroll={} mode={:?} size={}x{}",
                        self.scroll_enabled && self.mode != CaptureMode::Fullscreen,
                        self.mode,
                        cropped.width,
                        cropped.height
                    ),
                );
            }
            self.result = Some(CaptureResult {
                image: cropped,
                scroll: (self.scroll_enabled && self.mode != CaptureMode::Fullscreen)
                    .then_some(rect),
                save_png: self.save_png_after,
                new_batch: self.allow_new_batch && self.new_batch,
            });
            self.close(hwnd);
        }
    }

    fn close(&mut self, hwnd: HWND) {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_USERDATA};
        unsafe {
            // Foreground handoff and destruction can synchronously reenter the
            // procedure. Stop dispatching to the borrowed state before both.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if let Some(previous) = self.previous.take() {
                super::focus::restore(hwnd, previous, self.result.as_ref().and_then(|r| r.scroll));
            }
            let _ = DestroyWindow(hwnd);
            // WM_DESTROY no longer sees state. End only the nested overlay pump.
            PostQuitMessage(0);
        }
    }

    fn cancel(&mut self, hwnd: HWND) {
        self.cancelled = true;
        self.close(hwnd);
    }

    fn hit_test_toolbar(&self, client_pt: POINT) -> Option<usize> {
        for btn in &self.buttons {
            if client_pt.x >= btn.rect.left
                && client_pt.x < btn.rect.right
                && client_pt.y >= btn.rect.top
                && client_pt.y < btn.rect.bottom
            {
                return Some(btn.id);
            }
        }
        None
    }

    fn paint(&self, hwnd: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let w = self.snapshot.bounds.width();
            let h = self.snapshot.bounds.height();

            // 1. Draw dimmed desktop to back buffer
            let _ = BitBlt(self.back_dc, 0, 0, w, h, self.dim_dc, 0, 0, SRCCOPY);

            // 2. Restore full brightness inside active selection
            if let Some(sel) = self.selection {
                if !sel.is_empty() {
                    let cx = sel.left - self.snapshot.bounds.left;
                    let cy = sel.top - self.snapshot.bounds.top;
                    let cw = sel.width();
                    let ch = sel.height();
                    let _ = BitBlt(self.back_dc, cx, cy, cw, ch, self.orig_dc, cx, cy, SRCCOPY);

                    // Draw crisp accent border around selection
                    let pen = CreatePen(PS_SOLID, 2, self.theme.accent);
                    let old_pen = SelectObject(self.back_dc, pen);
                    let old_brush = SelectObject(self.back_dc, GetStockObject(HOLLOW_BRUSH));
                    let _ = windows::Win32::Graphics::Gdi::Rectangle(
                        self.back_dc,
                        cx,
                        cy,
                        cx + cw,
                        cy + ch,
                    );
                    SelectObject(self.back_dc, old_brush);
                    SelectObject(self.back_dc, old_pen);
                    let _ = DeleteObject(pen);

                    // Dimension badge
                    let dim_text = format!("{} × {}", cw, ch);
                    self.draw_badge(cx, (cy - 28).max(8), &dim_text);
                }
            }

            // 3. Draw floating toolbar
            self.draw_toolbar();

            // 4. Present back buffer
            let _ = BitBlt(hdc, 0, 0, w, h, self.back_dc, 0, 0, SRCCOPY);
            let _ = EndPaint(hwnd, &ps);
        }
    }

    unsafe fn draw_badge(&self, x: i32, y: i32, text: &str) {
        let badge_w = 104;
        let badge_h = 24;
        let bg_brush = CreateSolidBrush(self.theme.surface);
        let border_pen = CreatePen(PS_SOLID, 1, self.theme.border);
        let old_brush = SelectObject(self.back_dc, bg_brush);
        let old_pen = SelectObject(self.back_dc, border_pen);
        let _ = RoundRect(self.back_dc, x, y, x + badge_w, y + badge_h, 6, 6);
        SelectObject(self.back_dc, old_pen);
        SelectObject(self.back_dc, old_brush);
        let _ = DeleteObject(bg_brush);
        let _ = DeleteObject(border_pen);

        let old_font = SelectObject(self.back_dc, self.font);
        let _ = SetBkMode(self.back_dc, TRANSPARENT);
        let _ = SetTextColor(self.back_dc, self.theme.text_primary);
        let mut rect = RECT {
            left: x,
            top: y,
            right: x + badge_w,
            bottom: y + badge_h,
        };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let _ = DrawTextW(
            self.back_dc,
            &mut wide,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(self.back_dc, old_font);
    }

    unsafe fn draw_toolbar(&self) {
        let tr = self.toolbar_rect;
        if self.theme.transparency_enabled {
            draw_glass_panel(
                self.back_dc,
                tr,
                self.theme.surface,
                218,
                Some(self.theme.border),
                14,
            );
        } else {
            let bg_brush = CreateSolidBrush(self.theme.surface);
            let border_pen = CreatePen(PS_SOLID, 1, self.theme.border);
            let old_brush = SelectObject(self.back_dc, bg_brush);
            let old_pen = SelectObject(self.back_dc, border_pen);
            let _ = RoundRect(
                self.back_dc,
                tr.left,
                tr.top,
                tr.right,
                tr.bottom,
                UiConfig::CORNER_RADIUS * 2,
                UiConfig::CORNER_RADIUS * 2,
            );
            SelectObject(self.back_dc, old_pen);
            SelectObject(self.back_dc, old_brush);
            let _ = DeleteObject(bg_brush);
            let _ = DeleteObject(border_pen);
        }

        let old_font = SelectObject(self.back_dc, self.font);
        let _ = SetBkMode(self.back_dc, TRANSPARENT);

        for btn in &self.buttons {
            let active = match btn.id {
                BTN_REGION => self.mode == CaptureMode::Region,
                BTN_WINDOW => self.mode == CaptureMode::Window,
                BTN_FULLSCREEN => self.mode == CaptureMode::Fullscreen,
                BTN_SCROLL => self.scroll_enabled,
                BTN_NEW_BATCH => self.new_batch,
                BTN_SAVE_PNG => self.save_png_after,
                _ => false,
            };
            let hovered = self.hover_btn == Some(btn.id);

            let r = btn.rect;
            let cx = (r.left + r.right) / 2;
            let cy = (r.top + r.bottom) / 2;
            if btn.id == BTN_CANCEL
                || btn.id == BTN_NEW_BATCH
                || (btn.id == BTN_SAVE_PNG && !self.allow_new_batch)
            {
                let sep = RECT {
                    left: r.left - 8,
                    right: r.left - 7,
                    top: cy - 10,
                    bottom: cy + 10,
                };
                let brush = CreateSolidBrush(self.theme.border);
                windows::Win32::Graphics::Gdi::FillRect(self.back_dc, &sep, brush);
                let _ = DeleteObject(brush);
            }
            if hovered || active {
                let alpha = match (self.theme.is_dark, hovered) {
                    (true, true) => 19,
                    (true, false) => 12,
                    (false, true) => 14,
                    (false, false) => 9,
                };
                draw_glass_panel(self.back_dc, r, self.theme.text_primary, alpha, None, 9);
            }
            if active {
                let indicator = RECT {
                    left: cx - 9,
                    right: cx + 9,
                    top: r.bottom - 5,
                    bottom: r.bottom - 3,
                };
                draw_glass_panel(self.back_dc, indicator, self.theme.accent, 255, None, 1);
            }
            let color = if active {
                self.theme.accent
            } else if hovered && btn.id == BTN_CANCEL {
                self.theme.error
            } else {
                self.theme.text_primary
            };
            draw_toolbar_icon(self.back_dc, btn.id, cx - 10, cy - 10, color);
        }

        if let Some(hid) = self.hover_btn {
            if let Some(hbtn) = self.buttons.iter().find(|b| b.id == hid) {
                let cx = (hbtn.rect.left + hbtn.rect.right) / 2;
                let tip_w = 126;
                let tip_h = 24;
                let tip_rect = RECT {
                    left: cx - tip_w / 2,
                    top: tr.top - tip_h - 6,
                    right: cx + tip_w / 2,
                    bottom: tr.top - 6,
                };
                let tb = CreateSolidBrush(self.theme.bg);
                let tp = CreatePen(PS_SOLID, 1, self.theme.border);
                let ob = SelectObject(self.back_dc, tb);
                let op = SelectObject(self.back_dc, tp);
                let _ = RoundRect(
                    self.back_dc,
                    tip_rect.left,
                    tip_rect.top,
                    tip_rect.right,
                    tip_rect.bottom,
                    12,
                    12,
                );
                SelectObject(self.back_dc, op);
                SelectObject(self.back_dc, ob);
                let _ = DeleteObject(tb);
                let _ = DeleteObject(tp);

                let _ = SetTextColor(self.back_dc, self.theme.text_primary);
                let mut tr_mut = tip_rect;
                let mut wide: Vec<u16> = hbtn.tooltip.encode_utf16().collect();
                let _ = DrawTextW(
                    self.back_dc,
                    &mut wide,
                    &mut tr_mut,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
        }

        if self.allow_new_batch {
            let mut r = RECT {
                left: tr.left,
                right: tr.right,
                top: tr.bottom + 3,
                bottom: tr.bottom + 30,
            };
            let (count, limit) = self.batch_usage.unwrap_or_default();
            let label = if self.new_batch {
                format!("New Batch  •  0/{limit}  •  N to undo")
            } else if count >= limit {
                format!("{count}/{limit} full  •  N New Batch")
            } else {
                format!("{count}/{limit}  •  N New Batch")
            };
            let _ = SetTextColor(self.back_dc, self.theme.text_primary);
            let brush = CreateSolidBrush(self.theme.surface);
            windows::Win32::Graphics::Gdi::FillRect(self.back_dc, &r, brush);
            let _ = DeleteObject(brush);
            let _ = DrawTextW(
                self.back_dc,
                &mut label.encode_utf16().collect::<Vec<_>>(),
                &mut r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        SelectObject(self.back_dc, old_font);
    }
}

impl Drop for OverlayState {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font);
            let _ = DeleteObject(self.orig_bmp);
            let _ = DeleteObject(self.dim_bmp);
            let _ = DeleteObject(self.back_bmp);
            let _ = DeleteDC(self.orig_dc);
            let _ = DeleteDC(self.dim_dc);
            let _ = DeleteDC(self.back_dc);
        }
    }
}

unsafe fn draw_glass_panel(
    dst_dc: HDC,
    rect: RECT,
    base_color: COLORREF,
    alpha: u8,
    border_color: Option<COLORREF>,
    radius: i32,
) {
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);
    let tmp_dc = CreateCompatibleDC(dst_dc);
    if let Ok((bmp, ptr)) = create_top_down_dib(dst_dc, 1, 1) {
        let r = (base_color.0 & 0xFF) as u8;
        let g = ((base_color.0 >> 8) & 0xFF) as u8;
        let b = ((base_color.0 >> 16) & 0xFF) as u8;
        let a = alpha as u16;
        *ptr = ((b as u16 * a) / 255) as u8;
        *ptr.add(1) = ((g as u16 * a) / 255) as u8;
        *ptr.add(2) = ((r as u16 * a) / 255) as u8;
        *ptr.add(3) = alpha;

        let old = SelectObject(tmp_dc, bmp);
        let blend = BLENDFUNCTION {
            BlendOp: 0, // AC_SRC_OVER
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1, // AC_SRC_ALPHA
        };
        use windows::Win32::Graphics::Gdi::{
            CreateRoundRectRgn, ExtSelectClipRgn, RestoreDC, SaveDC, RGN_AND,
        };
        let saved = SaveDC(dst_dc);
        if saved != 0 {
            let clip = CreateRoundRectRgn(
                rect.left,
                rect.top,
                rect.right + 1,
                rect.bottom + 1,
                radius * 2,
                radius * 2,
            );
            let _ = ExtSelectClipRgn(dst_dc, clip, RGN_AND);
            let _ = AlphaBlend(dst_dc, rect.left, rect.top, w, h, tmp_dc, 0, 0, 1, 1, blend);
            let _ = RestoreDC(dst_dc, saved);
            let _ = DeleteObject(clip);
        }
        SelectObject(tmp_dc, old);
        let _ = DeleteObject(bmp);
    }
    let _ = DeleteDC(tmp_dc);

    let Some(border_color) = border_color else {
        return;
    };
    let pen = CreatePen(PS_SOLID, 1, border_color);
    let old_pen = SelectObject(dst_dc, pen);
    let old_brush = SelectObject(dst_dc, GetStockObject(HOLLOW_BRUSH));
    let _ = RoundRect(
        dst_dc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        radius * 2,
        radius * 2,
    );
    SelectObject(dst_dc, old_brush);
    SelectObject(dst_dc, old_pen);
    let _ = DeleteObject(pen);
}

unsafe fn draw_toolbar_icon(hdc: HDC, id: usize, x: i32, y: i32, color: COLORREF) {
    macro_rules! mask {
        ($name:literal) => {
            include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".mask"))
        };
    }
    let coverage = match id {
        BTN_REGION => mask!("rectangle"),
        BTN_WINDOW => mask!("window"),
        BTN_FULLSCREEN => mask!("fullscreen"),
        BTN_SCROLL => mask!("scroll-capture"),
        BTN_NEW_BATCH => mask!("new-batch"),
        BTN_SAVE_PNG => mask!("save-png"),
        BTN_CANCEL => mask!("close"),
        _ => return,
    };
    let Ok((bitmap, ptr)) = create_top_down_dib(hdc, 20, 20) else {
        return;
    };
    let dc = CreateCompatibleDC(hdc);
    if !dc.is_invalid() {
        let [r, g, b, _] = color.0.to_le_bytes();
        for (px, &a) in std::slice::from_raw_parts_mut(ptr, 1600)
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(coverage)
        {
            let premul = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
            *px = [premul(b), premul(g), premul(r), a];
        }
        let old = SelectObject(dc, bitmap);
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        let _ = AlphaBlend(hdc, x, y, 20, 20, dc, 0, 0, 20, 20, blend);
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
    }
    let _ = DeleteObject(bitmap);
}

unsafe fn create_top_down_dib(
    ref_dc: HDC,
    width: i32,
    height: i32,
) -> Result<(HBITMAP, *mut u8), String> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [Default::default()],
    };
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let hbmp = CreateDIBSection(ref_dc, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0)
        .map_err(|e| format!("CreateDIBSection failed: {e}"))?;
    if ptr.is_null() {
        let _ = DeleteObject(hbmp);
        return Err("CreateDIBSection returned null".to_string());
    }
    Ok((hbmp, ptr as *mut u8))
}

pub(crate) fn monitor_rect_at(vx: i32, vy: i32) -> Option<Rect> {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: vx, y: vy }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            Some(Rect::new(r.left, r.top, r.right, r.bottom))
        } else {
            None
        }
    }
}

fn build_toolbar_layout(virtual_bounds: Rect, allow_new_batch: bool) -> (RECT, Vec<ToolbarButton>) {
    let primary = monitor_rect_at(0, 0).unwrap_or(virtual_bounds);
    let primary_local_cx = (primary.left + primary.width() / 2) - virtual_bounds.left;
    let primary_local_top = (primary.top - virtual_bounds.top) + 32;

    let mut specs = vec![
        (BTN_REGION, "Rectangle (R)"),
        (BTN_WINDOW, "Window (W)"),
        (BTN_FULLSCREEN, "Fullscreen (F)"),
    ];
    if allow_new_batch {
        if SCROLL_AVAILABLE {
            specs.push((BTN_SCROLL, "Scroll Capture (L)"));
        }
        specs.push((BTN_NEW_BATCH, "New Batch (N)"));
    }
    specs.push((BTN_SAVE_PNG, "Save PNG (S)"));
    specs.push((BTN_CANCEL, "Cancel (Esc)"));

    let pad = 8;
    let gap = 2;
    let btn_w = 40;
    let btn_h = 38;
    let total_w: i32 = btn_w * (specs.len() as i32) + gap * (specs.len() as i32 - 1) + pad * 2 + 26;
    let left = primary_local_cx - total_w / 2;
    let top = primary_local_top;
    let toolbar_rect = RECT {
        left,
        top,
        right: left + total_w,
        bottom: top + btn_h + pad * 2,
    };

    let mut buttons = Vec::with_capacity(specs.len());
    let mut cur_x = left + pad;
    for (id, tooltip) in specs {
        if id == BTN_CANCEL || id == BTN_NEW_BATCH || (!allow_new_batch && id == BTN_SAVE_PNG) {
            cur_x += 13;
        }
        buttons.push(ToolbarButton {
            id,
            tooltip,
            rect: RECT {
                left: cur_x,
                top: top + pad,
                right: cur_x + btn_w,
                bottom: top + pad + btn_h,
            },
        });
        cur_x += btn_w + gap;
    }

    (toolbar_rect, buttons)
}

fn get_xy_lparam(lparam: LPARAM) -> POINT {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    POINT { x, y }
}

/// Runs the modal capture overlay on the given pre-captured `VirtualScreenSnapshot`.
/// Returns `(Some(CaptureResult), last_mode)` on capture, or `(None, last_mode)` if cancelled.
pub fn run_capture_overlay(
    snapshot: VirtualScreenSnapshot,
    initial_mode: CaptureMode,
    batch_usage: Option<(usize, usize)>,
    theme: Theme,
) -> Result<(Option<CaptureResult>, CaptureMode), String> {
    let allow_new_batch = batch_usage.is_some();
    let previous = super::focus::Target::current();
    let bounds = snapshot.bounds;
    let mut state = Box::new(OverlayState::new(
        snapshot,
        initial_mode,
        allow_new_batch,
        theme,
    )?);
    state.batch_usage = batch_usage;
    let state_ptr = &mut *state as *mut OverlayState;

    let class_name = to_wide_null("EzSnipOverlayClass");
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(overlay_wnd_proc),
        hInstance: hinstance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_CROSS).unwrap_or_default() },
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
        let title = to_wide_null("EzSnip Capture Overlay");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            bounds.left,
            bounds.top,
            bounds.width(),
            bounds.height(),
            None,
            None,
            hinstance,
            Some(state_ptr as *const c_void),
        )
        .map_err(|e| format!("CreateWindowExW for overlay failed: {e}"))?;

        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            bounds.left,
            bounds.top,
            bounds.width(),
            bounds.height(),
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
        let activated = super::focus::activate(hwnd, previous);
        if !activated {
            use windows::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_USERDATA};
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            super::focus::restore(hwnd, previous, None);
            let _ = DestroyWindow(hwnd);
            return Err(
                "Could not focus capture overlay. Return to the target window and retry.".into(),
            );
        }
        state.previous = Some(previous);
        trace_focus(
            hwnd,
            &format!("open batch={allow_new_batch} activated={activated}"),
        );
        let mut pt = POINT::default();
        if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt).is_ok() {
            state.update_hover(POINT {
                x: pt.x - bounds.left,
                y: pt.y - bounds.top,
            });
            let _ = InvalidateRect(hwnd, None, false);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
                if let Some(key) = shortcut(msg.wParam.0 as u16) {
                    let target = if msg.hwnd == hwnd {
                        "overlay"
                    } else {
                        let mut name = [0u16; 64];
                        let len = windows::Win32::UI::WindowsAndMessaging::GetClassNameW(
                            msg.hwnd, &mut name,
                        );
                        if String::from_utf16_lossy(&name[..len.max(0) as usize])
                            == "EzSnipSettingsWindowClass"
                        {
                            "settings"
                        } else {
                            "other"
                        }
                    };
                    trace_focus(
                        hwnd,
                        &format!(
                            "queued {key} msg={:#x} target={target} repeat={}",
                            msg.message,
                            msg.lParam.0 & (1 << 30) != 0
                        ),
                    );
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    crate::logger::log_info(
        "overlay",
        &format!(
            "closed mode={:?} cancelled={} result={} save={} new_batch={}",
            state.mode,
            state.cancelled,
            state.result.is_some(),
            state.save_png_after,
            state.new_batch
        ),
    );
    let final_mode = state.mode;
    if state.cancelled {
        Ok((None, final_mode))
    } else {
        Ok((state.result.take(), final_mode))
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetCursor, SetWindowLongPtrW, CREATESTRUCTW, GWLP_USERDATA, WM_CREATE,
        WM_SETCURSOR,
    };

    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        WM_SETFOCUS => trace_focus(hwnd, "focus gained"),
        WM_KILLFOCUS => trace_focus(hwnd, "focus lost"),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(key) = shortcut(wparam.0 as u16) {
                crate::logger::log_info("overlay", &format!("received {key} msg={msg:#x}"));
            }
        }
        _ => {}
    }
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE,
    };
    if msg == WM_ACTIVATE {
        if wparam.0 as u16 == WA_INACTIVE as u16 && (*ptr).previous.is_some() {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_CLOSE => {
            state.cancel(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            state.paint(hwnd);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let pt = state.hover_point;
            let cursor_id = if state.hit_test_toolbar(pt).is_some() {
                IDC_ARROW
            } else {
                IDC_CROSS
            };
            if let Ok(c) = LoadCursorW(None, cursor_id) {
                SetCursor(c);
            }
            LRESULT(1)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                crate::logger::log_info("overlay", "Esc cancel");
                state.cancel(hwnd);
            } else if SCROLL_AVAILABLE && state.allow_new_batch && vk == VK_L.0 {
                if lparam.0 & (1 << 30) == 0 && !state.dragging {
                    state.scroll_enabled = !state.scroll_enabled;
                    if state.mode == CaptureMode::Fullscreen {
                        state.mode = CaptureMode::Region;
                        state.selection = None;
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                trace_focus(
                    hwnd,
                    &format!(
                        "L repeat={} dragging={} scroll={} mode={:?}",
                        lparam.0 & (1 << 30) != 0,
                        state.dragging,
                        state.scroll_enabled,
                        state.mode
                    ),
                );
            } else if state.allow_new_batch && key_toggles_new_batch(vk) {
                if lparam.0 & (1 << 30) != 0 {
                    crate::logger::log_info("overlay", "Ignored repeated N");
                    return LRESULT(0);
                }
                state.new_batch = !state.new_batch;
                crate::logger::log_info(
                    "overlay",
                    &format!("N toggled new_batch={}", state.new_batch),
                );
                let _ = InvalidateRect(hwnd, None, false);
            } else if let Some(mode) = key_mode(state.mode, vk) {
                if lparam.0 & (1 << 30) != 0 {
                    return LRESULT(0);
                }
                if state.dragging {
                    state.dragging = false;
                    let _ = ReleaseCapture();
                }
                if mode == CaptureMode::Fullscreen {
                    crate::logger::log_info("overlay", "fullscreen requested");
                    let pt = state.client_to_virtual(state.hover_point);
                    let rect = monitor_rect_at(pt.x, pt.y).unwrap_or(state.snapshot.bounds);
                    state.complete_with_rect(hwnd, rect);
                    return LRESULT(0);
                }
                state.mode = mode;
                crate::logger::log_info("overlay", &format!("mode={mode:?}"));
                state.selection = None;
                state.update_hover(state.hover_point);
                let _ = InvalidateRect(hwnd, None, false);
            } else if vk == VK_S.0 {
                state.save_png_after = !state.save_png_after;
                crate::logger::log_info("overlay", &format!("save={}", state.save_png_after));
                let _ = InvalidateRect(hwnd, None, false);
            } else if vk == VK_RETURN.0 {
                crate::logger::log_info(
                    "overlay",
                    &format!("Enter selection={}", state.selection.is_some()),
                );
                if let Some(sel) = state.selection {
                    state.complete_with_rect(hwnd, sel);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            state.cancel(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = get_xy_lparam(lparam);
            if let Some(btn_id) = state.hit_test_toolbar(pt) {
                match btn_id {
                    BTN_REGION => {
                        state.mode = CaptureMode::Region;
                        state.selection = None;
                    }
                    BTN_WINDOW => {
                        state.mode = CaptureMode::Window;
                        state.update_hover(pt);
                    }
                    BTN_FULLSCREEN => {
                        let v = state.client_to_virtual(pt);
                        state.mode = CaptureMode::Fullscreen;
                        let rect = monitor_rect_at(v.x, v.y).unwrap_or(state.snapshot.bounds);
                        state.complete_with_rect(hwnd, rect);
                        return LRESULT(0);
                    }
                    BTN_SCROLL if SCROLL_AVAILABLE => {
                        if state.allow_new_batch {
                            state.scroll_enabled = !state.scroll_enabled;
                            if state.mode == CaptureMode::Fullscreen {
                                state.mode = CaptureMode::Region;
                                state.selection = None;
                            }
                        }
                    }
                    BTN_NEW_BATCH => {
                        if state.allow_new_batch {
                            state.new_batch = !state.new_batch;
                        }
                    }
                    BTN_SAVE_PNG => {
                        state.save_png_after = !state.save_png_after;
                    }
                    BTN_CANCEL => {
                        state.cancel(hwnd);
                        return LRESULT(0);
                    }
                    _ => {}
                }
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }

            match state.mode {
                CaptureMode::Region => {
                    state.dragging = true;
                    state.drag_start = pt;
                    state.drag_current = pt;
                    state.selection = None;
                    SetCapture(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                CaptureMode::Window | CaptureMode::Fullscreen => {
                    state.update_hover(pt);
                    if let Some(sel) = state.selection {
                        state.complete_with_rect(hwnd, sel);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = get_xy_lparam(lparam);
            state.update_hover(pt);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.scroll_enabled {
                crate::logger::log_info(
                    "overlay",
                    &format!("scroll mouse up dragging={}", state.dragging),
                );
            }
            if state.dragging {
                if state.scroll_enabled {
                    state.update_hover(get_xy_lparam(lparam));
                }
                state.dragging = false;
                let _ = ReleaseCapture();
                let pt = get_xy_lparam(lparam);
                state.update_hover(pt);
                if let Some(sel) = state.selection {
                    if sel.width() >= 2 && sel.height() >= 2 {
                        state.complete_with_rect(hwnd, sel);
                        return LRESULT(0);
                    }
                }
                state.selection = None;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[test]
fn n_message_and_repeat_survive_overlay_destruction_and_batch_commit() {
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, HWND_MESSAGE};
    let base = std::env::temp_dir().join(format!(
        "ezsnip-overlay-n-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut batch = crate::batch::BatchStore::open_or_create(base.clone()).unwrap();
    let image = CapturedImage {
        width: 32,
        height: 32,
        bgra: vec![255; 4096],
    };
    for _ in 0..9 {
        batch.append_capture(&image, "test".into()).unwrap();
    }
    let bounds = Rect::new(0, 0, 32, 32);
    let mut state = Box::new(
        OverlayState::new(
            VirtualScreenSnapshot {
                bounds,
                image,
                windows: vec![],
            },
            CaptureMode::Region,
            true,
            Theme::dark(),
        )
        .unwrap(),
    );
    state.selection = Some(bounds);
    // Only a private message-only window. No screen capture, focus, mouse or clipboard.
    unsafe {
        let name = to_wide_null("EzSnipOverlayNTest");
        let module = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: module.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&wc), 0);
        let hwnd = CreateWindowExW(
            Default::default(),
            wc.lpszClassName,
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            module,
            Some((&mut *state as *mut OverlayState).cast()),
        )
        .unwrap();
        for (key, flags) in [(VK_N, 1), (VK_N, 1 << 30 | 1), (VK_RETURN, 1)] {
            PostMessageW(hwnd, WM_KEYDOWN, WPARAM(key.0 as usize), LPARAM(flags)).unwrap();
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let result = state.result.take().unwrap();
    drop(state);
    assert!(result.new_batch);
    let item = crate::store_batch_capture(&mut batch, &result).unwrap();
    assert_eq!((item.id, batch.len()), (1, 1));
    assert_eq!(
        std::fs::read_dir(base.join("archive_0001"))
            .unwrap()
            .count(),
        10
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn queued_overlay_shortcuts_execute_in_normal_and_batch_windows() {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, PeekMessageW, PostMessageW, HWND_MESSAGE, PM_REMOVE, WM_QUIT,
    };
    use CaptureMode::{Region, Window};
    unsafe {
        let name = to_wide_null("EzSnipKeyboardDispatchTest");
        let module = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: module.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&wc), 0);
        for batch in [false, true] {
            for finish in [VK_ESCAPE, VK_F, VK_3, VK_RETURN] {
                let bounds = Rect::new(0, 0, 64, 64);
                let image = CapturedImage {
                    width: 64,
                    height: 64,
                    bgra: vec![255; 64 * 64 * 4],
                };
                let mut state = Box::new(
                    OverlayState::new(
                        VirtualScreenSnapshot {
                            bounds,
                            image,
                            windows: vec![bounds],
                        },
                        Region,
                        batch,
                        Theme::dark(),
                    )
                    .unwrap(),
                );
                let hwnd = CreateWindowExW(
                    Default::default(),
                    wc.lpszClassName,
                    None,
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    None,
                    module,
                    Some((&mut *state as *mut OverlayState).cast()),
                )
                .unwrap();
                let send = |key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY,
                            flags| {
                    PostMessageW(hwnd, WM_KEYDOWN, WPARAM(key.0 as usize), LPARAM(flags)).unwrap();
                    let mut msg = MSG::default();
                    assert!(
                        PeekMessageW(&mut msg, hwnd, WM_KEYDOWN, WM_KEYDOWN, PM_REMOVE).as_bool()
                    );
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                };
                send(VK_L, 1);
                send(VK_L, 1 << 30 | 1);
                assert!(!state.scroll_enabled);
                send(VK_L, 1);
                assert!(!state.scroll_enabled);
                send(VK_N, 1);
                assert_eq!(state.new_batch, batch);
                send(VK_L, 1);
                assert_eq!((state.scroll_enabled, state.new_batch), (false, batch));
                send(VK_N, 1);
                assert_eq!((state.scroll_enabled, state.new_batch), (false, false));
                send(VK_N, 1);
                send(VK_L, 1);
                assert_eq!((state.scroll_enabled, state.new_batch), (false, batch));
                for (key, mode) in [
                    (VK_TAB, Window),
                    (VK_TAB, Region),
                    (VK_W, Window),
                    (VK_R, Region),
                    (VK_2, Window),
                    (VK_1, Region),
                ] {
                    send(key, 1);
                    assert_eq!(state.mode, mode);
                    send(key, 1 | (1 << 30));
                    assert_eq!(state.mode, mode);
                }
                send(VK_S, 1);
                assert!(state.save_png_after);
                send(VK_S, 1);
                assert!(!state.save_png_after);
                send(VK_S, 1);
                send(VK_W, 1);
                let scroll = batch && finish == VK_RETURN;
                if scroll {
                    send(VK_L, 1);
                    assert_eq!(state.mode, Window);
                    assert!(!state.scroll_enabled);
                }
                state.selection = Some(Rect::new(0, 0, 16, 16));
                send(finish, 1);
                assert!(!IsWindow(hwnd).as_bool());
                assert_eq!(state.mode, Window);
                assert_eq!(state.cancelled, finish == VK_ESCAPE);
                if finish == VK_ESCAPE {
                    assert!(state.result.is_none());
                } else {
                    let r = state.result.take().unwrap();
                    assert!(r.save_png);
                    assert_eq!(r.new_batch, batch);
                    assert_eq!(r.scroll, None);
                    assert_eq!(r.image.width, if finish == VK_RETURN { 16 } else { 64 });
                }
                let mut quit = MSG::default();
                assert!(PeekMessageW(&mut quit, None, WM_QUIT, WM_QUIT, PM_REMOVE).as_bool());
            }
        }
    }
}
#[cfg(test)]
pub(crate) fn queued_scroll_drag(cycle: usize) -> CaptureResult {
    use windows::Win32::UI::WindowsAndMessaging::{
        PeekMessageW, PostMessageW, HWND_MESSAGE, PM_REMOVE, WM_QUIT,
    };
    let bounds = Rect::new(0, 0, 400, 400);
    let mut state = Box::new(
        OverlayState::new(
            VirtualScreenSnapshot {
                bounds,
                image: CapturedImage {
                    width: 400,
                    height: 400,
                    bgra: vec![255; 400 * 400 * 4],
                },
                windows: vec![bounds],
            },
            CaptureMode::Region,
            true,
            Theme::dark(),
        )
        .unwrap(),
    );
    unsafe {
        let module = GetModuleHandleW(None).unwrap();
        let name = to_wide_null(&format!("EzSnipScrollDragTest{cycle}"));
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: module.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&wc), 0);
        let hwnd = CreateWindowExW(
            Default::default(),
            wc.lpszClassName,
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            module,
            Some((&mut *state as *mut OverlayState).cast()),
        )
        .unwrap();
        let mut msg = MSG::default();
        // Exercise dormant session code without exposing a user shortcut.
        state.scroll_enabled = true;
        for (id, key, data) in [
            (WM_KEYDOWN, VK_N.0, 1),
            (WM_LBUTTONDOWN, 1, 150 << 16 | 20),
            (WM_MOUSEMOVE, 1, 220 << 16 | 100),
            (WM_LBUTTONUP, 0, 350 << 16 | 320),
        ] {
            PostMessageW(hwnd, id, WPARAM(key as usize), LPARAM(data)).unwrap();
            assert!(PeekMessageW(&mut msg, hwnd, id, id, PM_REMOVE).as_bool());
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        assert!(PeekMessageW(&mut msg, None, WM_QUIT, WM_QUIT, PM_REMOVE).as_bool());
    }
    assert!(state.scroll_enabled);
    assert_eq!(state.mode, CaptureMode::Region);
    let result = state.result.take().unwrap();
    assert_eq!(result.scroll, Some(Rect::new(20, 150, 320, 350)));
    assert_eq!((result.image.width, result.image.height), (300, 200));
    result
}
