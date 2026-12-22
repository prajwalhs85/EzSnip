use std::ffi::c_void;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, CreateCompatibleDC, CreateDIBSection, CreatePen, DeleteDC, DeleteObject, LineTo,
    MoveToEx, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HDC, PS_SOLID,
};

include!(concat!(env!("OUT_DIR"), "/tabler_icons.rs"));

/// Renders a 24x24-viewBox Tabler outline icon scaled cleanly into `size`×`size` at `(x, y)`.
pub unsafe fn draw_tabler_icon(
    hdc: HDC,
    polylines: &[&[(f32, f32)]],
    x: i32,
    y: i32,
    size: i32,
    stroke_px: i32,
    color: COLORREF,
) {
    let pen = CreatePen(PS_SOLID, stroke_px, color);
    let old_pen = SelectObject(hdc, pen);
    let scale = size as f32 / 24.0;

    for poly in polylines {
        let Some(&(x0, y0)) = poly.first() else {
            continue;
        };
        let px0 = x + (x0 * scale).round() as i32;
        let py0 = y + (y0 * scale).round() as i32;
        let _ = MoveToEx(hdc, px0, py0, None);

        if poly.len() == 1 {
            let _ = LineTo(hdc, px0 + 1, py0);
            continue;
        }
        for &(px, py) in &poly[1..] {
            let ix = x + (px * scale).round() as i32;
            let iy = y + (py * scale).round() as i32;
            let _ = LineTo(hdc, ix, iy);
        }
    }

    SelectObject(hdc, old_pen);
    let _ = DeleteObject(pen);
}

/// Renders an antialiased supersampled alpha mask (`mask_size`×`mask_size`) tinted to `color`,
/// scaled to `draw_size`×`draw_size` at `(x, y)` via premultiplied `AlphaBlend`.
pub unsafe fn draw_mask_icon(
    hdc: HDC,
    mask: &[u8],
    mask_size: i32,
    x: i32,
    y: i32,
    draw_size: i32,
    color: COLORREF,
) {
    let expected = (mask_size * mask_size) as usize;
    if mask.len() != expected || mask_size <= 0 || draw_size <= 0 {
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: mask_size,
            biHeight: -mask_size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [Default::default()],
    };
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let Ok(bitmap) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0) else {
        return;
    };
    if ptr.is_null() {
        let _ = DeleteObject(bitmap);
        return;
    }
    let dc = CreateCompatibleDC(hdc);
    if !dc.is_invalid() {
        let [r, g, b, _] = color.0.to_le_bytes();
        let bytes = std::slice::from_raw_parts_mut(ptr as *mut u8, expected * 4);
        for (px, &a) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
            let premul = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
            px[0] = premul(b);
            px[1] = premul(g);
            px[2] = premul(r);
            px[3] = a;
        }
        let old = SelectObject(dc, bitmap);
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        let _ = AlphaBlend(
            hdc, x, y, draw_size, draw_size, dc, 0, 0, mask_size, mask_size, blend,
        );
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
    }
    let _ = DeleteObject(bitmap);
}
