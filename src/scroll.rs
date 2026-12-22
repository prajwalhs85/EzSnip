//! Live downward capture. Only the UI thread owns HWNDs and commits results.
mod automatic;
mod input;
use super::*;
use capture::Rect;
use ezsnip_scroll::{Diagnostics, Error, Limits, RejectReason, Step, Stitcher};
use std::{
    ffi::c_void,
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
            CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect,
            InvalidateRect, RoundRect, SelectObject, SetBkMode, SetTextColor, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT,
            DT_SINGLELINE, DT_VCENTER, FW_MEDIUM, FW_SEMIBOLD, HFONT, PAINTSTRUCT, PS_SOLID,
            TRANSPARENT,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                RegisterHotKey, TrackMouseEvent, UnregisterHotKey, MOD_NOREPEAT, TME_LEAVE,
                TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN,
            },
            WindowsAndMessaging::*,
        },
    },
};

const FINISH: usize = 5101;
const CANCEL: usize = 5102;
const TIMER: usize = 5103;
const WM_SCROLL_TOOLBAR_ACTION: u32 = WM_APP + 16;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const LIMITS: Limits = Limits {
    max_height: 32768,
    max_bytes: 64 * 1024 * 1024,
};
const MAX_IDLE_DELAY_MS: u64 = 90;

#[derive(Clone, Default)]
struct StatusSnapshot {
    text: String,
    is_warning: bool,
}

#[derive(Default)]
struct Signals {
    driving: AtomicBool,
    cancel: AtomicBool,
    finish: AtomicBool,
    status: Mutex<Option<StatusSnapshot>>,
}
impl Signals {
    fn status(&self, text: String, is_warning: bool) {
        *self.status.lock().unwrap() = Some(StatusSnapshot { text, is_warning });
    }
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            Err("Cancelled".into())
        } else {
            Ok(())
        }
    }
}

fn frame(img: CapturedImage) -> ezsnip_scroll::CapturedImage {
    ezsnip_scroll::CapturedImage {
        width: img.width,
        height: img.height,
        bgra: img.bgra,
    }
}

fn format_diag(diag: &Diagnostics) -> String {
    format!(
        "reason={:?} diff_rows={}/{} stationary={} disp={} votes={}/{} conf={}% overlap={} seam_err={}%",
        diag.reason,
        diag.diff_rows,
        diag.total_rows,
        diag.stationary_votes,
        diag.best_displacement,
        diag.best_votes,
        diag.total_votes,
        diag.confidence_pct,
        diag.overlap_rows,
        diag.seam_error_pct
    )
}

#[derive(Default)]
struct SessionStats {
    frames: u32,
    scrolled_steps: u32,
    duplicates: u32,
    rendering_changes: u32,
    reverses: u32,
    overlap_rejects: u32,
    low_conf_rejects: u32,
    last_logged_reason: Option<RejectReason>,
}

fn sample(
    first: CapturedImage,
    signals: &Signals,
    mut acquire: impl FnMut() -> Result<CapturedImage, String>,
    mut wait: impl FnMut(u64),
) -> Result<CapturedImage, String> {
    let limits = LIMITS;
    let mut rejected = 0;
    let mut engine = Stitcher::new(frame(first), limits, &signals.cancel)
        .map_err(|e| format!("Scroll region: {e:?}"))?;
    let mut delay = 45;
    let mut stats = SessionStats::default();
    let result = loop {
        signals.check()?;
        // Consume Enter/Done before acquiring; never publish an unverified prefix on rejection.
        let finish = signals.finish.swap(false, Ordering::AcqRel);
        let next = acquire()?;
        stats.frames += 1;
        match engine.push(frame(next), &signals.cancel) {
            Ok(Step::Duplicate) => {
                rejected = 0;
                stats.duplicates += 1;
                if finish {
                    signals.check()?;
                    let img = engine.finish();
                    break Ok(CapturedImage {
                        width: img.width,
                        height: img.height,
                        bgra: img.bgra,
                    });
                }
                delay = (delay * 2).min(MAX_IDLE_DELAY_MS);
                if stats.last_logged_reason.take().is_some() {
                    logger::log_info(
                        "scroll",
                        &format!("recovered to steady height={}px", engine.image().height),
                    );
                }
                signals.status(
                    format!(
                        "{} px • {} {}",
                        engine.image().height,
                        stats.scrolled_steps,
                        if stats.scrolled_steps == 1 {
                            "step"
                        } else {
                            "steps"
                        }
                    ),
                    false,
                );
            }
            Ok(Step::Scrolled(_)) => {
                rejected = 0;
                stats.scrolled_steps += 1;
                delay = 45;
                if stats.last_logged_reason.take().is_some() {
                    logger::log_info(
                        "scroll",
                        &format!(
                            "recovered scroll step={} height={}px {}",
                            stats.scrolled_steps,
                            engine.image().height,
                            format_diag(&engine.last_diagnostics())
                        ),
                    );
                }
                if finish {
                    signals.finish.store(true, Ordering::Release);
                    delay = 75;
                }
                signals.status(
                    format!(
                        "{} px • {} {}",
                        engine.image().height,
                        stats.scrolled_steps,
                        if stats.scrolled_steps == 1 {
                            "step"
                        } else {
                            "steps"
                        }
                    ),
                    false,
                );
            }
            Err(Error::Uncertain) => {
                let diag = engine.last_diagnostics();
                if stats.last_logged_reason != Some(diag.reason) {
                    stats.last_logged_reason = Some(diag.reason);
                    logger::log_info(
                        "scroll",
                        &format!("frame={} {}", stats.frames, format_diag(&diag)),
                    );
                }
                if engine.awaiting_confirmation() {
                    rejected += 1;
                    if finish || rejected >= 40 {
                        return Err("Fixed edges need another distinct scroll position. Retry with more content.".into());
                    }
                    signals.status("Confirm edges • scroll down slightly".into(), true);
                    wait(75);
                    continue;
                }
                match diag.reason {
                    RejectReason::RenderingChange => {
                        rejected = 0;
                        stats.rendering_changes += 1;
                        if finish {
                            signals.check()?;
                            let img = engine.finish();
                            break Ok(CapturedImage {
                                width: img.width,
                                height: img.height,
                                bgra: img.bgra,
                            });
                        }
                        delay = 45;
                        signals.status(
                            format!(
                                "{} px • {} {}",
                                engine.image().height,
                                stats.scrolled_steps,
                                if stats.scrolled_steps == 1 {
                                    "step"
                                } else {
                                    "steps"
                                }
                            ),
                            false,
                        );
                    }
                    RejectReason::InsufficientOverlap | RejectReason::ExcessiveScroll => {
                        rejected += 1;
                        stats.overlap_rejects += 1;
                        if finish {
                            signals.finish.store(true, Ordering::Release);
                        }
                        delay = 75;
                        signals.status(
                            format!(
                                "{} px • Too fast — scroll back slightly",
                                engine.image().height
                            ),
                            true,
                        );
                    }
                    _ => {
                        rejected += 1;
                        stats.low_conf_rejects += 1;
                        if finish {
                            signals.finish.store(true, Ordering::Release);
                        }
                        delay = 60;
                        signals.status(
                            format!(
                                "{} px • Return to last view {rejected}/40",
                                engine.image().height
                            ),
                            true,
                        );
                    }
                }
            }
            Err(Error::Reverse) => {
                rejected += 1;
                stats.reverses += 1;
                let diag = engine.last_diagnostics();
                if stats.last_logged_reason != Some(RejectReason::Reverse) {
                    stats.last_logged_reason = Some(RejectReason::Reverse);
                    logger::log_info(
                        "scroll",
                        &format!("frame={} {}", stats.frames, format_diag(&diag)),
                    );
                }
                if finish {
                    signals.finish.store(true, Ordering::Release);
                }
                delay = 60;
                signals.status(
                    format!("{} px • Scrolled up — scroll down", engine.image().height),
                    true,
                );
            }
            Err(e) => {
                let diag = engine.last_diagnostics();
                logger::log_error(
                    "scroll",
                    &format!("stopped error={e:?} {}", format_diag(&diag)),
                );
                break Err(format!("Scroll stopped ({e:?}). Try a shorter capture."));
            }
        }
        if rejected >= 40 {
            break Err("Unable to verify overlap. Retry with a taller, stable region.".into());
        }
        wait(delay);
    };
    logger::log_info(
        "scroll",
        &format!(
            "session summary frames={} steps={} dup={} render_chg={} rev={} overlap={} low_conf={} ok={}",
            stats.frames,
            stats.scrolled_steps,
            stats.duplicates,
            stats.rendering_changes,
            stats.reverses,
            stats.overlap_rejects,
            stats.low_conf_rejects,
            result.is_ok()
        ),
    );
    result
}

struct Stage {
    path: PathBuf,
    size: (u32, u32),
    committed: bool,
}
impl Drop for Stage {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
impl Stage {
    fn create(dir: PathBuf, img: CapturedImage) -> Result<Self, String> {
        let png = compose::encode_scroll(&img)?;
        let path = dir.join(format!(
            "scroll_{}_{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let mut file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
        let stage = Self {
            path,
            size: (img.width, img.height),
            committed: false,
        };
        let written = file.write_all(&png).and_then(|_| file.sync_all());
        drop(file);
        written.map_err(|e| e.to_string())?;
        Ok(stage)
    }
}

// Reject visible EzSnip windows intersecting the region, including windows
// already present when the overlay snapshot was taken.
fn unobstructed(rect: Rect, badge: isize, border: isize) -> Result<(), String> {
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        let (rect, badge, border) = &*(param.0 as *const (Rect, isize, isize));
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id()
            && hwnd.0 as isize != *badge
            && hwnd.0 as isize != *border
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
        {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err()
                || rect
                    .intersection(Rect::new(r.left, r.top, r.right, r.bottom))
                    .is_some()
            {
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let args = (rect, badge, border);
    unsafe { EnumWindows(Some(visit), LPARAM(&args as *const _ as isize)) }
        .map_err(|_| "Move EzSnip windows outside the scrolling region.".into())
}

const TOOLBAR_W: i32 = 468;
const TOOLBAR_H: i32 = 40;
const TOOLBAR_GAP: i32 = 8;
const BTN_DONE: usize = 1;
const BTN_CANCEL: usize = 2;

struct ToolbarState {
    owner: HWND,
    theme: ui::theme::Theme,
    text: String,
    is_warning: bool,
    hover_btn: Option<usize>,
    done_rect: RECT,
    cancel_rect: RECT,
    tracking_mouse: bool,
}

impl ToolbarState {
    fn new(owner: HWND, theme: ui::theme::Theme) -> Self {
        let cancel_rect = RECT {
            left: TOOLBAR_W - 102,
            top: 6,
            right: TOOLBAR_W - 8,
            bottom: TOOLBAR_H - 6,
        };
        let done_rect = RECT {
            left: cancel_rect.left - 106,
            top: 6,
            right: cancel_rect.left - 6,
            bottom: TOOLBAR_H - 6,
        };
        Self {
            owner,
            theme,
            text: "Starting capture…".into(),
            is_warning: false,
            hover_btn: None,
            done_rect,
            cancel_rect,
            tracking_mouse: false,
        }
    }

    fn hit_test(&self, pt: POINT) -> Option<usize> {
        if pt.x >= self.done_rect.left
            && pt.x < self.done_rect.right
            && pt.y >= self.done_rect.top
            && pt.y < self.done_rect.bottom
        {
            Some(BTN_DONE)
        } else if pt.x >= self.cancel_rect.left
            && pt.x < self.cancel_rect.right
            && pt.y >= self.cancel_rect.top
            && pt.y < self.cancel_rect.bottom
        {
            Some(BTN_CANCEL)
        } else {
            None
        }
    }

    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_invalid() {
            return;
        }

        let mem_dc = CreateCompatibleDC(hdc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: TOOLBAR_W,
                biHeight: -TOOLBAR_H,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let Ok(dib) = dib else {
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(hwnd, &ps);
            return;
        };
        let old_bmp = SelectObject(mem_dc, dib);

        let bg_brush = CreateSolidBrush(self.theme.surface);
        let full = RECT {
            left: 0,
            top: 0,
            right: TOOLBAR_W,
            bottom: TOOLBAR_H,
        };
        let _ = FillRect(mem_dc, &full, bg_brush);

        let border_pen = CreatePen(PS_SOLID, 1, self.theme.border);
        let old_fill = SelectObject(mem_dc, bg_brush);
        let old_pen = SelectObject(mem_dc, border_pen);
        let _ = RoundRect(mem_dc, 0, 0, TOOLBAR_W, TOOLBAR_H, 16, 16);
        SelectObject(mem_dc, old_pen);
        SelectObject(mem_dc, old_fill);
        let _ = DeleteObject(bg_brush);
        let _ = DeleteObject(border_pen);

        // Status indicator dot
        let dot_color = if self.is_warning {
            self.theme.warning
        } else {
            self.theme.accent_border
        };
        let dot_brush = CreateSolidBrush(dot_color);
        let dot_pen = CreatePen(PS_SOLID, 1, dot_color);
        let old_b = SelectObject(mem_dc, dot_brush);
        let old_p = SelectObject(mem_dc, dot_pen);
        let _ = Ellipse(mem_dc, 14, 16, 22, 24);
        SelectObject(mem_dc, old_b);
        SelectObject(mem_dc, old_p);
        let _ = DeleteObject(dot_brush);
        let _ = DeleteObject(dot_pen);

        // Status text
        let _ = SetBkMode(mem_dc, TRANSPARENT);
        let font = create_ui_font(13, FW_MEDIUM.0 as i32);
        let old_font = SelectObject(mem_dc, font);
        let _ = SetTextColor(
            mem_dc,
            if self.is_warning {
                self.theme.warning
            } else {
                self.theme.text_primary
            },
        );
        let mut text_rect = RECT {
            left: 30,
            top: 0,
            right: self.done_rect.left - 8,
            bottom: TOOLBAR_H,
        };
        let mut wide = to_wide_null(&self.text);
        let text_len = wide.len().saturating_sub(1);
        let _ = DrawTextW(
            mem_dc,
            &mut wide[..text_len],
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        SelectObject(mem_dc, old_font);
        let _ = DeleteObject(font);

        // Done (Enter) button
        draw_toolbar_button(
            mem_dc,
            self.done_rect,
            "Done (Enter)",
            true,
            self.hover_btn == Some(BTN_DONE),
            &self.theme,
        );
        // Cancel (Esc) button
        draw_toolbar_button(
            mem_dc,
            self.cancel_rect,
            "Cancel (Esc)",
            false,
            self.hover_btn == Some(BTN_CANCEL),
            &self.theme,
        );

        let _ = windows::Win32::Graphics::Gdi::BitBlt(
            hdc,
            0,
            0,
            TOOLBAR_W,
            TOOLBAR_H,
            mem_dc,
            0,
            0,
            windows::Win32::Graphics::Gdi::SRCCOPY,
        );
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(dib);
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe fn create_ui_font(px: i32, weight: i32) -> HFONT {
    let family = to_wide_null(ui::theme::UiConfig::FONT_FAMILY);
    CreateFontW(
        -px,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        PCWSTR(family.as_ptr()),
    )
}

unsafe fn draw_toolbar_button(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    r: RECT,
    label: &str,
    primary: bool,
    hovered: bool,
    theme: &ui::theme::Theme,
) {
    let fill = if primary {
        if hovered {
            theme.accent_border
        } else {
            theme.accent
        }
    } else if hovered {
        theme.surface_alt
    } else {
        theme.bg
    };
    let border = if primary {
        theme.accent_border
    } else {
        theme.border
    };
    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, border);
    let old_b = SelectObject(hdc, brush);
    let old_p = SelectObject(hdc, pen);
    let _ = RoundRect(hdc, r.left, r.top, r.right, r.bottom, 10, 10);
    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    let _ = DeleteObject(brush);
    let _ = DeleteObject(pen);

    let font = create_ui_font(12, FW_SEMIBOLD.0 as i32);
    let old_font = SelectObject(hdc, font);
    let _ = SetTextColor(
        hdc,
        if primary {
            theme.accent_text
        } else {
            theme.text_primary
        },
    );
    let mut wide = to_wide_null(label);
    let text_len = wide.len().saturating_sub(1);
    let mut text_r = r;
    let _ = DrawTextW(
        hdc,
        &mut wide[..text_len],
        &mut text_r,
        DT_CALCRECT | DT_SINGLELINE,
    );
    let tw = text_r.right - text_r.left;
    let th = text_r.bottom - text_r.top;
    let mut draw_r = RECT {
        left: r.left + ((r.right - r.left) - tw) / 2,
        top: r.top + ((r.bottom - r.top) - th) / 2,
        right: r.right,
        bottom: r.bottom,
    };
    let _ = DrawTextW(
        hdc,
        &mut wide[..text_len],
        &mut draw_r,
        DT_LEFT | DT_SINGLELINE,
    );
    SelectObject(hdc, old_font);
    let _ = DeleteObject(font);
}

fn toolbar_position(r: Rect, bounds: Rect) -> (i32, i32) {
    if r.top - bounds.top >= TOOLBAR_H + TOOLBAR_GAP {
        (
            r.left
                .clamp(bounds.left, (bounds.right - TOOLBAR_W).max(bounds.left)),
            r.top - TOOLBAR_H - TOOLBAR_GAP,
        )
    } else if bounds.bottom - r.bottom >= TOOLBAR_H + TOOLBAR_GAP {
        (
            r.left
                .clamp(bounds.left, (bounds.right - TOOLBAR_W).max(bounds.left)),
            r.bottom + TOOLBAR_GAP,
        )
    } else if bounds.right - r.right >= TOOLBAR_W + TOOLBAR_GAP {
        (
            r.right + TOOLBAR_GAP,
            r.top
                .clamp(bounds.top, (bounds.bottom - TOOLBAR_H).max(bounds.top)),
        )
    } else if r.left - bounds.left >= TOOLBAR_W + TOOLBAR_GAP {
        (
            r.left - TOOLBAR_W - TOOLBAR_GAP,
            r.top
                .clamp(bounds.top, (bounds.bottom - TOOLBAR_H).max(bounds.top)),
        )
    } else {
        (
            r.left
                .clamp(bounds.left, (bounds.right - TOOLBAR_W).max(bounds.left)),
            bounds.top + TOOLBAR_GAP,
        )
    }
}

unsafe extern "system" fn toolbar_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ToolbarState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            state.paint(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !state.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut tme).is_ok() {
                    state.tracking_mouse = true;
                }
            }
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
        WM_MOUSELEAVE_MSG => {
            state.tracking_mouse = false;
            if state.hover_btn.take().is_some() {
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
            match state.hit_test(pt) {
                Some(BTN_DONE) => {
                    let _ = PostMessageW(
                        state.owner,
                        WM_SCROLL_TOOLBAR_ACTION,
                        WPARAM(FINISH),
                        LPARAM(0),
                    );
                }
                Some(BTN_CANCEL) => {
                    let _ = PostMessageW(
                        state.owner,
                        WM_SCROLL_TOOLBAR_ACTION,
                        WPARAM(CANCEL),
                        LPARAM(0),
                    );
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn ensure_toolbar_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    let res = REGISTERED.get_or_init(|| unsafe {
        let class_name = to_wide_null("EzSnipScrollToolbar");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(toolbar_wndproc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            Err(windows::core::Error::from_win32().to_string())
        } else {
            Ok(())
        }
    });
    if let Err(e) = res {
        logger::log_error("scroll", &format!("RegisterClassExW failed: {e}"));
    }
    Ok(())
}

unsafe extern "system" fn boundary_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_PAINT {
        let accent = COLORREF(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32);
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        if !hdc.is_invalid() {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let brush = CreateSolidBrush(accent);
            let _ = FillRect(hdc, &r, brush);
            let _ = DeleteObject(brush);
            let _ = EndPaint(hwnd, &ps);
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_boundary_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    let res = REGISTERED.get_or_init(|| unsafe {
        let class_name = to_wide_null("EzSnipScrollBoundary");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(boundary_wndproc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            Err(windows::core::Error::from_win32().to_string())
        } else {
            Ok(())
        }
    });
    if let Err(e) = res {
        logger::log_error("scroll", &format!("RegisterClassExW boundary failed: {e}"));
    }
    Ok(())
}

struct Controls {
    owner: HWND,
    badge: HWND,
    border: HWND,
    keys: Vec<i32>,
    target: HWND,
    keys_enabled: bool,
    automatic: bool,
}
impl Drop for Controls {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(self.owner, TIMER);
            for id in &self.keys {
                let _ = UnregisterHotKey(self.owner, *id);
            }
            let _ = DestroyWindow(self.badge);
            if !self.border.is_invalid() {
                let _ = DestroyWindow(self.border);
            }
        }
    }
}
impl Controls {
    // Enter/Esc are registered only for the scroll target. Use the existing
    // status timer to release them on application switches, without refocusing.
    fn sync_keys(&mut self) {
        unsafe {
            let foreground = if cfg!(test) {
                self.owner
            } else {
                GetForegroundWindow()
            };
            self.set_key_scope(foreground);
        }
    }

    fn set_key_scope(&mut self, foreground: HWND) {
        unsafe {
            let enabled = !self.target.is_invalid() && foreground == self.target;
            if self.keys_enabled == enabled {
                return;
            }
            self.keys_enabled = enabled;
            if cfg!(test) || self.automatic {
                return;
            }
            if enabled {
                for (id, key) in [(CANCEL, VK_ESCAPE), (FINISH, VK_RETURN)] {
                    if let Err(e) =
                        RegisterHotKey(self.owner, id as i32, MOD_NOREPEAT, key.0.into())
                    {
                        logger::log_error("scroll", &format!("RegisterHotKey id={id} failed: {e}"));
                    } else {
                        self.keys.push(id as i32);
                    }
                }
            } else {
                for id in self.keys.drain(..) {
                    let _ = UnregisterHotKey(self.owner, id);
                }
            }
            logger::log_info(
                "scroll",
                &format!("target foreground={enabled} keys={}", self.keys.len()),
            );
        }
    }

    unsafe fn new(
        owner: HWND,
        r: Rect,
        theme: ui::theme::Theme,
        automatic: bool,
    ) -> windows::core::Result<Self> {
        let bounds = ui::overlay::monitor_rect_at(r.left, r.top)
            .unwrap_or_else(capture::get_virtual_screen_bounds);
        let (x, y) = toolbar_position(r, bounds);
        let hinstance: HINSTANCE = GetModuleHandleW(None)?.into();
        ensure_toolbar_class(hinstance)?;
        ensure_boundary_class(hinstance)?;
        let class_name = to_wide_null("EzSnipScrollToolbar");
        let title = to_wide_null("EzSnip Scroll");
        let state_ptr = Box::into_raw(Box::new(ToolbarState::new(owner, theme)));
        let badge = match CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            x,
            y,
            TOOLBAR_W,
            TOOLBAR_H,
            None,
            None,
            hinstance,
            Some(state_ptr as *const c_void),
        ) {
            Ok(h) => h,
            Err(e) => {
                drop(Box::from_raw(state_ptr));
                return Err(e);
            }
        };

        let mut border = HWND::default();
        if !cfg!(test) {
            let pad = 2;
            let bw = r.width() + pad * 2;
            let bh = r.height() + pad * 2;
            let b_class = to_wide_null("EzSnipScrollBoundary");
            let b_title = to_wide_null("EzSnip Scroll Region");
            border = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
                PCWSTR(b_class.as_ptr()),
                PCWSTR(b_title.as_ptr()),
                WS_POPUP,
                r.left - pad,
                r.top - pad,
                bw,
                bh,
                None,
                None,
                hinstance,
                Some(theme.accent.0 as usize as *const c_void),
            )
            .unwrap_or_default();
            if !border.is_invalid() {
                let outer = windows::Win32::Graphics::Gdi::CreateRectRgn(0, 0, bw, bh);
                let inner =
                    windows::Win32::Graphics::Gdi::CreateRectRgn(pad, pad, bw - pad, bh - pad);
                let frame = windows::Win32::Graphics::Gdi::CreateRectRgn(0, 0, 0, 0);
                let _ = windows::Win32::Graphics::Gdi::CombineRgn(
                    frame,
                    outer,
                    inner,
                    windows::Win32::Graphics::Gdi::RGN_DIFF,
                );
                let _ = windows::Win32::Graphics::Gdi::SetWindowRgn(border, frame, true);
                let _ = windows::Win32::Graphics::Gdi::DeleteObject(outer);
                let _ = windows::Win32::Graphics::Gdi::DeleteObject(inner);
                let _ = SetWindowDisplayAffinity(border, WDA_EXCLUDEFROMCAPTURE);
                let _ = ShowWindow(border, SW_SHOWNOACTIVATE);
            }
        }

        let mut c = Self {
            owner,
            badge,
            border,
            keys: Vec::new(),
            target: if cfg!(test) {
                owner
            } else {
                capture::scroll_target(r).unwrap_or_else(|| GetForegroundWindow())
            },
            keys_enabled: false,
            automatic,
        };
        let rgn = windows::Win32::Graphics::Gdi::CreateRoundRectRgn(
            0,
            0,
            TOOLBAR_W + 1,
            TOOLBAR_H + 1,
            16,
            16,
        );
        let _ = windows::Win32::Graphics::Gdi::SetWindowRgn(badge, rgn, true);
        ui::theme::apply_native_window_theme(badge, &theme, true);
        SetWindowDisplayAffinity(badge, WDA_EXCLUDEFROMCAPTURE)?;
        c.sync_keys();
        if SetTimer(owner, TIMER, 60, None) == 0 {
            return Err(windows::core::Error::from_win32());
        }
        if !cfg!(test) {
            let _ = ShowWindow(badge, SW_SHOWNOACTIVATE);
        }
        Ok(c)
    }

    unsafe fn set_status(&self, text: String, is_warning: bool) {
        let ptr = GetWindowLongPtrW(self.badge, GWLP_USERDATA) as *mut ToolbarState;
        if !ptr.is_null() {
            let state = &mut *ptr;
            if state.text != text || state.is_warning != is_warning {
                state.text = text;
                state.is_warning = is_warning;
                let _ = InvalidateRect(self.badge, None, false);
            }
        }
    }
}

type Ready = Result<(Stage, CompositionResult), String>;
pub(super) struct Session {
    last_progress: std::time::Instant,
    guard: Option<input::Guard>,
    controls: Controls,
    signals: Arc<Signals>,
    rx: mpsc::Receiver<Ready>,
    generation: u64,
    seq: u32,
    new_batch: bool,
    epoch: usize,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.signals.cancel.store(true, Ordering::Release);
        self.guard.take();
        logger::log_info(
            "scroll",
            &format!(
                "end target foreground={}",
                unsafe { GetForegroundWindow() } == self.controls.target
            ),
        );
        if self.epoch == compose::worker::epoch() {
            compose::worker::invalidate_batch();
        }
        hotkey::set_capture_active(false);
    }
}

impl AppState {
    pub(super) fn start_scroll(
        &mut self,
        rect: Rect,
        first: CapturedImage,
        new_batch: bool,
        theme: ui::theme::Theme,
    ) {
        logger::log_info(
            "scroll",
            &format!(
                "start {}x{} new_batch={new_batch}",
                first.width, first.height
            ),
        );
        let automatic = self.settings.automatic_scroll;
        let controls = match unobstructed(rect, 0, 0).and_then(|_| {
            unsafe { Controls::new(self.hwnd, rect, theme, automatic) }
                .map_err(|e| format!("Cannot start scroll controls: {e}"))
        }) {
            Ok(c) => c,
            Err(message) => {
                self.scroll_error(message);
                return;
            }
        };
        logger::log_info(
            "scroll",
            &format!("toolbar ready registered_keys={}", controls.keys.len()),
        );
        let badge = controls.badge.0 as isize;
        let border = controls.border.0 as isize;
        let batch = self.batch.borrow();
        let dir = batch.active_dir();
        let mut paths = if new_batch {
            vec![]
        } else {
            batch.item_paths()
        };
        let generation = batch.generation();
        drop(batch);
        let layout = self.settings.batch_layout;
        let (tx, rx) = mpsc::channel();
        let signals = Arc::new(Signals::default());
        let target = controls.target.0 as isize;
        let guard = if automatic && !cfg!(test) {
            match input::Guard::install(self.hwnd, controls.target, rect, signals.clone()) {
                Ok(g) => Some(g),
                Err(e) => {
                    drop(controls);
                    self.scroll_error(e);
                    return;
                }
            }
        } else {
            None
        };
        logger::scroll_trace(|| {
            format!(
                "automatic={automatic} filters_installed={} target_foreground={}",
                guard.is_some(),
                controls.keys_enabled
            )
        });
        self.capturing = true;
        hotkey::set_capture_active(true);
        self.compose_job_seq += 1;
        compose::worker::invalidate_batch();
        let epoch = compose::worker::epoch();
        self.scroll = Some(Session {
            last_progress: std::time::Instant::now(),
            guard,
            controls,
            signals: signals.clone(),
            rx,
            generation,
            new_batch,
            seq: unsafe { GetClipboardSequenceNumber() },
            epoch,
        });
        logger::log_info("scroll", "session initialized");
        // Tests exercise native hidden controls and session setup without reading the desktop.
        if cfg!(test) {
            signals.finish.store(true, Ordering::Release);
            let copy = first.clone();
            assert!(sample(first, &signals, || Ok(copy.clone()), |_| panic!()).is_ok());
            return;
        }
        compose::worker::submit(false, move || {
            let result = (|| -> Ready {
                signals.check()?;
                unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.map_err(|e| e.to_string())?;
                logger::log_info("scroll", "sampling started");
                let grab = || {
                    unobstructed(rect, badge, border)?;
                    capture::capture_region(rect)
                };
                let wait = |delay: u64| {
                    for _ in 0..delay.div_ceil(15) {
                        if signals.cancel.load(Ordering::Acquire)
                            || epoch != compose::worker::epoch()
                        {
                            signals.cancel.store(true, Ordering::Release);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(15));
                    }
                };
                let img = if automatic {
                    if first.width > 16384
                        || first.height > 8192
                        || first.bgra.len() > LIMITS.max_bytes
                    {
                        return Err("Scroll region exceeds memory limit".into());
                    }
                    drop(first);
                    automatic::capture(target, rect, &signals, grab, wait)
                } else {
                    sample(first, &signals, grab, wait)
                };
                signals.driving.store(false, Ordering::Release);
                let img = img?;
                signals.status("Preparing batch…".into(), false);
                let stage = Stage::create(dir, img)?;
                signals.check()?;
                paths.push(stage.path.clone());
                let comp = compose_from_paths(
                    &paths,
                    layout,
                    &ComposeConfig::default(),
                    Some(compose::worker::Ticket::Batch(epoch)),
                )?;
                signals.check()?;
                Ok((stage, comp))
            })();
            signals.driving.store(false, Ordering::Release);
            let _ = tx.send(result);
        });
    }

    fn scroll_error(&mut self, message: String) {
        logger::log_error("scroll", &message);
        if cfg!(test) {
            panic!("{message}");
        }
        self.show_notification(NotificationContent::Error {
            title: "Scroll capture stopped".into(),
            message,
        });
    }

    pub(super) fn scroll_message(&mut self, msg: u32, id: usize) -> bool {
        let session = self.scroll.as_mut().unwrap();
        if msg == WM_HOTKEY || (msg == WM_TIMER && id == TIMER) {
            session.controls.sync_keys();
            if session.guard.is_some() {
                if session.signals.cancel.load(Ordering::Acquire) {
                    self.scroll.take();
                    self.capturing = false;
                    return true;
                } else if !session.signals.driving.load(Ordering::Acquire) {
                    session.guard.take();
                } else if session.last_progress.elapsed() > Duration::from_secs(8) {
                    self.scroll.take();
                    self.capturing = false;
                    self.scroll_error("Scroll target timed out. Try Manual scroll.".into());
                    return true;
                } else if !session.controls.keys_enabled {
                    self.scroll.take();
                    self.capturing = false;
                    return true;
                }
            }
            if msg == WM_HOTKEY && !session.controls.keys_enabled {
                return false;
            }
        }
        match (msg, id) {
            (WM_HOTKEY | WM_SCROLL_TOOLBAR_ACTION, CANCEL) => {
                logger::log_info("scroll", "cancelled by user");
                self.scroll.take();
                self.capturing = false;
            }
            (WM_HOTKEY | WM_SCROLL_TOOLBAR_ACTION, FINISH) => {
                session.signals.finish.store(true, Ordering::Release);
            }
            (WM_TIMER, TIMER) => {
                if let Some(status) = session.signals.status.lock().unwrap().take() {
                    session.last_progress = std::time::Instant::now();
                    unsafe {
                        session.controls.set_status(status.text, status.is_warning);
                    }
                }
                let ready = match session.rx.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => return true,
                    Err(_) => Err("Scroll worker interrupted".into()),
                    Ok(value) => value,
                };
                let session = self.scroll.take().unwrap();
                let result = ready.and_then(|(mut stage, comp)| {
                    let batch = self.batch.borrow().clone();
                    if session.generation != batch.generation()
                        || session.epoch != compose::worker::epoch()
                    {
                        return Err("Batch changed".into());
                    }
                    if batch_at_capacity(
                        batch.len(),
                        self.settings.max_batch_items,
                        session.new_batch,
                    ) {
                        return Err("Batch full".into());
                    }
                    if unsafe { GetClipboardSequenceNumber() } != session.seq {
                        return Err("Clipboard changed during scroll".into());
                    }
                    let page = comp.pages.first().ok_or("No output page")?;
                    let updated = batch.commit_scroll(
                        stage.path.clone(),
                        stage.size,
                        session.new_batch,
                        || clipboard::copy_checked(page, self.hwnd, Some(session.seq)),
                    )?;
                    stage.committed = true;
                    *self.batch.borrow_mut() = updated;
                    Ok(comp)
                });
                drop(session);
                self.capturing = false;
                match result {
                    Err(message) => self.scroll_error(message),
                    Ok(comp) => {
                        self.refresh_tooltip();
                        let batch_gen = self.batch.borrow().generation();
                        self.publish_composition(
                            ComposeJobOutput {
                                clipboard_seq: 0,
                                job_id: self.compose_job_seq,
                                batch_gen,
                                show_notification: true,
                                copy_clipboard: false,
                                result: Ok(comp),
                            },
                            true,
                        );
                    }
                }
            }
            (
                WM_TRAYICON
                | WM_COMMAND
                | WM_BATCH_UI_ACTION
                | WM_NOTIFICATION_ACTION
                | WM_ACTIVATE_COLLECTION,
                _,
            ) => {}
            _ => return false,
        }
        true
    }
}
#[cfg(test)]
pub(super) fn exercise_finish(app: &mut AppState, done: bool) {
    let controls = &mut app.scroll.as_mut().unwrap().controls;
    assert!(controls.keys_enabled);
    controls.set_key_scope(HWND::default());
    assert!(!controls.keys_enabled);
    controls.set_key_scope(controls.target);
    assert!(controls.keys_enabled);
    let badge = controls.badge;
    assert!(unsafe { IsWindow(badge) }.as_bool());
    if done {
        assert!(app.scroll_message(WM_SCROLL_TOOLBAR_ACTION, FINISH));
        assert!(app
            .scroll
            .as_ref()
            .unwrap()
            .signals
            .finish
            .load(Ordering::Acquire));
        // Model the worker completing without publishing to the system clipboard.
        app.scroll.take();
        app.capturing = false;
    } else {
        assert!(app.scroll_message(WM_HOTKEY, CANCEL));
    }
    assert!(!unsafe { IsWindow(badge) }.as_bool());
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn rows(y: u32, h: u32) -> CapturedImage {
        let mut bgra = Vec::new();
        for r in y..y + h {
            for x in 0..128u32 {
                let b = (r * 128 + x).wrapping_mul(2654435761).to_le_bytes();
                bgra.extend([b[0], b[1], b[2], 255]);
            }
        }
        CapturedImage {
            width: 128,
            height: h,
            bgra,
        }
    }
    #[test]
    fn acquisition_backoff_rejection_and_recovery() {
        let s = Signals::default();
        let mut frames = [0, 0, 84, 500, 116, 116].into_iter();
        let mut delays = vec![];
        let img = sample(
            rows(0, 256),
            &s,
            || Ok(rows(frames.next().unwrap(), 256)),
            |ms| {
                delays.push(ms);
                if delays.len() == 3 || delays.len() == 5 {
                    s.finish.store(true, Ordering::Release);
                }
                if delays.len() == 4 {
                    let st = s.status.lock().unwrap().clone().unwrap();
                    assert!(st.text.contains("Too fast") && st.is_warning);
                }
            },
        )
        .unwrap();
        assert_eq!(delays, [90, 90, 45, 75, 75]);
        assert_eq!(img.bgra, rows(0, 372).bgra);
    }

    #[test]
    fn rendering_change_does_not_trigger_too_fast_or_block_finish() {
        let s = Signals::default();
        let base = rows(0, 256);
        let mut hover = rows(0, 256);
        for r in 30..40 {
            let p = r * 512;
            hover.bgra[p..p + 24].fill(0xCC);
        }
        let mut seq = [hover.clone(), rows(32, 256), {
            let mut h2 = rows(32, 256);
            for r in 30..40 {
                let p = r * 512;
                h2.bgra[p..p + 24].fill(0xDD);
            }
            h2
        }]
        .into_iter();
        let mut delays = vec![];
        let img = sample(
            base,
            &s,
            || Ok(seq.next().unwrap()),
            |ms| {
                delays.push(ms);
                let st = s.status.lock().unwrap().clone().unwrap();
                assert!(!st.is_warning);
                assert!(!st.text.contains("Too fast"));
                if delays.len() == 2 {
                    s.finish.store(true, Ordering::Release);
                }
            },
        )
        .unwrap();
        assert_eq!(delays, [45, 45]);
        assert_eq!(img.bgra, rows(0, 288).bgra);
    }

    #[test]
    fn manual_mode_bounds_repeated_rejections() {
        let mut count = 0;
        let result = sample(
            rows(0, 256),
            &Signals::default(),
            || {
                count += 1;
                Ok(rows(500, 256))
            },
            |_| {},
        );
        assert!(result.is_err());
        assert_eq!(count, 40);
    }
    #[test]
    fn reverse_scroll_shows_clear_guidance_and_recovers() {
        let s = Signals::default();
        let mut frames = [64, 40, 100, 100].into_iter();
        let mut step = 0;
        let img = sample(
            rows(0, 256),
            &s,
            || Ok(rows(frames.next().unwrap(), 256)),
            |_| {
                step += 1;
                if step == 2 {
                    let st = s.status.lock().unwrap().clone().unwrap();
                    assert!(st.text.contains("Scrolled up") && st.is_warning);
                }
                if step == 3 {
                    s.finish.store(true, Ordering::Release);
                }
            },
        )
        .unwrap();
        assert_eq!(img.bgra, rows(0, 356).bgra);
    }
    #[test]
    fn enter_requires_fresh_frame_and_settled_tail() {
        let s = Signals::default();
        s.finish.store(true, Ordering::Release);
        let mut reads = 0;
        let img = sample(
            rows(0, 256),
            &s,
            || {
                reads += 1;
                Ok(rows(32, 256))
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(reads, 2);
        assert_eq!(img.bgra, rows(0, 288).bgra);
    }
    #[test]
    fn failed_grab_and_escape_never_return_partial_image() {
        let s = Signals::default();
        assert!(sample(rows(0, 256), &s, || Err("BitBlt".into()), |_| panic!()).is_err());
        assert!(sample(
            rows(0, 256),
            &s,
            || Ok(rows(64, 256)),
            |_| s.cancel.store(true, Ordering::Release)
        )
        .is_err());
        assert!(sample(rows(0, 256), &s, || panic!(), |_| panic!()).is_err());
    }
    #[test]
    fn staged_append_new_batch_and_clipboard_rollback() {
        let root = std::env::temp_dir().join(format!(
            "scroll-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut b = BatchStore::open_or_create(root.clone()).unwrap();
        let old = b.append_capture(&rows(0, 128), "start".into()).unwrap();
        let old_bytes = std::fs::read(&old.file_path).unwrap();
        for new in [false, true] {
            let stage = Stage::create(b.active_dir(), rows(10, 300)).unwrap();
            let path = stage.path.clone();
            assert!(b
                .clone()
                .commit_scroll(path.clone(), stage.size, new, || Err(
                    "Clipboard changed".into()
                ))
                .is_err());
            drop(stage);
            assert!(!path.exists());
            assert_eq!(
                BatchStore::open_or_create(root.clone())
                    .unwrap()
                    .item_paths(),
                b.item_paths()
            );
            assert_eq!(std::fs::read(&old.file_path).unwrap(), old_bytes);
        }
        for new in [false, true] {
            let mut stage = Stage::create(b.active_dir(), rows(10, 300)).unwrap();
            b = b
                .commit_scroll(stage.path.clone(), stage.size, new, || Ok(()))
                .unwrap();
            stage.committed = true;
            assert_eq!(b.len(), if new { 1 } else { 2 });
            assert_eq!(
                BatchStore::open_or_create(root.clone())
                    .unwrap()
                    .item_paths(),
                b.item_paths()
            );
            assert_eq!(
                CapturedImage::load_png(&stage.path).unwrap().bgra,
                rows(10, 300).bgra
            );
        }
        assert_eq!(
            std::fs::read(root.join("archive_0001/batch_0001.png")).unwrap(),
            old_bytes
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
