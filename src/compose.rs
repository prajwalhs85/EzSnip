use std::path::PathBuf;

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

use crate::capture::CapturedImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchLayout {
    SmartGrid,
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone)]
pub struct ComposeConfig {
    pub padding: u32,
    pub gap: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub max_pixels: u64,
    pub background_bgra: [u8; 4],
}

impl Default for ComposeConfig {
    fn default() -> Self {
        Self {
            padding: 16,
            gap: 12,
            max_width: 8192,
            max_height: 8192,
            max_pixels: 32_000_000,
            background_bgra: [26, 28, 30, 255],
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompositionResult {
    pub pages: Vec<CapturedImage>,
    pub png: Vec<Vec<u8>>,
    pub transcript: String,
    pub total_items: usize,
}

/// High-quality Lanczos3 resize via `fast_image_resize` (no-op if dimensions match).
pub fn resize_lanczos3(
    src: &CapturedImage,
    dst_w: u32,
    dst_h: u32,
) -> Result<CapturedImage, String> {
    if src.width == dst_w && src.height == dst_h {
        return Ok(src.clone());
    }
    if src.width == 0 || src.height == 0 || dst_w == 0 || dst_h == 0 {
        return Err("Cannot resize image with zero dimensions".to_string());
    }

    let src_img =
        fast_image_resize::images::ImageRef::new(src.width, src.height, &src.bgra, PixelType::U8x4)
            .map_err(|e| format!("fast_image_resize source error: {e}"))?;
    let mut dst_img = Image::new(dst_w, dst_h, PixelType::U8x4);

    let mut resizer = Resizer::new();
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));
    resizer
        .resize(&src_img, &mut dst_img, Some(&options))
        .map_err(|e| format!("fast_image_resize failed: {e}"))?;

    Ok(CapturedImage {
        width: dst_w,
        height: dst_h,
        bgra: dst_img.into_vec(),
    })
}

mod adaptive;
pub(crate) use adaptive::encode_scroll;
mod ocr;
pub use adaptive::compose_from_paths;
#[cfg(test)]
/// Composes in-memory `CapturedImage`s in chronological order using `layout` and `config`.
pub fn compose_images(
    images: &[CapturedImage],
    layout: BatchLayout,
    config: &ComposeConfig,
) -> Result<CompositionResult, String> {
    if images.is_empty() {
        return Err("Cannot compose an empty batch".to_string());
    }

    let inner_max_w = config.max_width.saturating_sub(config.padding * 2).max(1);
    let inner_max_h = config.max_height.saturating_sub(config.padding * 2).max(1);

    // Ensure every individual image fits within a single page without exceeding memory/canvas caps.
    let mut normalized = Vec::with_capacity(images.len());
    for img in images {
        let mut scale = 1.0f64;
        if img.width > inner_max_w {
            scale = scale.min(inner_max_w as f64 / img.width as f64);
        }
        if img.height > inner_max_h {
            scale = scale.min(inner_max_h as f64 / img.height as f64);
        }
        let max_inner_px = config.max_pixels.saturating_sub(
            (config.padding as u64) * (config.max_width as u64 + config.max_height as u64),
        );
        let img_px = (img.width as u64) * (img.height as u64);
        if max_inner_px > 0 && img_px > max_inner_px {
            scale = scale.min((max_inner_px as f64 / img_px as f64).sqrt());
        }

        if scale < 1.0 {
            let nw = ((img.width as f64 * scale).floor() as u32).max(1);
            let nh = ((img.height as f64 * scale).floor() as u32).max(1);
            normalized.push(resize_lanczos3(img, nw, nh)?);
        } else {
            normalized.push(img.clone());
        }
    }

    let pages = match layout {
        BatchLayout::Vertical => compose_vertical(&normalized, config),
        BatchLayout::Horizontal => compose_horizontal(&normalized, config),
        BatchLayout::SmartGrid => compose_smart_grid(&normalized, config),
    };

    Ok(CompositionResult {
        png: vec![],
        transcript: String::new(),
        pages,
        total_items: images.len(),
    })
}

#[cfg(test)]
fn compose_vertical(images: &[CapturedImage], cfg: &ComposeConfig) -> Vec<CapturedImage> {
    let mut pages = Vec::new();
    let mut start = 0;

    while start < images.len() {
        let mut end = start;
        let mut max_w = 0u32;
        let mut total_h = cfg.padding * 2;

        while end < images.len() {
            let img = &images[end];
            let next_w = max_w.max(img.width);
            let canvas_w = next_w + cfg.padding * 2;
            let next_h = total_h + img.height + if end > start { cfg.gap } else { 0 };

            let fits = canvas_w <= cfg.max_width
                && next_h <= cfg.max_height
                && (canvas_w as u64) * (next_h as u64) <= cfg.max_pixels;

            if end > start && !fits {
                break;
            }
            max_w = next_w;
            total_h = next_h;
            end += 1;
        }

        let canvas_w = max_w + cfg.padding * 2;
        let mut canvas = new_canvas(canvas_w, total_h, cfg.background_bgra);
        let mut y = cfg.padding;
        for img in &images[start..end] {
            let x = (canvas_w - img.width) / 2;
            blit_image(&mut canvas, img, x, y);
            y += img.height + cfg.gap;
        }
        pages.push(canvas);
        start = end;
    }

    pages
}

#[cfg(test)]
fn compose_horizontal(images: &[CapturedImage], cfg: &ComposeConfig) -> Vec<CapturedImage> {
    let mut pages = Vec::new();
    let mut start = 0;

    while start < images.len() {
        let mut end = start;
        let mut total_w = cfg.padding * 2;
        let mut max_h = 0u32;

        while end < images.len() {
            let img = &images[end];
            let next_w = total_w + img.width + if end > start { cfg.gap } else { 0 };
            let next_h = max_h.max(img.height);
            let canvas_h = next_h + cfg.padding * 2;

            let fits = next_w <= cfg.max_width
                && canvas_h <= cfg.max_height
                && (next_w as u64) * (canvas_h as u64) <= cfg.max_pixels;

            if end > start && !fits {
                break;
            }
            total_w = next_w;
            max_h = next_h;
            end += 1;
        }

        let canvas_h = max_h + cfg.padding * 2;
        let mut canvas = new_canvas(total_w, canvas_h, cfg.background_bgra);
        let mut x = cfg.padding;
        for img in &images[start..end] {
            let y = (canvas_h - img.height) / 2;
            blit_image(&mut canvas, img, x, y);
            x += img.width + cfg.gap;
        }
        pages.push(canvas);
        start = end;
    }

    pages
}

#[cfg_attr(not(test), allow(dead_code))]
struct GridMetrics {
    cols: usize,
    col_widths: Vec<u32>,
    row_heights: Vec<u32>,
    canvas_w: u32,
    canvas_h: u32,
    score: f64,
}

fn evaluate_grid(slice: &[CapturedImage], cols: usize, cfg: &ComposeConfig) -> Option<GridMetrics> {
    let n = slice.len();
    let rows = n.div_ceil(cols);
    let mut col_widths = vec![0u32; cols];
    let mut row_heights = vec![0u32; rows];
    let mut img_area = 0u64;

    for (idx, img) in slice.iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        col_widths[c] = col_widths[c].max(img.width);
        row_heights[r] = row_heights[r].max(img.height);
        img_area += (img.width as u64) * (img.height as u64);
    }

    let canvas_w = cfg.padding * 2 + col_widths.iter().sum::<u32>() + cfg.gap * (cols as u32 - 1);
    let canvas_h = cfg.padding * 2 + row_heights.iter().sum::<u32>() + cfg.gap * (rows as u32 - 1);

    let total_area = (canvas_w as u64) * (canvas_h as u64);
    if canvas_w > cfg.max_width || canvas_h > cfg.max_height || total_area > cfg.max_pixels {
        return None;
    }

    let waste = total_area.saturating_sub(img_area) as f64;
    let aspect = canvas_w as f64 / canvas_h.max(1) as f64;
    let target_aspect = 16.0 / 9.0;
    let aspect_penalty = (aspect - target_aspect).abs() * 0.20 * (total_area as f64);

    Some(GridMetrics {
        cols,
        col_widths,
        row_heights,
        canvas_w,
        canvas_h,
        score: waste + aspect_penalty,
    })
}

#[cfg(test)]
fn best_grid_for_slice(slice: &[CapturedImage], cfg: &ComposeConfig) -> Option<GridMetrics> {
    let mut best: Option<GridMetrics> = None;
    for cols in 1..=slice.len() {
        if let Some(m) = evaluate_grid(slice, cols, cfg) {
            if best.as_ref().is_none_or(|b| m.score < b.score) {
                best = Some(m);
            }
        }
    }
    best
}

#[cfg(test)]
fn compose_smart_grid(images: &[CapturedImage], cfg: &ComposeConfig) -> Vec<CapturedImage> {
    let mut pages = Vec::new();
    let mut start = 0;

    while start < images.len() {
        // Find largest prefix `start..end` that fits on a single page.
        let mut best_end = start + 1;
        let mut best_metrics = best_grid_for_slice(&images[start..best_end], cfg);

        for end in (start + 2)..=images.len() {
            if let Some(m) = best_grid_for_slice(&images[start..end], cfg) {
                best_end = end;
                best_metrics = Some(m);
            } else {
                break;
            }
        }

        if let Some(m) = best_metrics {
            let mut canvas = new_canvas(m.canvas_w, m.canvas_h, cfg.background_bgra);
            let mut row_y = vec![0u32; m.row_heights.len()];
            let mut cur_y = cfg.padding;
            for (r, &rh) in m.row_heights.iter().enumerate() {
                row_y[r] = cur_y;
                cur_y += rh + cfg.gap;
            }

            let mut col_x = vec![0u32; m.col_widths.len()];
            let mut cur_x = cfg.padding;
            for (c, &cw) in m.col_widths.iter().enumerate() {
                col_x[c] = cur_x;
                cur_x += cw + cfg.gap;
            }

            for (idx, img) in images[start..best_end].iter().enumerate() {
                let r = idx / m.cols;
                let c = idx % m.cols;
                let x = col_x[c] + (m.col_widths[c] - img.width) / 2;
                let y = row_y[r] + (m.row_heights[r] - img.height) / 2;
                blit_image(&mut canvas, img, x, y);
            }
            pages.push(canvas);
        } else {
            // Fallback single item if limits are tight
            let img = &images[start];
            let cw = img.width + cfg.padding * 2;
            let ch = img.height + cfg.padding * 2;
            let mut canvas = new_canvas(cw, ch, cfg.background_bgra);
            blit_image(&mut canvas, img, cfg.padding, cfg.padding);
            pages.push(canvas);
        }

        start = best_end;
    }

    pages
}

fn new_canvas(width: u32, height: u32, bg: [u8; 4]) -> CapturedImage {
    let mut bgra = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for _ in 0..(width as usize * height as usize) {
        bgra.extend_from_slice(&bg);
    }
    CapturedImage {
        width,
        height,
        bgra,
    }
}

fn blit_image(dst: &mut CapturedImage, src: &CapturedImage, dst_x: u32, dst_y: u32) {
    let dst_stride = (dst.width as usize) * 4;
    let src_stride = (src.width as usize) * 4;
    for row in 0..(src.height as usize) {
        let dy = dst_y as usize + row;
        if dy >= dst.height as usize {
            break;
        }
        let dst_start = dy * dst_stride + (dst_x as usize) * 4;
        let src_start = row * src_stride;
        let copy_len = src_stride.min(dst_stride.saturating_sub((dst_x as usize) * 4));
        dst.bgra[dst_start..dst_start + copy_len]
            .copy_from_slice(&src.bgra[src_start..src_start + copy_len]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_img(w: u32, h: u32, color: [u8; 4]) -> CapturedImage {
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            bgra.extend_from_slice(&color);
        }
        CapturedImage {
            width: w,
            height: h,
            bgra,
        }
    }

    #[test]
    fn vertical_and_horizontal_preserve_exact_dimensions_and_order() {
        let a = solid_img(100, 50, [10, 20, 30, 255]);
        let b = solid_img(80, 60, [40, 50, 60, 255]);
        let cfg = ComposeConfig {
            padding: 10,
            gap: 8,
            ..Default::default()
        };

        let v = compose_images(&[a.clone(), b.clone()], BatchLayout::Vertical, &cfg).unwrap();
        assert_eq!(v.pages.len(), 1);
        assert_eq!(v.pages[0].width, 100 + 20);
        assert_eq!(v.pages[0].height, 50 + 60 + 8 + 20);

        let h = compose_images(&[a, b], BatchLayout::Horizontal, &cfg).unwrap();
        assert_eq!(h.pages.len(), 1);
        assert_eq!(h.pages[0].width, 100 + 80 + 8 + 20);
        assert_eq!(h.pages[0].height, 60 + 20);
    }

    #[test]
    fn smart_grid_arranges_four_items_in_2x2() {
        let items: Vec<_> = (0..4)
            .map(|i| solid_img(200, 100, [i * 40, 100, 200, 255]))
            .collect();
        let cfg = ComposeConfig {
            padding: 10,
            gap: 10,
            ..Default::default()
        };
        let res = compose_images(&items, BatchLayout::SmartGrid, &cfg).unwrap();
        assert_eq!(res.pages.len(), 1);
        // 2x2 of 200x100 => width = 20 + 400 + 10 = 430, height = 20 + 200 + 10 = 230
        assert_eq!(res.pages[0].width, 430);
        assert_eq!(res.pages[0].height, 230);
    }

    #[test]
    fn splits_oversized_compositions_into_multiple_pages() {
        let items: Vec<_> = (0..3)
            .map(|i| solid_img(100, 100, [i * 50, 80, 120, 255]))
            .collect();
        let cfg = ComposeConfig {
            padding: 10,
            gap: 10,
            max_width: 250,
            max_height: 240, // Fits at most 2 vertical items (100+100+10+20 = 230), 3rd splits to page 2
            max_pixels: 1_000_000,
            ..Default::default()
        };
        let res = compose_images(&items, BatchLayout::Vertical, &cfg).unwrap();
        assert_eq!(res.pages.len(), 2);
        assert_eq!(res.pages[0].height, 230);
        assert_eq!(res.pages[1].height, 120);
    }

    #[test]
    fn downscales_single_oversized_image_with_fast_image_resize() {
        let big = solid_img(400, 200, [10, 120, 240, 255]);
        let cfg = ComposeConfig {
            padding: 10,
            gap: 10,
            max_width: 220, // inner_max_w = 200
            max_height: 220,
            max_pixels: 1_000_000,
            ..Default::default()
        };
        let res = compose_images(&[big], BatchLayout::SmartGrid, &cfg).unwrap();
        assert_eq!(res.pages.len(), 1);
        assert!(res.pages[0].width <= 220);
        assert!(res.pages[0].height <= 220);
    }
}
#[cfg(test)]
mod bench;
pub mod worker;
