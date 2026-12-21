use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::{
    CreatePen, DeleteObject, LineTo, MoveToEx, SelectObject, HDC, PS_SOLID,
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
