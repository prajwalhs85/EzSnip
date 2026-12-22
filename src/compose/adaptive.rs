use super::*;
use std::{collections::HashSet, hash::Hasher};

#[derive(Clone, Copy)]
struct Balanced {
    edge: u32,
    weight: u64,
    floor: usize,
}
impl Balanced {
    fn new(edge: u32) -> Self {
        Self {
            edge,
            weight: 2,
            floor: 83,
        }
    }
}
struct Profile {
    balanced: Option<Balanced>,
    cfg: ComposeConfig,
    min_text: u32,
    original: bool,
    provider: Option<u32>,
    limit: usize,
}
impl Profile {
    fn load(cfg: ComposeConfig) -> Self {
        let path = crate::settings::AppSettings::default_path().with_file_name("composition.ini");
        let file = std::fs::read_to_string(path).unwrap_or_default();
        Self::parse(cfg, &file)
    }
    fn parse(mut cfg: ComposeConfig, file: &str) -> Self {
        let get = |name: &str| {
            file.lines()
                .filter_map(|l| l.split_once('='))
                .find(|(k, _)| k.trim() == name)
                .map(|(_, v)| v.trim())
        };
        let mode = get("profile").unwrap_or("balanced");
        let (edge, px, text) = match mode {
            "compact" => (2048, 4_000_000, 18),
            "original" => (8192, 32_000_000, 0),
            _ => (4096, 12_000_000, 16),
        };
        let value = |key, default: u32, lo, hi| {
            get(key)
                .and_then(|s| s.parse().ok())
                .unwrap_or(default)
                .clamp(lo, hi)
        };
        cfg.gap = 6;
        cfg.max_width = value("width", edge, 512, 8192);
        cfg.max_height = value("height", edge, 512, 8192);
        cfg.max_pixels = value("pixels", px, 262144, 32_000_000) as u64;
        Self {
            cfg,
            min_text: value("min_text", text, 14, 64),
            original: mode == "original",
            balanced: (!matches!(mode, "ai_readability" | "compact" | "original"))
                .then(|| Balanced::new(value("provider_edge", 2048, 512, 4096))),
            provider: (mode == "ai_readability").then(|| value("provider_edge", 2048, 512, 4096)),
            limit: value("max_png_bytes", 19_000_000, 100_000, 128_000_000) as usize,
        }
    }
}

// Only a unique, byte-identical suffix/prefix with substantial distinct context qualifies.
fn overlap(a: &CapturedImage, b: &CapturedImage) -> u32 {
    if a.width != b.width || a.height != b.height || a.height < 128 {
        return 0;
    }
    let stride = a.width as usize * 4;
    let hashes = |img: &CapturedImage| {
        img.bgra
            .chunks_exact(stride)
            .map(|row| {
                let mut h = std::hash::DefaultHasher::new();
                h.write(row);
                h.finish()
            })
            .collect::<Vec<_>>()
    };
    let x = hashes(a);
    let y = hashes(b);
    let n = x.len();
    let mut hits = (64..=n * 3 / 4).filter(|&k| x[n - k] == y[0] && x[n - k..] == y[..k]);
    let Some(k) = hits.next() else {
        return 0;
    };
    if hits.next().is_some()
        || y[..k].iter().collect::<HashSet<_>>().len() < k * 3 / 4
        || a.bgra[(n - k) * stride..] != b.bgra[..k * stride]
    {
        return 0;
    }
    let novel = y[k..].iter().copied().collect::<HashSet<_>>();
    let prev = x.iter().copied().collect::<HashSet<_>>();
    if novel.difference(&prev).count() < 32
        || x.iter().zip(&y).filter(|(l, r)| l == r).count() > n / 10
    {
        return 0;
    }
    k as u32
}

const LABEL: u32 = 16;
#[derive(Clone)]
struct Tile {
    id: usize,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    scale: f64,
}
struct Plan {
    w: u32,
    h: u32,
    xy: Vec<(u32, u32)>,
}
impl Plan {
    fn area(&self) -> u64 {
        self.w as u64 * self.h as u64
    }
}

fn pack(
    items: &[CapturedImage],
    layout: BatchLayout,
    c: &ComposeConfig,
    policy: Option<Balanced>,
) -> Option<Plan> {
    // Below the simulated edge, minimize empty pixels. Above it, penalize
    // long strips that would shrink the entire page at the receiving end.
    let cost = |p: &Plan| {
        p.area()
            + policy.map_or(0, |b| {
                b.weight
                    * (p.w.max(p.h) as u64)
                        .pow(2)
                        .saturating_sub((b.edge as u64).pow(2))
            })
    };
    let n = items.len();
    let mut best: Option<Plan> = None;
    let mut consider = |p: Plan| {
        if p.w <= c.max_width
            && p.h <= c.max_height
            && p.area() <= c.max_pixels
            && best.as_ref().is_none_or(|b| cost(&p) < cost(b))
        {
            best = Some(p);
        }
    };
    // All grid shapes include the original Smart Grid candidate and both strips.
    for cols in 1..=n {
        if layout == BatchLayout::Vertical && cols != 1
            || layout == BatchLayout::Horizontal && cols != n
        {
            continue;
        }
        if let Some(g) = evaluate_grid(items, cols, c) {
            let offset =
                |v: &[u32], i: usize| c.padding + v[..i].iter().sum::<u32>() + i as u32 * c.gap;
            consider(Plan {
                w: g.canvas_w,
                h: g.canvas_h,
                xy: (0..n)
                    .map(|i| {
                        (
                            offset(&g.col_widths, i % cols),
                            offset(&g.row_heights, i / cols),
                        )
                    })
                    .collect(),
            });
        }
    }
    if layout == BatchLayout::SmartGrid {
        // Bottom-left skyline search, trying several strip widths and sort orders.
        let max = c.max_width - 2 * c.padding;
        let min = items.iter().map(|i| i.width).max()?;
        if min > max {
            return None;
        }
        for by_height in [true, false] {
            let mut order = (0..n).collect::<Vec<_>>();
            order.sort_by_key(|&i| {
                std::cmp::Reverse(if by_height {
                    items[i].height
                } else {
                    items[i].width
                })
            });
            'width: for step in 0..=12 {
                let limit = min + (max - min) * step / 12;
                let mut placed: Vec<(u32, u32, u32, u32)> = vec![];
                let mut xy = vec![(0, 0); n];
                let (mut w, mut h) = (0, 0);
                for &i in &order {
                    let t = &items[i];
                    let Some((y, x)) = std::iter::once(0)
                        .chain(placed.iter().map(|p| p.2 + c.gap))
                        .filter(|x| x + t.width <= limit)
                        .map(|x| {
                            let y = placed
                                .iter()
                                .filter(|p| x < p.2 + c.gap && x + t.width + c.gap > p.0)
                                .map(|p| p.3 + c.gap)
                                .max()
                                .unwrap_or(0);
                            (y, x)
                        })
                        .min()
                    else {
                        continue 'width;
                    };
                    w = w.max(x + t.width);
                    h = h.max(y + t.height);
                    if h + 2 * c.padding > c.max_height {
                        continue 'width;
                    }
                    placed.push((x, y, x + t.width, y + t.height));
                    xy[i] = (x + c.padding, y + c.padding);
                }
                consider(Plan {
                    w: w + 2 * c.padding,
                    h: h + 2 * c.padding,
                    xy,
                });
            }
        }
    }
    best
}

fn label(dst: &mut CapturedImage, x: u32, y: u32, id: usize) {
    const DIGITS: [u16; 10] = [
        0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71111, 0o75757, 0o75717,
    ];
    for (i, d) in id.to_string().bytes().enumerate() {
        for row in 0..10 {
            for col in 0..6 {
                if DIGITS[(d - b'0') as usize] & (1 << (14 - row / 2 * 3 - col / 2)) != 0 {
                    let p = (((y + row + 2) * dst.width + x + i as u32 * 8 + col) * 4) as usize;
                    dst.bgra[p..p + 4].copy_from_slice(&[255; 4]);
                }
            }
        }
    }
}

pub fn compose_from_paths(
    paths: &[PathBuf],
    layout: BatchLayout,
    c: &ComposeConfig,
    epoch: Option<worker::Ticket>,
) -> Result<CompositionResult, String> {
    run(paths, layout, Profile::load(c.clone()), epoch)
}

pub(crate) fn encode_scroll(img: &CapturedImage) -> Result<Vec<u8>, String> {
    let limit = Profile::load(ComposeConfig::default()).limit;
    let png = encode(img, limit)?;
    if png.len() > limit {
        return Err(format!(
            "Scroll exceeds PNG limit ({limit} bytes). Capture a shorter section."
        ));
    }
    Ok(png)
}

fn encode(img: &CapturedImage, limit: usize) -> Result<Vec<u8>, String> {
    let rgba = img.to_rgba();
    let mut best = vec![];
    for level in [png::Compression::Default, png::Compression::Best] {
        let mut bytes = vec![];
        {
            let mut enc = png::Encoder::new(&mut bytes, img.width, img.height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(level);
            let mut writer = enc.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
            writer.finish().map_err(|e| e.to_string())?;
        }
        if best.is_empty() || bytes.len() < best.len() {
            best = bytes;
        }
        if best.len() <= limit {
            break;
        }
    }
    Ok(best)
}

fn bisect(t: &Tile) -> Result<[Tile; 2], String> {
    let (mut a, mut b) = (t.clone(), t.clone());
    let size = t.w.max(t.h);
    if size <= 96 {
        return Err("PNG limit too small for a readable tile".into());
    }
    let step = size / 2 - 24;
    if t.w >= t.h {
        a.w = step + 48;
        b.x += step;
        b.w -= step;
    } else {
        a.h = step + 48;
        b.y += step;
        b.h -= step;
    }
    Ok([a, b])
}

fn run(
    paths: &[PathBuf],
    layout: BatchLayout,
    profile: Profile,
    epoch: Option<worker::Ticket>,
) -> Result<CompositionResult, String> {
    let check = || {
        if epoch.as_ref().is_some_and(worker::Ticket::stale) {
            Err("Superseded composition")
        } else {
            Ok(())
        }
    };
    let c = &profile.cfg;
    if paths.is_empty() || paths.len() > 256 {
        return Err("Select 1–256 captures".into());
    }
    let mut transcript = String::new();
    let mut png = Vec::new();
    let mut tiles = Vec::new();
    let mut small = vec![];
    let mut previous = None;
    let mut pixels = 0u64;
    let max_w = c.max_width.min(profile.provider.unwrap_or(u32::MAX)) - 2 * c.padding;
    let max_h = c.max_height.min(profile.provider.unwrap_or(u32::MAX)) - 2 * c.padding - LABEL;
    for (id, path) in paths.iter().enumerate() {
        check()?;
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
        let info = decoder.read_header_info().map_err(|e| e.to_string())?;
        pixels += info.width as u64 * info.height as u64;
        if pixels > 80_000_000 || info.width.max(info.height) > 32768 {
            return Err("Composition memory limit reached. Select fewer captures.".into());
        }
        let img = CapturedImage::load_png(path)?;
        if profile.provider.is_some() || profile.balanced.is_some() {
            if let Some(reading) = ocr::reading(&img) {
                let text = reading.text;
                if !text.is_empty() {
                    transcript.push_str(&text);
                    transcript.push_str("\n\n");
                }
            }
        }
        check()?;
        let scroll = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("scroll_"));
        let skip = if scroll || profile.original || profile.provider.is_some() {
            0
        } else {
            previous.as_ref().map_or(0, |p| overlap(p, &img))
        };
        let scale = if scroll || profile.original || profile.provider.is_some() {
            1.
        } else {
            ocr::height(&img).map_or(1., |h| (profile.min_text as f64 / h as f64).clamp(0.85, 1.))
        };
        small.push(
            profile.balanced.is_some()
                && ocr::height(&img).is_some_and(|h| h <= profile.min_text + 3),
        );
        let fits = |w: u32, h: u32| {
            w <= max_w
                && h <= max_h
                && (w + 2 * c.padding) as u64 * (h + LABEL + 2 * c.padding) as u64 <= c.max_pixels
        };
        if fits(
            (img.width as f64 * scale).ceil() as u32,
            ((img.height - skip) as f64 * scale).ceil() as u32,
        ) {
            tiles.push(Tile {
                id,
                x: 0,
                y: skip,
                w: img.width,
                h: img.height - skip,
                scale,
            });
        } else {
            // Repeat a margin across cuts so a line at a boundary remains readable.
            let tw = max_w
                .min(img.width)
                .min((c.max_pixels as f64).sqrt() as u32 - 2 * c.padding);
            let th = max_h
                .min((c.max_pixels / (tw + 2 * c.padding) as u64) as u32 - LABEL - 2 * c.padding);
            let mut y = skip;
            loop {
                let mut x = 0;
                loop {
                    tiles.push(Tile {
                        id,
                        x,
                        y,
                        w: tw.min(img.width - x),
                        h: th.min(img.height - y),
                        scale: 1.,
                    });
                    if x + tw >= img.width {
                        break;
                    }
                    x += tw - 48;
                }
                if y + th >= img.height {
                    break;
                }
                y += th - 48;
            }
        }
        previous = Some(img);
    }
    drop(previous);
    let mut pages = vec![];
    let mut start = 0;
    let mut allocated = 0;
    let mut page_cap = 40;
    let mut cap = page_cap;
    while start < tiles.len() {
        check()?;
        if tiles.len() > 1024 {
            return Err("Too many page tiles".into());
        }
        let mut best = None;
        for shrink in [false, true] {
            let dims = tiles[start..]
                .iter()
                .take(cap)
                .map(|t| {
                    let scale = if shrink { t.scale } else { 1. };
                    CapturedImage {
                        width: ((t.w as f64 * scale).ceil() as u32).max(24),
                        height: (t.h as f64 * scale).ceil() as u32 + LABEL,
                        bgra: vec![],
                    }
                })
                .collect::<Vec<_>>();
            for end in (1..=dims.len()).rev() {
                if best
                    .as_ref()
                    .is_some_and(|(p, _): &(Plan, bool)| p.xy.len() >= end)
                {
                    break;
                }
                if let Some(p) = pack(&dims[..end], layout, c, profile.balanced) {
                    best = Some((p, shrink));
                    break;
                }
            }
            if best.as_ref().is_some_and(|(p, _)| p.xy.len() == dims.len())
                || dims
                    .iter()
                    .enumerate()
                    .all(|(i, _)| tiles[start + i].scale == 1.)
            {
                break;
            }
        }
        let (p, shrink) = best.ok_or("Cannot fit page")?;
        if allocated + p.area() > 100_000_000 {
            return Err("Output memory limit reached. Select fewer captures.".into());
        }
        let mut sources = vec![];
        let mut reliable = true;
        let ratio = profile
            .provider
            .map_or(1., |edge| (edge as f64 / p.w.max(p.h) as f64).min(1.));
        let signal = profile
            .balanced
            .filter(|b| p.xy.len() > 1 && p.w.max(p.h) as f64 > b.edge as f64 * 1.2);
        // Avoid rendering very dense candidates when most text would lose
        // over a third of its height. Balance the remaining pages by area.
        if let Some(b) = signal {
            let n = p.xy.len();
            if p.w.max(p.h) * 5 > b.edge * 8
                && tiles[start..start + n]
                    .iter()
                    .filter(|t| small[t.id])
                    .count()
                    * 2
                    >= n
            {
                let groups = p.area().div_ceil((b.edge as u64).pow(2)).max(2) as usize;
                cap = n.div_ceil(groups);
                // A single unusually large pair must not force every later page to be a singleton.
                page_cap = cap.max(2);
                continue;
            }
        }
        let mut dst = new_canvas(p.w, p.h, c.background_bgra);
        for (i, &(x, y)) in p.xy.iter().enumerate() {
            check()?;
            let t = &tiles[start + i];
            let img = CapturedImage::load_png(&paths[t.id])?;
            if t.x + t.w > img.width || t.y + t.h > img.height {
                return Err("Capture changed during composition".into());
            }
            let mut part = if t.x == 0 && t.y == 0 && t.w == img.width && t.h == img.height {
                img
            } else {
                let mut part = CapturedImage {
                    width: t.w,
                    height: t.h,
                    bgra: Vec::with_capacity((t.w * t.h * 4) as usize),
                };
                for r in t.y..t.y + t.h {
                    let off = ((r * img.width + t.x) * 4) as usize;
                    part.bgra
                        .extend_from_slice(&img.bgra[off..off + (t.w * 4) as usize]);
                }
                part
            };
            if signal.is_some() {
                if let Some(words) = ocr::cached(&part) {
                    sources.push(words);
                }
            }
            if shrink && t.scale < 1. {
                part = resize_lanczos3(
                    &part,
                    (t.w as f64 * t.scale).ceil() as u32,
                    (t.h as f64 * t.scale).ceil() as u32,
                )?;
            }
            if profile.provider.is_some() {
                if let Some(words) = ocr::cached(&part) {
                    let h = ocr::height(&part);
                    reliable &= h.is_some_and(|h| {
                        ratio >= 1. || h as f64 * ratio >= profile.min_text as f64
                    });
                    sources.push(words);
                } else {
                    reliable = false;
                }
            }
            label(&mut dst, x, y, t.id + 1);
            blit_image(&mut dst, &part, x, y + LABEL);
        }
        check()?;
        let n = p.xy.len();
        if let Some(b) = signal {
            if sources.len() * 2 >= n
                && ocr::cached(ocr::simulate(&dst, b.edge)?.as_ref())
                    .is_some_and(|out| ocr::material_loss(&sources, &out, b.floor))
            {
                cap = n.div_ceil(2);
                continue;
            }
        }
        if let Some(edge) = profile.provider {
            let accepted = reliable
                && ocr::cached(ocr::simulate(&dst, edge)?.as_ref())
                    .is_some_and(|out| ocr::retained(&sources, &out));
            check()?;
            if !accepted {
                if n > 1 {
                    cap = n.div_ceil(2);
                    continue;
                }
                // The source itself is the final fallback. Avoid even a border-induced OCR change.
                let t = &tiles[start];
                let mut native = new_canvas(t.w, t.h, c.background_bgra);
                let (x, y) = p.xy[0];
                for (r, row) in native.bgra.chunks_exact_mut(t.w as usize * 4).enumerate() {
                    let off = (((y + LABEL + r as u32) * p.w + x) * 4) as usize;
                    row.copy_from_slice(&dst.bgra[off..off + (t.w * 4) as usize]);
                }
                dst = native;
            }
        }
        let encoded = encode(&dst, profile.limit)?;
        check()?;
        if encoded.len() > profile.limit {
            if n > 1 {
                cap = n.div_ceil(2);
            } else {
                let halves = bisect(&tiles[start])?;
                tiles.splice(start..=start, halves);
                cap = 1;
            }
            continue;
        }
        allocated += p.area();
        png.push(encoded);
        cap = if profile.provider.is_some() {
            (2 * n).min(40)
        } else {
            page_cap
        };
        start += n;
        pages.push(dst);
    }
    Ok(CompositionResult {
        png,
        transcript,
        pages,
        total_items: paths.len(),
    })
}
#[cfg(test)]
pub(super) fn benchmark(
    paths: &[PathBuf],
    cfg: ComposeConfig,
    mode: &str,
) -> Result<CompositionResult, String> {
    let mut profile = Profile::parse(cfg, "");
    match mode {
        "phase33" => profile.balanced = None,
        "phase34" => profile = Profile::parse(profile.cfg, "profile=ai_readability"),
        "balanced" => {}
        _ => panic!("Unknown comparison profile"),
    }
    run(paths, BatchLayout::SmartGrid, profile, None)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn rows(start: u32) -> CapturedImage {
        CapturedImage {
            width: 32,
            height: 200,
            bgra: (start..start + 200)
                .flat_map(|r| r.to_le_bytes().repeat(32))
                .collect(),
        }
    }
    #[test]
    fn scroll_requires_unique_exact_bytes_and_new_content() {
        let a = rows(0);
        let mut b = rows(80);
        assert_eq!(overlap(&a, &b), 120);
        b.bgra[103] ^= 1;
        assert_eq!(overlap(&a, &b), 0);
        assert_eq!(overlap(&a, &a), 0);
        assert_eq!(overlap(&a, &rows(1)), 0);
        let blank = CapturedImage {
            width: 32,
            height: 200,
            bgra: vec![0; 32 * 200 * 4],
        };
        assert_eq!(overlap(&blank, &blank), 0);
    }
    #[test]
    fn auto_dominates_grid_and_strips_without_collisions() {
        let dims =
            [(600, 120), (240, 500), (210, 320), (145, 280), (300, 200)].map(|(width, height)| {
                CapturedImage {
                    width,
                    height,
                    bgra: vec![],
                }
            });
        let cfg = ComposeConfig::default();
        let p = pack(&dims, BatchLayout::SmartGrid, &cfg, None).unwrap();
        for cols in 1..=dims.len() {
            let g = evaluate_grid(&dims, cols, &cfg).unwrap();
            assert!(p.area() <= g.canvas_w as u64 * g.canvas_h as u64);
        }
        for (i, &(x, y)) in p.xy.iter().enumerate() {
            assert!(x + dims[i].width <= p.w && y + dims[i].height <= p.h);
            for (j, &(u, v)) in p.xy[..i].iter().enumerate() {
                assert!(
                    x + dims[i].width <= u
                        || u + dims[j].width <= x
                        || y + dims[i].height <= v
                        || v + dims[j].height <= y
                );
            }
        }
    }
    #[test]
    fn implicit_profile_migrates_but_explicit_choices_and_limits_survive() {
        let parse = |file| Profile::parse(ComposeConfig::default(), file);
        for file in ["", "width=2400", "profile=balanced"] {
            assert!(parse(file).balanced.is_some());
        }
        let strict = parse("profile=ai_readability\nprovider_edge=1800\nmax_png_bytes=12000000");
        assert_eq!(strict.provider, Some(1800));
        assert!(strict.balanced.is_none());
        assert_eq!(strict.limit, 12_000_000);
        assert_eq!(parse("").limit, 19_000_000);
        assert!(parse("profile=original").original);
        assert_eq!(parse("profile=compact").cfg.max_width, 2048);
    }

    #[test]
    fn balanced_keeps_six_and_ten_text_free_captures_together() {
        let path = std::env::temp_dir().join(format!("ezsnip-sparse-{}.png", std::process::id()));
        CapturedImage {
            width: 420,
            height: 270,
            bgra: vec![255; 420 * 270 * 4],
        }
        .save_png(&path)
        .unwrap();
        for n in [6, 10] {
            let r = run(
                &vec![path.clone(); n],
                BatchLayout::SmartGrid,
                Profile::parse(ComposeConfig::default(), ""),
                None,
            )
            .unwrap();
            assert_eq!(r.total_items, n);
            assert_eq!(r.pages.len(), 1);
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn png_limit_splits_noise_and_preserves_encoded_pixels() {
        let path = std::env::temp_dir().join(format!("ezsnip-noise-{}.png", std::process::id()));
        let mut seed = 37u32;
        let img = CapturedImage {
            width: 320,
            height: 240,
            bgra: (0..320 * 240 * 4)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed >> 24) as u8
                })
                .collect(),
        };
        img.save_png(&path).unwrap();
        let profile = Profile {
            cfg: ComposeConfig::default(),
            original: true,
            min_text: 16,
            provider: None,
            balanced: None,
            limit: 100_000,
        };
        let result = run(
            std::slice::from_ref(&path),
            BatchLayout::SmartGrid,
            profile,
            None,
        )
        .unwrap();
        assert!(result.pages.len() > 1);
        assert_eq!(result.pages.len(), result.png.len());
        for (page, png) in result.pages.iter().zip(&result.png) {
            assert!(png.len() <= 100_000);
            let mut reader = png::Decoder::new(png.as_slice()).read_info().unwrap();
            let mut rgba = vec![0; reader.output_buffer_size()];
            reader.next_frame(&mut rgba).unwrap();
            assert_eq!(page.to_rgba(), rgba);
        }
        assert_eq!(img.bgra, CapturedImage::load_png(&path).unwrap().bgra);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn native_tiles_preserve_pixels_and_cancel_stale_work() {
        let path = std::env::temp_dir().join(format!(
            "ezsnip-tile-{}-{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let img = CapturedImage {
            width: 460,
            height: 800,
            bgra: vec![145; 460 * 800 * 4],
        };
        img.save_png(&path).unwrap();
        let paths = std::slice::from_ref(&path);
        let profile = || Profile {
            cfg: ComposeConfig {
                max_width: 512,
                max_height: 512,
                max_pixels: 512 * 512,
                ..Default::default()
            },
            original: true,
            provider: None,
            balanced: None,
            limit: 19_000_000,
            min_text: 16,
        };
        assert!(run(
            paths,
            BatchLayout::SmartGrid,
            profile(),
            Some(worker::Ticket::Batch(usize::MAX))
        )
        .is_err());
        let out = run(paths, BatchLayout::SmartGrid, profile(), None).unwrap();
        assert_eq!(out.pages.len(), 2);
        assert_eq!(out.pages[0].height, 512);
        for p in out.pages {
            assert_eq!(p.width, 492);
            for row in 32..p.height - 16 {
                let start = ((row * p.width + 16) * 4) as usize;
                assert!(p.bgra[start..start + 460 * 4].iter().all(|v| *v == 145));
            }
        }
        assert_eq!(CapturedImage::load_png(&path).unwrap().bgra, img.bgra);
        std::fs::remove_file(path).unwrap();
    }
}
