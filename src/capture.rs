use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetSystemMetrics, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn normalized(self) -> Self {
        Self {
            left: self.left.min(self.right),
            top: self.top.min(self.bottom),
            right: self.left.max(self.right),
            bottom: self.top.max(self.bottom),
        }
    }

    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let r = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        if r.is_empty() {
            None
        } else {
            Some(r)
        }
    }
}

#[derive(Debug, Clone)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    /// Top-down 32-bit BGRA pixel buffer (`width * height * 4` bytes).
    pub bgra: Vec<u8>,
}

impl CapturedImage {
    /// Crops a rectangle in virtual-screen coordinates from this image,
    /// given the virtual-screen origin `(origin_x, origin_y)` of `self`.
    pub fn crop(&self, origin_x: i32, origin_y: i32, rect: Rect) -> Option<CapturedImage> {
        let img_bounds = Rect::new(
            origin_x,
            origin_y,
            origin_x + self.width as i32,
            origin_y + self.height as i32,
        );
        let clipped = rect.normalized().intersection(img_bounds)?;
        let cw = clipped.width() as u32;
        let ch = clipped.height() as u32;
        if cw == 0 || ch == 0 {
            return None;
        }

        let src_x = (clipped.left - origin_x) as usize;
        let src_y = (clipped.top - origin_y) as usize;
        let src_stride = (self.width as usize) * 4;
        let dst_stride = (cw as usize) * 4;

        let mut out = vec![0u8; dst_stride * (ch as usize)];
        for row in 0..(ch as usize) {
            let src_start = (src_y + row) * src_stride + src_x * 4;
            let dst_start = row * dst_stride;
            out[dst_start..dst_start + dst_stride]
                .copy_from_slice(&self.bgra[src_start..src_start + dst_stride]);
        }

        Some(CapturedImage {
            width: cw,
            height: ch,
            bgra: out,
        })
    }

    /// Converts the top-down BGRA buffer to top-down RGBA for PNG encoding.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.bgra.len());
        for px in self.bgra.as_chunks::<4>().0 {
            rgba.push(px[2]); // R
            rgba.push(px[1]); // G
            rgba.push(px[0]); // B
            rgba.push(px[3]); // A
        }
        rgba
    }

    /// Saves the captured image as a lossless 8-bit RGBA PNG.
    pub fn save_png(&self, path: &Path) -> Result<(), String> {
        let file = File::create(path).map_err(|e| format!("Failed to create PNG file: {e}"))?;
        let writer = BufWriter::new(file);

        let mut encoder = png::Encoder::new(writer, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Default);

        let mut png_writer = encoder
            .write_header()
            .map_err(|e| format!("Failed to write PNG header: {e}"))?;

        let rgba = self.to_rgba();
        png_writer
            .write_image_data(&rgba)
            .map_err(|e| format!("Failed to encode PNG data: {e}"))?;

        Ok(())
    }

    /// Loads a lossless RGBA/RGB PNG file back into a top-down 32-bit BGRA `CapturedImage`.
    pub fn load_png(path: &Path) -> Result<CapturedImage, String> {
        let file = File::open(path).map_err(|e| format!("Failed to open PNG file: {e}"))?;
        let decoder = png::Decoder::new(std::io::BufReader::new(file));
        let mut reader = decoder
            .read_info()
            .map_err(|e| format!("Failed to read PNG info: {e}"))?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| format!("Failed to decode PNG frame: {e}"))?;

        let raw = &buf[..info.buffer_size()];
        let mut bgra = Vec::with_capacity((info.width as usize) * (info.height as usize) * 4);

        match info.color_type {
            png::ColorType::Rgba => {
                for px in raw.as_chunks::<4>().0 {
                    bgra.push(px[2]);
                    bgra.push(px[1]);
                    bgra.push(px[0]);
                    bgra.push(px[3]);
                }
            }
            png::ColorType::Rgb => {
                for px in raw.as_chunks::<3>().0 {
                    bgra.push(px[2]);
                    bgra.push(px[1]);
                    bgra.push(px[0]);
                    bgra.push(0xFF);
                }
            }
            other => {
                return Err(format!("Unsupported PNG color type: {other:?}"));
            }
        }

        Ok(CapturedImage {
            width: info.width,
            height: info.height,
            bgra,
        })
    }

    /// Produces an aspect-fit downscaled BGRA image within `(max_w, max_h)` using bilinear sampling.
    pub fn scaled_to_fit(&self, max_w: u32, max_h: u32) -> CapturedImage {
        if self.width == 0 || self.height == 0 || max_w == 0 || max_h == 0 {
            return CapturedImage {
                width: 1,
                height: 1,
                bgra: vec![0, 0, 0, 255],
            };
        }

        let scale = (max_w as f64 / self.width as f64)
            .min(max_h as f64 / self.height as f64)
            .min(1.0);
        let dst_w = ((self.width as f64 * scale).round() as u32).max(1);
        let dst_h = ((self.height as f64 * scale).round() as u32).max(1);

        let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
        let src_w = self.width as usize;
        let src_h = self.height as usize;

        for dy in 0..(dst_h as usize) {
            let sy = ((dy as f64 + 0.5) * (src_h as f64) / (dst_h as f64) - 0.5)
                .clamp(0.0, (src_h - 1) as f64);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(src_h - 1);
            let fy = sy - y0 as f64;

            for dx in 0..(dst_w as usize) {
                let sx = ((dx as f64 + 0.5) * (src_w as f64) / (dst_w as f64) - 0.5)
                    .clamp(0.0, (src_w - 1) as f64);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(src_w - 1);
                let fx = sx - x0 as f64;

                let idx00 = (y0 * src_w + x0) * 4;
                let idx10 = (y0 * src_w + x1) * 4;
                let idx01 = (y1 * src_w + x0) * 4;
                let idx11 = (y1 * src_w + x1) * 4;

                let dst_idx = (dy * (dst_w as usize) + dx) * 4;
                for c in 0..4 {
                    let v00 = self.bgra[idx00 + c] as f64;
                    let v10 = self.bgra[idx10 + c] as f64;
                    let v01 = self.bgra[idx01 + c] as f64;
                    let v11 = self.bgra[idx11 + c] as f64;
                    let top = v00 + (v10 - v00) * fx;
                    let bot = v01 + (v11 - v01) * fx;
                    out[dst_idx + c] = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }

        CapturedImage {
            width: dst_w,
            height: dst_h,
            bgra: out,
        }
    }
}

#[derive(Debug, Clone)]
pub struct VirtualScreenSnapshot {
    pub bounds: Rect,
    pub image: CapturedImage,
    pub windows: Vec<Rect>,
}

pub fn get_virtual_screen_bounds() -> Rect {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        Rect::new(x, y, x + w, y + h)
    }
}

/// Captures the entire virtual screen (all monitors, including negative coordinates)
/// and snapshots visible top-level window bounds in z-order.
/// Must be called BEFORE showing any capture overlay so the overlay is never included.
pub fn capture_virtual_screen() -> Result<VirtualScreenSnapshot, String> {
    let bounds = get_virtual_screen_bounds();
    let windows = enumerate_visible_windows(bounds, None).windows;
    Ok(VirtualScreenSnapshot {
        bounds,
        windows,
        image: capture_region(bounds)?,
    })
}

pub fn capture_region(bounds: Rect) -> Result<CapturedImage, String> {
    let width = bounds.width();
    let height = bounds.height();
    if bounds.is_empty() || bounds.intersection(get_virtual_screen_bounds()) != Some(bounds) {
        return Err("Capture region outside desktop".into());
    }

    unsafe {
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return Err("GetDC(NULL) failed".to_string());
        }

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            ReleaseDC(HWND::default(), screen_dc);
            return Err("CreateCompatibleDC failed".to_string());
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // Top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default()],
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
            .map_err(|e| {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(HWND::default(), screen_dc);
                format!("CreateDIBSection failed: {e}")
            })?;

        if bits_ptr.is_null() {
            let _ = DeleteObject(hbitmap);
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
            return Err("CreateDIBSection returned null pixel pointer".to_string());
        }

        let old_obj = SelectObject(mem_dc, hbitmap);
        let blt_res = if old_obj.is_invalid() {
            Err(windows::core::Error::from_win32())
        } else {
            BitBlt(
                mem_dc,
                0,
                0,
                width,
                height,
                screen_dc,
                bounds.left,
                bounds.top,
                SRCCOPY | CAPTUREBLT,
            )
            .and_then(|_| windows::Win32::Graphics::Gdi::GdiFlush().ok())
        };

        let byte_len = (width as usize) * (height as usize) * 4;
        let mut bgra = vec![0u8; byte_len];
        if blt_res.is_ok() {
            std::ptr::copy_nonoverlapping(bits_ptr as *const u8, bgra.as_mut_ptr(), byte_len);
            // Force opaque alpha on all captured screen pixels.
            for px in bgra.as_chunks_mut::<4>().0 {
                px[3] = 0xFF;
            }
        }

        SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(hbitmap);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND::default(), screen_dc);

        blt_res.map_err(|e| format!("BitBlt failed: {e}"))?;

        Ok(CapturedImage {
            width: width as u32,
            height: height as u32,
            bgra,
        })
    }
}

struct EnumState {
    own_pid: u32,
    virtual_bounds: Rect,
    windows: Vec<Rect>,
    point: Option<(i32, i32)>,
    target: Option<HWND>,
}

pub fn scroll_target(region: Rect) -> Option<HWND> {
    let center = (
        region.left + region.width() / 2,
        region.top + region.height() / 2,
    );
    enumerate_visible_windows(get_virtual_screen_bounds(), Some(center)).target
}

fn enumerate_visible_windows(virtual_bounds: Rect, point: Option<(i32, i32)>) -> EnumState {
    let mut state = EnumState {
        own_pid: unsafe { GetCurrentProcessId() },
        virtual_bounds,
        windows: Vec::new(),
        point,
        target: None,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut EnumState);

        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == state.own_pid {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        let cloak_res = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloak_res.is_ok() && cloaked != 0 {
            return BOOL(1);
        }

        let mut raw_rect = RECT::default();
        let frame_res = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut raw_rect as *mut RECT as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        );
        if frame_res.is_err() {
            return BOOL(1);
        }

        let r = Rect::new(raw_rect.left, raw_rect.top, raw_rect.right, raw_rect.bottom);
        if let Some(clipped) = r.intersection(state.virtual_bounds) {
            // Skip tiny/invisible helper windows.
            if clipped.width() >= 16 && clipped.height() >= 16 {
                if let Some((x, y)) = state.point {
                    use windows::Win32::UI::WindowsAndMessaging::{
                        GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
                    };
                    if clipped.contains(x, y)
                        && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32
                            & (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT).0
                            == 0
                    {
                        state.target = Some(hwnd);
                        return BOOL(0);
                    }
                } else {
                    state.windows.push(clipped);
                }
            }
        }

        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut state as *mut EnumState as isize),
        );
    }
    state
}

/// Finds the topmost window rectangle under `(x, y)` in virtual-screen coordinates.
pub fn find_window_at(windows: &[Rect], x: i32, y: i32) -> Option<Rect> {
    windows.iter().copied().find(|r| r.contains(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_normalization_and_intersection() {
        let r = Rect::new(100, 200, 50, 120).normalized();
        assert_eq!(r, Rect::new(50, 120, 100, 200));
        assert_eq!(r.width(), 50);
        assert_eq!(r.height(), 80);

        let a = Rect::new(-1920, 0, 0, 1080);
        let b = Rect::new(-2000, -100, -1000, 500);
        let inter = a.intersection(b).unwrap();
        assert_eq!(inter, Rect::new(-1920, 0, -1000, 500));
    }

    #[test]
    fn crop_with_negative_virtual_origin() {
        // 4x4 image starting at (-1920, -1080)
        let mut bgra = vec![0u8; 4 * 4 * 4];
        // Set pixel at (2, 1) -> virtual (-1918, -1079) to B=10, G=20, R=30, A=255
        let idx = (4 + 2) * 4;
        bgra[idx] = 10;
        bgra[idx + 1] = 20;
        bgra[idx + 2] = 30;
        bgra[idx + 3] = 255;

        let img = CapturedImage {
            width: 4,
            height: 4,
            bgra,
        };

        let cropped = img
            .crop(-1920, -1080, Rect::new(-1918, -1079, -1917, -1078))
            .unwrap();
        assert_eq!(cropped.width, 1);
        assert_eq!(cropped.height, 1);
        assert_eq!(cropped.bgra, vec![10, 20, 30, 255]);
        assert_eq!(cropped.to_rgba(), vec![30, 20, 10, 255]);
    }

    #[test]
    fn save_lossless_png_roundtrip() {
        let img = CapturedImage {
            width: 2,
            height: 2,
            bgra: vec![
                1, 2, 3, 255, 4, 5, 6, 255, // row 0
                7, 8, 9, 255, 10, 11, 12, 255, // row 1
            ],
        };
        let temp_path = std::env::temp_dir().join("ezsnip_test_roundtrip.png");
        img.save_png(&temp_path).unwrap();

        let decoder = png::Decoder::new(File::open(&temp_path).unwrap());
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(info.width, 2);
        assert_eq!(info.height, 2);
        assert_eq!(&buf[..info.buffer_size()], img.to_rgba().as_slice());

        let _ = std::fs::remove_file(temp_path);
    }

    #[test]
    fn find_window_respects_z_order() {
        let front = Rect::new(100, 100, 300, 300);
        let back = Rect::new(0, 0, 500, 500);
        let list = [front, back];
        assert_eq!(find_window_at(&list, 150, 150), Some(front));
        assert_eq!(find_window_at(&list, 50, 50), Some(back));
        assert_eq!(find_window_at(&list, 600, 600), None);
    }
}
