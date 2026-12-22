//! A first movement may propose edge strips. Only two independently validated
//! movements with the same geometry can commit them. No interior holes.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Edges {
    top: usize,
    bottom: usize,
    left: usize,
    right: usize,
}
pub(super) struct Pending {
    pub image: CapturedImage,
    pub edges: Edges,
    pub delta: usize,
    pub cut: usize,
}

type Pixel = [u8; 4];

fn contrast(a: Pixel, b: Pixel) -> bool {
    a.iter().zip(b).any(|(&x, y)| x.abs_diff(y) > 40)
}

// A translucent edge changes with the background. Require stationary sharp
// features in addition to a spatially bounded block of shifted disagreement.
fn band(a: &[Pixel], b: &[Pixel], w: usize, d: usize, bottom: bool) -> usize {
    let h = a.len() / w;
    let mut extent = 0;
    // A step smaller than a bar compares part of the bar with itself.
    // Require a full displacement's worth of disagreement at its inner edge.
    let mut run = 0;
    let mut ink = 0;
    let mut textured = 0;
    for i in 0..(h / 5).min(h - d) {
        let y = if bottom { h - 1 - i } else { i };
        let other = if bottom { y - d } else { y + d };
        let (fixed, shifted) = if bottom { (a, b) } else { (b, a) };
        let mismatch = (w / 4..3 * w / 4)
            .filter(|&x| fixed[y * w + x] != shifted[other * w + x])
            .count();
        run = if mismatch * 10 >= w * 3 { run + 1 } else { 0 };
        if run >= d.min(i + 1) {
            extent = i + 1;
        }
    }
    for i in 0..extent {
        let y = if bottom { h - 1 - i } else { i };
        let mut hits = 0;
        // Text can be left or right aligned. Require ink beyond the outer
        // quarter so a short fixed bar cannot justify a much larger mask.
        if i < extent / 4 {
            continue;
        }
        for x in 1..w {
            let j = y * w + x;
            if a[j] == b[j] && contrast(a[j], a[j - 1]) && contrast(b[j], b[j - 1]) {
                hits += 1;
            }
        }
        ink += hits;
        textured += usize::from(hits > 0);
    }
    if extent >= 8 && extent < h / 5 && ink >= 12 && textured >= 4 {
        extent
    } else {
        0
    }
}

// Only border-connected, stationary columns with a distinct inner divider.
// A moving secondary pane or a featureless page margin is not a sidebar.
fn rail(a: &[Pixel], b: &[Pixel], w: usize, right: bool) -> usize {
    let h = a.len() / w;
    let rows = h / 5..h - h / 5;
    let n = rows.len();
    let mut boundary = 0;
    for i in 0..w / 5 {
        let x = if right { w - 1 - i } else { i };
        let inside = if right { x - 1 } else { x + 1 };
        let mut changed = 0;
        let mut divider = 0;
        for y in rows.clone() {
            let j = y * w + x;
            changed += usize::from(a[j] != b[j]);
            divider += usize::from(a[j] != a[y * w + inside] && b[j] != b[y * w + inside]);
        }
        if changed * 100 > n * 7 {
            break;
        }
        if i >= 7 && divider * 10 >= n * 8 {
            boundary = i + 1
        }
    }
    boundary
}

// Check the entire strip, including the ends outside the divider probe.
// Permit two small change bands only when a solid thumb leaves one and
// arrives in the other. Sparse scrolling text must not become padding.
fn fixed_strip(
    a: &CapturedImage,
    b: &CapturedImage,
    x: usize,
    width: usize,
    rows: std::ops::Range<usize>,
) -> bool {
    if width == 0 {
        return true;
    }
    let w = a.width as usize;
    let a = a.bgra.as_chunks::<4>().0;
    let b = b.bgra.as_chunks::<4>().0;
    let limit = rows.len() * width * 7 / 100;
    let mut runs = 0;
    let mut changed = 0;
    let mut active = false;
    let mut thumb = [None; 2];
    for y in rows {
        let start = y * w + x;
        let mut count = 0;
        for j in start..start + width {
            count += usize::from(a[j] != b[j]);
        }
        if count > 0 {
            runs += usize::from(!active);
            changed += count;
            if runs > 2 || changed > limit {
                return false;
            }
            let src = if runs == 1 { a } else { b };
            let color = src[start + width / 2];
            if count * 2 >= width
                && src[start..start + width]
                    .iter()
                    .filter(|&&p| p == color)
                    .count()
                    * 2
                    >= width
            {
                thumb[runs - 1] = Some(color);
            }
        }
        active = count > 0;
    }
    runs == 0 || (runs == 2 && thumb[0].is_some() && thumb[0] == thumb[1])
}

impl Edges {
    pub fn sides(self) -> bool {
        self.left + self.right > 0
    }
    pub fn detect(a: &CapturedImage, b: &CapturedImage, d: usize) -> Self {
        let w = a.width as usize;
        let a = a.bgra.as_chunks::<4>().0;
        let b = b.bgra.as_chunks::<4>().0;
        Self {
            top: band(a, b, w, d, false),
            bottom: band(a, b, w, d, true),
            left: rail(a, b, w, false),
            right: rail(a, b, w, true),
        }
    }
    pub fn validate(
        self,
        a: &CapturedImage,
        b: &CapturedImage,
        d: usize,
        cancel: &AtomicBool,
        diag: &mut Diagnostics,
    ) -> Result<usize, Error> {
        let width = a.width as usize - self.left - self.right;
        let height = a.height as usize - self.top - self.bottom;
        if width < 32
            || d >= height
            || width * 2 < a.width as usize
            || height * 2 < a.height as usize
        {
            return Err(Error::Uncertain);
        }
        let rows = self.top..self.top + height;
        if !fixed_strip(a, b, 0, self.left, rows.clone())
            || !fixed_strip(a, b, a.width as usize - self.right, self.right, rows)
        {
            return Err(Error::Uncertain);
        }
        let crop = |img: &CapturedImage| -> Result<CapturedImage, Error> {
            let mut data = Vec::new();
            data.try_reserve_exact(width * height * 4)
                .map_err(|_| Error::Limit)?;
            for y in self.top..self.top + height {
                if y % 32 == 0 {
                    check(cancel)?;
                }
                let start = (y * img.width as usize + self.left) * 4;
                data.extend_from_slice(&img.bgra[start..start + width * 4]);
            }
            Ok(CapturedImage {
                width: width as u32,
                height: height as u32,
                bgra: data,
            })
        };
        let x = crop(a)?;
        let y = crop(b)?;
        let (offset, body) = estimate_with_diag(&x, &y, 4, cancel);
        if offset? != d {
            return Err(Error::Uncertain);
        }
        *diag = body;
        seam_with_diag(&x, &y, d, cancel, diag).map(|cut| cut + self.top)
    }

    // A fixed rail appears once, in its original position. Extend its gutter
    // with a flat edge colour, never repeat text or stretch the source.
    pub fn write(self, out: &mut [u8], image: &CapturedImage, offset: usize, cut: usize) {
        let w = image.width as usize;
        let h = image.height as usize;
        if !self.sides() {
            out[(offset + cut) * w * 4..(offset + h) * w * 4]
                .copy_from_slice(&image.bgra[cut * w * 4..]);
            return;
        }
        let data = out.as_chunks_mut::<4>().0;
        let src = image.bgra.as_chunks::<4>().0;
        let left_pad = data[self.top * w];
        let right_pad = data[self.top * w + w - 1];
        for y in cut..h {
            let dst = &mut data[(offset + y) * w..(offset + y + 1) * w];
            let row = &src[y * w..(y + 1) * w];
            if y >= h - self.bottom {
                dst.copy_from_slice(row);
            } else {
                dst[self.left..w - self.right].copy_from_slice(&row[self.left..w - self.right]);
                if offset + y >= h - self.bottom {
                    dst[..self.left].fill(left_pad);
                    dst[w - self.right..].fill(right_pad);
                }
            }
        }
    }
}
