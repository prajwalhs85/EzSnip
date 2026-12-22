//! Offline, downward-only vertical stitching. No desktop capture is invoked.
#[allow(dead_code)]
#[path = "../src/capture.rs"]
mod capture;
mod stationary;
pub use capture::CapturedImage;
use stationary::{Edges, Pending};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidFrame,
    Limit,
    Cancelled,
    Uncertain,
    Reverse,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Duplicate,
    Scrolled(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RejectReason {
    #[default]
    None,
    InvalidFrame,
    Limit,
    Cancelled,
    RenderingChange,
    Reverse,
    InsufficientOverlap,
    ExcessiveScroll,
    LowConfidence,
    ConfirmEdges,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    pub diff_rows: u32,
    pub total_rows: u32,
    pub stationary_votes: u32,
    pub best_displacement: i32,
    pub best_votes: u32,
    pub total_votes: u32,
    pub confidence_pct: u8,
    pub overlap_rows: u32,
    pub seam_error_pct: u8,
    pub reason: RejectReason,
}

fn check(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

// A repeated row cannot establish a displacement. HashMap also compares
// the bytes on hash collisions. Positive offsets correspond to downward scroll.
fn anchors<'a>(
    img: &'a CapturedImage,
    band: usize,
    bands: usize,
    cancel: &AtomicBool,
) -> Result<HashMap<&'a [u8], Option<usize>>, Error> {
    let w = img.width as usize;
    let mut map = HashMap::with_capacity(img.height as usize);
    for (y, row) in img.bgra.chunks_exact(w * 4).enumerate() {
        if y % 32 == 0 {
            check(cancel)?;
        }
        let key = &row[4 * (w * band / bands)..4 * (w * (band + 1) / bands)];
        map.entry(key)
            .and_modify(|value| *value = None)
            .or_insert(Some(y));
    }
    Ok(map)
}

fn count_diff_rows(a: &CapturedImage, b: &CapturedImage) -> u32 {
    let stride = a.width as usize * 4;
    a.bgra
        .chunks_exact(stride)
        .zip(b.bgra.chunks_exact(stride))
        .filter(|(ra, rb)| ra != rb)
        .count() as u32
}

fn estimate_with_diag(
    a: &CapturedImage,
    b: &CapturedImage,
    bands: usize,
    cancel: &AtomicBool,
) -> (Result<usize, Error>, Diagnostics) {
    let h = a.height as usize;
    let mut diag = Diagnostics {
        total_rows: a.height,
        ..Diagnostics::default()
    };
    let mut votes = vec![0usize; 2 * h];
    let mut stationary_votes = 0usize;
    for band in 0..bands {
        let old = match anchors(a, band, bands, cancel) {
            Ok(v) => v,
            Err(e) => {
                diag.reason = RejectReason::Cancelled;
                return (Err(e), diag);
            }
        };
        let new = match anchors(b, band, bands, cancel) {
            Ok(v) => v,
            Err(e) => {
                diag.reason = RejectReason::Cancelled;
                return (Err(e), diag);
            }
        };
        for (key, y) in new {
            if let (Some(Some(x)), Some(y)) = (old.get(key), y) {
                if *x == y {
                    stationary_votes += 1;
                } else {
                    votes[h + *x - y] += 1;
                }
            }
        }
    }
    let (idx, &score) = votes.iter().enumerate().max_by_key(|(_, v)| *v).unwrap();
    let sum_nonzero: usize = votes.iter().sum();
    let total_votes = stationary_votes + sum_nonzero;
    diag.stationary_votes = stationary_votes as u32;
    diag.total_votes = total_votes as u32;

    if score >= 12 && score * 4 >= sum_nonzero * 3 {
        let d = idx as i32 - h as i32;
        diag.best_displacement = d;
        diag.best_votes = score as u32;
        diag.confidence_pct = ((score * 100) / sum_nonzero.max(1)).min(100) as u8;
        if idx < h {
            diag.reason = RejectReason::Reverse;
            return (Err(Error::Reverse), diag);
        }
        return (Ok(idx - h), diag);
    }

    diag.diff_rows = count_diff_rows(a, b);
    if stationary_votes >= 12 && stationary_votes * 4 >= total_votes.max(1) * 3 {
        diag.best_displacement = 0;
        diag.best_votes = stationary_votes as u32;
        diag.confidence_pct = ((stationary_votes * 100) / total_votes.max(1)).min(100) as u8;
        diag.reason = RejectReason::RenderingChange;
        return (Err(Error::Uncertain), diag);
    }

    diag.best_displacement = if total_votes == 0 {
        0
    } else {
        idx as i32 - h as i32
    };
    diag.best_votes = score as u32;
    diag.confidence_pct = ((score * 100) / total_votes.max(1)).min(100) as u8;
    if diag.diff_rows * 4 <= a.height && score < 12 {
        diag.best_displacement = 0;
        diag.reason = RejectReason::RenderingChange;
    } else if stationary_votes == 0 && sum_nonzero < 12 && diag.diff_rows == a.height {
        diag.reason = RejectReason::ExcessiveScroll;
    } else {
        diag.reason = RejectReason::LowConfidence;
    }
    (Err(Error::Uncertain), diag)
}

#[cfg(test)]
fn estimate(
    a: &CapturedImage,
    b: &CapturedImage,
    bands: usize,
    cancel: &AtomicBool,
) -> Result<usize, Error> {
    estimate_with_diag(a, b, bands, cancel).0
}

// Find the least changed seam inside the moving content. Replacing the
// entire tail at this seam preserves one header and the latest footer.
fn seam_with_diag(
    a: &CapturedImage,
    b: &CapturedImage,
    d: usize,
    cancel: &AtomicBool,
    diag: &mut Diagnostics,
) -> Result<usize, Error> {
    let stride = a.width as usize * 4;
    let h = a.height as usize;
    let row = |i: usize| i * stride..(i + 1) * stride;
    let mut top = 0;
    while top < h && a.bgra[row(top)] == b.bgra[row(top)] {
        if let Err(e) = check(cancel) {
            diag.reason = RejectReason::Cancelled;
            return Err(e);
        }
        top += 1;
    }
    let mut end = h;
    while end > top && a.bgra[row(end - 1)] == b.bgra[row(end - 1)] {
        if let Err(e) = check(cancel) {
            diag.reason = RejectReason::Cancelled;
            return Err(e);
        }
        end -= 1;
    }
    diag.diff_rows = (end - top) as u32;
    let stop = end.saturating_sub(d);
    diag.overlap_rows = stop.saturating_sub(top) as u32;
    if stop < top + 64 || (stop - top) * 5 < end - top {
        diag.reason = if d * 2 >= (end - top).max(1) {
            RejectReason::ExcessiveScroll
        } else {
            RejectReason::InsufficientOverlap
        };
        return Err(Error::Uncertain);
    }
    let mid = (top + stop) / 2;
    let mut cut = None;
    let mut errors = 0;
    let mut detail = [0; 3];
    for y in top..stop {
        if y % 16 == 0 {
            if let Err(e) = check(cancel) {
                diag.reason = RejectReason::Cancelled;
                return Err(e);
            }
        }
        let x = &a.bgra[row(y + d)];
        let z = &b.bgra[row(y)];
        let diff = if x == z {
            0
        } else {
            x.as_chunks::<4>()
                .0
                .iter()
                .zip(z.as_chunks::<4>().0)
                .filter(|(i, j)| i != j)
                .count()
        };
        errors += diff;
        // A moving cursor or badge can have many unique rows, but it
        // cannot demonstrate scrolling across the viewport.
        let stationary = &a.bgra[row(y)];
        let spans = (0..4)
            .filter(|&band| {
                let range =
                    4 * (band * a.width as usize / 4)..4 * ((band + 1) * a.width as usize / 4);
                x[range.clone()] != stationary[range.clone()] && x[range.clone()] == z[range]
            })
            .take(2)
            .count();
        if diff * 10 <= a.width as usize && spans >= 2 {
            detail[(y - top) * 3 / (stop - top)] += 1;
        }
        if diff * 100 <= a.width as usize && y.abs_diff(mid) < (stop - top) / 3 {
            cut = Some(cut.map_or((diff, y.abs_diff(mid), y), |v| {
                std::cmp::min(v, (diff, y.abs_diff(mid), y))
            }));
        }
    }
    let total_overlap_px = ((stop - top) * a.width as usize).max(1);
    diag.seam_error_pct = ((errors * 100) / total_overlap_px).min(100) as u8;
    let detail_ok =
        detail.iter().filter(|&&n| n >= 4).count() >= 2 || detail.iter().sum::<usize>() >= 12;
    if errors * 100 > (stop - top) * a.width as usize * 3 || !detail_ok {
        diag.reason = RejectReason::LowConfidence;
        return Err(Error::Uncertain);
    }
    match cut {
        Some((_, _, y)) => Ok(y),
        None => {
            diag.reason = RejectReason::LowConfidence;
            Err(Error::Uncertain)
        }
    }
}

#[cfg(test)]
fn seam(
    a: &CapturedImage,
    b: &CapturedImage,
    d: usize,
    cancel: &AtomicBool,
) -> Result<usize, Error> {
    let mut diag = Diagnostics::default();
    seam_with_diag(a, b, d, cancel, &mut diag)
}

/// Limits include the initial frame and all accepted vertical motion.
/// The output byte budget excludes the caller's input and the previous frame.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_height: u32,
    pub max_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_height: 65_536,
            max_bytes: 256 * 1024 * 1024,
        }
    }
}

fn validate(frame: &CapturedImage) -> Result<(), Error> {
    if frame.width < 32 || frame.height < 64 {
        return Err(Error::InvalidFrame);
    }
    let pixels = u64::from(frame.width) * u64::from(frame.height);
    if pixels > 16_777_216 || frame.width > 16384 || frame.height > 8192 {
        return Err(Error::Limit);
    }
    if pixels * 4 != frame.bgra.len() as u64 {
        return Err(Error::InvalidFrame);
    }
    Ok(())
}

/// Feed frames from one fixed viewport, in order. On rejection retain the
/// last good state and retry from that viewport with a smaller scroll.
pub struct Stitcher {
    last: CapturedImage,
    output: CapturedImage,
    limits: Limits,
    last_diag: Diagnostics,
    pending: Option<Pending>,
    fixed: Option<Edges>,
}

impl Stitcher {
    pub fn new(first: CapturedImage, limits: Limits, cancel: &AtomicBool) -> Result<Self, Error> {
        check(cancel)?;
        validate(&first)?;
        if first.height > limits.max_height || first.bgra.len() > limits.max_bytes {
            return Err(Error::Limit);
        }
        let mut bgra = Vec::new();
        bgra.try_reserve_exact(first.bgra.len())
            .map_err(|_| Error::Limit)?;
        for chunk in first.bgra.chunks(256 * 1024) {
            check(cancel)?;
            bgra.extend_from_slice(chunk);
        }
        let output = CapturedImage {
            width: first.width,
            height: first.height,
            bgra,
        };
        Ok(Self {
            last: first,
            pending: None,
            fixed: None,
            output,
            limits,
            last_diag: Diagnostics::default(),
        })
    }

    pub fn image(&self) -> &CapturedImage {
        &self.output
    }
    pub fn last_diagnostics(&self) -> Diagnostics {
        self.last_diag
    }
    pub fn finish(self) -> CapturedImage {
        self.output
    }

    pub fn awaiting_confirmation(&self) -> bool {
        self.pending.is_some()
    }

    pub fn push(&mut self, next: CapturedImage, cancel: &AtomicBool) -> Result<Step, Error> {
        self.process(next, cancel, true)
    }

    fn process(
        &mut self,
        next: CapturedImage,
        cancel: &AtomicBool,
        segment: bool,
    ) -> Result<Step, Error> {
        if check(cancel).is_err() {
            self.last_diag = Diagnostics {
                reason: RejectReason::Cancelled,
                ..Diagnostics::default()
            };
            return Err(Error::Cancelled);
        }
        if let Err(e) = validate(&next) {
            self.last_diag = Diagnostics {
                reason: match e {
                    Error::Limit => RejectReason::Limit,
                    _ => RejectReason::InvalidFrame,
                },
                ..Diagnostics::default()
            };
            return Err(e);
        }
        if (self.last.width, self.last.height) != (next.width, next.height) {
            self.last_diag = Diagnostics {
                reason: RejectReason::InvalidFrame,
                ..Diagnostics::default()
            };
            return Err(Error::InvalidFrame);
        }
        if next.bgra == self.last.bgra {
            self.pending = None;
            self.last_diag = Diagnostics {
                total_rows: next.height,
                stationary_votes: next.height,
                confidence_pct: 100,
                overlap_rows: next.height,
                reason: RejectReason::None,
                ..Diagnostics::default()
            };
            return Ok(Step::Duplicate);
        }
        let previous = self.pending.as_ref().map_or(&self.last, |p| &p.image);
        if self.pending.is_some() && previous.bgra == next.bgra {
            self.last_diag.reason = RejectReason::LowConfidence;
            return Err(Error::Uncertain);
        }
        let (est_res, mut diag) = estimate_with_diag(previous, &next, 4, cancel);
        let d = match est_res {
            Ok(d) => d,
            Err(e) => {
                if self.pending.is_some() && diag.reason == RejectReason::RenderingChange {
                    diag.reason = RejectReason::LowConfidence;
                }
                self.last_diag = diag;
                return Err(e);
            }
        };
        let original = seam_with_diag(previous, &next, d, cancel, &mut diag);
        check(cancel)?;
        let detected = if segment {
            Edges::detect(previous, &next, d)
        } else {
            Edges::default()
        };
        let expected = self
            .fixed
            .or_else(|| self.pending.as_ref().map(|p| p.edges));
        let use_edges = expected.is_some()
            || detected.sides()
            || (original.is_err() && detected != Edges::default());
        let edges = if use_edges {
            detected
        } else {
            Edges::default()
        };
        let cut = if use_edges {
            if expected.is_some_and(|e| e != detected)
                || (expected.is_none() && self.output.height != self.last.height)
            {
                diag.reason = RejectReason::LowConfidence;
                self.last_diag = diag;
                return Err(Error::Uncertain);
            }
            match edges.validate(previous, &next, d, cancel, &mut diag) {
                Ok(c) => c,
                Err(e) => {
                    if diag.reason == RejectReason::None
                        || diag.reason == RejectReason::RenderingChange
                    {
                        diag.reason = RejectReason::LowConfidence;
                    }
                    self.last_diag = diag;
                    return Err(e);
                }
            }
        } else {
            match original {
                Ok(c) => c,
                Err(e) => {
                    self.last_diag = diag;
                    return Err(e);
                }
            }
        };
        let total = d + self.pending.as_ref().map_or(0, |p| p.delta);
        let height = match self.output.height.checked_add(total as u32) {
            Some(h) => h,
            None => {
                diag.reason = RejectReason::Limit;
                self.last_diag = diag;
                return Err(Error::Limit);
            }
        };
        let stride = next.width as usize * 4;
        let len = match stride.checked_mul(height as usize) {
            Some(l) => l,
            None => {
                diag.reason = RejectReason::Limit;
                self.last_diag = diag;
                return Err(Error::Limit);
            }
        };
        if height > self.limits.max_height || len > self.limits.max_bytes {
            diag.reason = RejectReason::Limit;
            self.last_diag = diag;
            return Err(Error::Limit);
        }
        if use_edges && expected.is_none() {
            check(cancel)?;
            self.pending = Some(Pending {
                image: next,
                edges,
                delta: d,
                cut,
            });
            diag.reason = RejectReason::ConfirmEdges;
            self.last_diag = diag;
            return Err(Error::Uncertain);
        }
        let data = &mut self.output.bgra;
        if len > data.capacity() {
            let goal = len.max(data.capacity().saturating_mul(2).min(self.limits.max_bytes));
            if data.try_reserve_exact(goal - data.len()).is_err() {
                diag.reason = RejectReason::Limit;
                self.last_diag = diag;
                return Err(Error::Limit);
            }
        }
        if check(cancel).is_err() {
            diag.reason = RejectReason::Cancelled;
            self.last_diag = diag;
            return Err(Error::Cancelled);
        }
        // Commit only after all fallible operations. Never scale, blend or re-encode.
        if use_edges {
            data.resize(len, 0);
            let offset = height as usize - next.height as usize;
            if let Some(p) = self.pending.take() {
                edges.write(data, &p.image, offset - d, p.cut);
            }
            edges.write(data, &next, offset, cut);
            self.fixed = Some(edges);
        } else {
            data.truncate(len - (next.height as usize - cut) * stride);
            data.extend_from_slice(&next.bgra[cut * stride..]);
        }
        self.output.height = height;
        self.last = next;
        diag.reason = RejectReason::None;
        self.last_diag = diag;
        Ok(Step::Scrolled(total as u32))
    }
}

#[cfg(test)]
mod bench;
#[cfg(test)]
mod rendered;
#[cfg(test)]
mod tests;
