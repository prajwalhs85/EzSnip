use std::env;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(status) = Command::new("rc.exe").arg("/?").output() {
        if status.status.success() || !status.stdout.is_empty() || !status.stderr.is_empty() {
            return Some(PathBuf::from("rc.exe"));
        }
    }

    let kits_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits_root) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|d| d.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for v in versions {
            let candidate = v.join("x64").join("rc.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

#[derive(Debug)]
enum Tok {
    Cmd(char),
    Num(f64),
}

fn tokenize_path(d: &str) -> Vec<Tok> {
    let mut toks = Vec::new();
    let bytes = d.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() || b == b',' {
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() {
            toks.push(Tok::Cmd(b as char));
            i += 1;
            continue;
        }
        let start = i;
        if b == b'-' || b == b'+' {
            i += 1;
        }
        let mut seen_dot = false;
        while i < bytes.len() {
            let c = bytes[i];
            if c.is_ascii_digit() {
                i += 1;
            } else if c == b'.' && !seen_dot {
                seen_dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if let Ok(n) = d[start..i].parse::<f64>() {
            toks.push(Tok::Num(n));
        } else {
            i += 1;
        }
    }
    toks
}

#[allow(clippy::too_many_arguments)]
fn sample_arc(
    x1: f64,
    y1: f64,
    rx_in: f64,
    ry_in: f64,
    phi_deg: f64,
    large_arc: bool,
    sweep: bool,
    x2: f64,
    y2: f64,
    out: &mut Vec<(f64, f64)>,
) {
    if (x1 - x2).abs() < 1e-6 && (y1 - y2).abs() < 1e-6 {
        return;
    }
    if rx_in.abs() < 1e-6 || ry_in.abs() < 1e-6 {
        out.push((x2, y2));
        return;
    }
    let phi = phi_deg * PI / 180.0;
    let cos_p = phi.cos();
    let sin_p = phi.sin();
    let dx2 = (x1 - x2) / 2.0;
    let dy2 = (y1 - y2) / 2.0;
    let x1p = cos_p * dx2 + sin_p * dy2;
    let y1p = -sin_p * dx2 + cos_p * dy2;

    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }

    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = (rx2 * y1p2 + ry2 * x1p2).max(1e-9);
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coef = sign * (num / den).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);

    let cx = cos_p * cxp - sin_p * cyp + (x1 + x2) / 2.0;
    let cy = sin_p * cxp + cos_p * cyp + (y1 + y2) / 2.0;

    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| -> f64 {
        let dot = ux * vx + uy * vy;
        let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt().max(1e-9);
        let a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            -a
        } else {
            a
        }
    };

    let vx1 = (x1p - cxp) / rx;
    let vy1 = (y1p - cyp) / ry;
    let vx2 = (-x1p - cxp) / rx;
    let vy2 = (-y1p - cyp) / ry;

    let theta1 = angle(1.0, 0.0, vx1, vy1);
    let mut dtheta = angle(vx1, vy1, vx2, vy2);
    if !sweep && dtheta > 0.0 {
        dtheta -= 2.0 * PI;
    } else if sweep && dtheta < 0.0 {
        dtheta += 2.0 * PI;
    }

    let steps = 8;
    for s in 1..=steps {
        let t = theta1 + dtheta * (s as f64 / steps as f64);
        let xp = rx * t.cos();
        let yp = ry * t.sin();
        let px = cos_p * xp - sin_p * yp + cx;
        let py = sin_p * xp + cos_p * yp + cy;
        out.push((px, py));
    }
}

fn parse_svg_polylines(svg: &str) -> Vec<Vec<(f64, f64)>> {
    let mut polylines = Vec::new();
    let mut rest = svg;
    while let Some(pos) = rest.find("d=\"") {
        rest = &rest[pos + 3..];
        let Some(end) = rest.find('"') else { break };
        let d = &rest[..end];
        rest = &rest[end + 1..];

        let toks = tokenize_path(d);
        let mut idx = 0;
        let mut cmd = 'M';
        let mut cx = 0.0;
        let mut cy = 0.0;
        let mut sx = 0.0;
        let mut sy = 0.0;
        let mut cur_poly: Vec<(f64, f64)> = Vec::new();

        let next_num = |toks: &[Tok], idx: &mut usize| -> Option<f64> {
            if let Some(Tok::Num(v)) = toks.get(*idx) {
                *idx += 1;
                Some(*v)
            } else {
                None
            }
        };

        while idx < toks.len() {
            if let Tok::Cmd(c) = toks[idx] {
                cmd = c;
                idx += 1;
                if cmd == 'Z' || cmd == 'z' {
                    if !cur_poly.is_empty() {
                        cur_poly.push((sx, sy));
                    }
                    cx = sx;
                    cy = sy;
                    continue;
                }
            }

            match cmd {
                'M' | 'm' => {
                    let Some(x) = next_num(&toks, &mut idx) else {
                        break;
                    };
                    let Some(y) = next_num(&toks, &mut idx) else {
                        break;
                    };
                    if !cur_poly.is_empty() {
                        polylines.push(std::mem::take(&mut cur_poly));
                    }
                    let (nx, ny) = if cmd == 'm' { (cx + x, cy + y) } else { (x, y) };
                    cx = nx;
                    cy = ny;
                    sx = nx;
                    sy = ny;
                    cur_poly.push((cx, cy));
                    cmd = if cmd == 'm' { 'l' } else { 'L' };
                }
                'L' | 'l' => {
                    let Some(x) = next_num(&toks, &mut idx) else {
                        break;
                    };
                    let Some(y) = next_num(&toks, &mut idx) else {
                        break;
                    };
                    let (nx, ny) = if cmd == 'l' { (cx + x, cy + y) } else { (x, y) };
                    cx = nx;
                    cy = ny;
                    cur_poly.push((cx, cy));
                }
                'H' | 'h' => {
                    let Some(x) = next_num(&toks, &mut idx) else {
                        break;
                    };
                    cx = if cmd == 'h' { cx + x } else { x };
                    cur_poly.push((cx, cy));
                }
                'V' | 'v' => {
                    let Some(y) = next_num(&toks, &mut idx) else {
                        break;
                    };
                    cy = if cmd == 'v' { cy + y } else { y };
                    cur_poly.push((cx, cy));
                }
                'C' | 'c' => {
                    let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                    ) else {
                        break;
                    };
                    let (ax1, ay1, ax2, ay2, ax, ay) = if cmd == 'c' {
                        (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                    } else {
                        (x1, y1, x2, y2, x, y)
                    };
                    for s in 1..=8 {
                        let t = s as f64 / 8.0;
                        let u = 1.0 - t;
                        let px = u * u * u * cx
                            + 3.0 * u * u * t * ax1
                            + 3.0 * u * t * t * ax2
                            + t * t * t * ax;
                        let py = u * u * u * cy
                            + 3.0 * u * u * t * ay1
                            + 3.0 * u * t * t * ay2
                            + t * t * t * ay;
                        cur_poly.push((px, py));
                    }
                    cx = ax;
                    cy = ay;
                }
                'A' | 'a' => {
                    let (Some(rx), Some(ry), Some(rot), Some(laf), Some(sf), Some(x), Some(y)) = (
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                        next_num(&toks, &mut idx),
                    ) else {
                        break;
                    };
                    let (nx, ny) = if cmd == 'a' { (cx + x, cy + y) } else { (x, y) };
                    sample_arc(
                        cx,
                        cy,
                        rx,
                        ry,
                        rot,
                        laf != 0.0,
                        sf != 0.0,
                        nx,
                        ny,
                        &mut cur_poly,
                    );
                    cx = nx;
                    cy = ny;
                }
                _ => {
                    idx += 1;
                }
            }
        }
        if !cur_poly.is_empty() {
            polylines.push(cur_poly);
        }
    }
    polylines
}

// The approved artwork uses the same 24-unit paths plus lines and rounded
// rectangles. Convert those primitives into paths before flattening arcs.
fn toolbar_paths(svg: &str) -> Vec<Vec<(f64, f64)>> {
    assert!(svg.contains("viewBox=\"0 0 24 24\"") && svg.contains("stroke-width=\"1.75\""));
    let mut paths = Vec::new();
    for tag in svg.split('<').skip(1) {
        let number = |name: &str| -> f64 {
            tag.split_once(&format!(" {name}=\""))
                .unwrap()
                .1
                .split('"')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        };
        match tag.split_whitespace().next().unwrap() {
            "line" => paths.push(vec![
                (number("x1"), number("y1")),
                (number("x2"), number("y2")),
            ]),
            "rect" => {
                let (x, y, r) = (number("x"), number("y"), number("rx"));
                let (w, h) = (number("width") - 2. * r, number("height") - 2. * r);
                let start = x + r;
                let arc = format!("a{r} {r} 0 0 1 ");
                let d=format!("M{start} {y}h{w}{arc}{r} {r}v{h}{arc}-{r} {r}h-{w}{arc}-{r} -{r}v-{h}{arc}{r} -{r}Z");
                paths.extend(parse_svg_polylines(&format!("d=\"{d}\"")));
            }
            "circle" => {
                let (cx, cy, r) = (number("cx"), number("cy"), number("r"));
                let d = format!(
                    "M{} {}a{r} {r} 0 1 0 {} 0a{r} {r} 0 1 0 -{} 0Z",
                    cx - r,
                    cy,
                    2.0 * r,
                    2.0 * r
                );
                paths.extend(parse_svg_polylines(&format!("d=\"{d}\"")));
            }
            "path" => paths.extend(parse_svg_polylines(tag)),
            "svg" | "/svg>" => (),
            other => panic!("Unsupported toolbar SVG element {other}"),
        }
    }
    paths
}

fn write_supersampled_mask(
    out_dir: &Path,
    name: &str,
    out_name: &str,
    size: usize,
    expected: usize,
) {
    let path = format!("assets/custom-icons/ezsnip-{name}.svg");
    println!("cargo:rerun-if-changed={path}");
    let paths = toolbar_paths(&std::fs::read_to_string(path).unwrap());
    assert_eq!(paths.len(), expected, "{name}");
    // Supersample the union of round-ended strokes. This also preserves
    // the two 0.01-unit window dots that integer LineTo would erase.
    let mut coverage = vec![0u8; size * size];
    let step = 24.0 / size as f64;
    for (i, alpha) in coverage.iter_mut().enumerate() {
        let mut hits = 0;
        for sample in 0..64 {
            let coord = |p: usize, k: usize| (p as f64 + (k as f64 + 0.5) / 8.) * step;
            let (x, y) = (coord(i % size, sample % 8), coord(i / size, sample / 8));
            if paths.iter().any(|p| {
                p.windows(2).any(|seg| {
                    let (a, b) = seg[0];
                    let (dx, dy) = (seg[1].0 - a, seg[1].1 - b);
                    let t = (((x - a) * dx + (y - b) * dy) / (dx * dx + dy * dy).max(1e-12))
                        .clamp(0., 1.);
                    (x - a - t * dx).powi(2) + (y - b - t * dy).powi(2) <= 0.875 * 0.875
                })
            }) {
                hits += 1;
            }
        }
        *alpha = ((hits * 255 + 32) / 64) as u8;
    }
    std::fs::write(out_dir.join(format!("{out_name}.mask")), coverage).unwrap();
}

fn generate_toolbar_masks(out_dir: &Path) {
    for (name, expected) in [
        ("rectangle", 3),
        ("window", 4),
        ("fullscreen", 5),
        ("scroll-capture", 6),
        ("new-batch", 4),
        ("save-png", 3),
        ("close", 2),
    ] {
        write_supersampled_mask(out_dir, name, name, 20, expected);
    }
    write_supersampled_mask(out_dir, "settings", "settings", 22, 2);
}

fn generate_tabler_icons(out_dir: &Path) {
    let icons = [
        ("SQUARE_PLUS", "square-plus.svg"),
        ("DOWNLOAD", "download.svg"),
        ("EYE", "eye.svg"),
        ("LAYOUT_GRID", "layout-grid.svg"),
        ("ARROW_BACK_UP", "arrow-back-up.svg"),
    ];

    let mut code = String::new();
    for (const_name, file) in icons {
        let path = Path::new("assets/tabler-icons").join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        let svg = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("Missing {}: {e}", path.display()));
        let polys = parse_svg_polylines(&svg);

        code.push_str(&format!(
            "pub const ICON_{const_name}: &[&[(f32, f32)]] = &[\n"
        ));
        for poly in polys {
            code.push_str("    &[");
            for (x, y) in poly {
                code.push_str(&format!("({x:.3}f32, {y:.3}f32), "));
            }
            code.push_str("],\n");
        }
        code.push_str("];\n");
    }

    std::fs::write(out_dir.join("tabler_icons.rs"), code).unwrap();
}

fn main() {
    println!("cargo:rerun-if-changed=assets/ezsnip.rc");
    println!("cargo:rerun-if-changed=assets/ezsnip.ico");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    generate_tabler_icons(&out_dir);
    generate_toolbar_masks(&out_dir);

    let pkg_ver = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.1.1".to_string());
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let build_id = format!("v{pkg_ver}-r{secs}");
    println!("cargo:rustc-env=EZSNIP_VERSION={pkg_ver}");
    println!("cargo:rustc-env=EZSNIP_BUILD_ID={build_id}");

    if let Some(rc) = find_rc_exe() {
        let res_path = out_dir.join("ezsnip.res");
        let status = Command::new(&rc)
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg("assets/ezsnip.rc")
            .status();
        if let Ok(s) = status {
            if s.success() && res_path.exists() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            }
        }
    }
}
