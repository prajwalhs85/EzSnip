//! Isolated fixture replay. The production estimator and seam validator are used as-is.
use super::*;
use std::{io::Write, path::PathBuf, time::Instant};
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
    Threading::GetCurrentProcess,
};

#[test]
#[ignore = "run tools/s32/record.mjs and tools/s32/compare.py"]
fn replay() {
    let root = PathBuf::from(std::env::var_os("EZSNIP_PAIRS").expect("fixture directory"));
    let cancel = AtomicBool::new(false);
    let mut out = std::fs::File::create(root.join("rust.csv")).unwrap();
    let mut control = std::fs::File::create(root.join("control.csv")).unwrap();
    writeln!(control, "id,edge,accepted,reason,seam_error").unwrap();
    writeln!(out,"id,method,proposal,accepted,reason,confidence,votes,stationary,overlap,seam_error,estimate_us,seam_us,peak_mib").unwrap();
    let load = |name: &str| {
        assert!(
            name.ends_with(".png")
                && name
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b".-".contains(&v))
        );
        CapturedImage::load_png(&root.join(name)).unwrap()
    };
    for line in std::fs::read_to_string(root.join("pairs.txt"))
        .unwrap()
        .lines()
    {
        let mut words = line.split_whitespace();
        let id = words.next().unwrap();
        let a = load(words.next().unwrap());
        let b = load(words.next().unwrap());
        assert_eq!((a.width, a.height), (b.width, b.height));
        let mut engine = Stitcher::new(a.clone(), Limits::default(), &cancel).unwrap();
        // Preserve the S3.2 pair-only reference for comparison.
        let result = engine.process(b.clone(), &cancel, false);
        if !id.contains('_') {
            // Counterfactual only. The fixture CSS supplies these boundaries,
            // which are not available for arbitrary application windows.
            for (edge, top, right) in [("header", 48, 0), ("rail", 0, 66)] {
                let r = capture::Rect::new(0, top, a.width as i32 - right, a.height as i32);
                let mut probe =
                    Stitcher::new(a.crop(0, 0, r).unwrap(), Limits::default(), &cancel).unwrap();
                let moved = match probe.process(b.crop(0, 0, r).unwrap(), &cancel, false) {
                    Ok(Step::Scrolled(d)) => d,
                    _ => 0,
                };
                let diag = probe.last_diagnostics();
                writeln!(
                    control,
                    "{id},{edge},{moved},{:?},{}",
                    diag.reason, diag.seam_error_pct
                )
                .unwrap();
            }
        }
        let mut timings = vec![];
        for _ in 0..5 {
            let start = Instant::now();
            let _ = std::hint::black_box(estimate_with_diag(&a, &b, 4, &cancel));
            timings.push(start.elapsed().as_micros());
        }
        timings.sort_unstable();
        let (proposal, diag) = estimate_with_diag(&a, &b, 4, &cancel);
        for method in ["hash", "ncc", "orb", "umat"] {
            let d = if method == "hash" {
                proposal.as_ref().copied().unwrap_or(0)
            } else {
                words.next().unwrap().parse().unwrap()
            };
            let mut report = if method == "hash" {
                diag
            } else {
                Diagnostics::default()
            };
            let start = Instant::now();
            let accepted = if d > 0
                && d < a.height as usize
                && seam_with_diag(&a, &b, d, &cancel, &mut report).is_ok()
            {
                d
            } else {
                0
            };
            let seam_us = start.elapsed().as_micros();
            let reason = if method == "hash" {
                assert_eq!(
                    accepted,
                    match result {
                        Ok(Step::Scrolled(n)) => n as usize,
                        _ => 0,
                    }
                );
                if result == Ok(Step::Duplicate) {
                    "Duplicate".into()
                } else {
                    format!("{:?}", engine.last_diagnostics().reason)
                }
            } else if d == 0 {
                "NoProposal".into()
            } else {
                format!("{:?}", report.reason)
            };
            let mut mem = PROCESS_MEMORY_COUNTERS::default();
            unsafe {
                GetProcessMemoryInfo(
                    GetCurrentProcess(),
                    &mut mem,
                    std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                )
                .unwrap();
            }
            writeln!(
                out,
                "{id},{method},{d},{accepted},{reason},{},{},{},{},{},{},{seam_us},{}",
                report.confidence_pct,
                report.best_votes,
                report.stationary_votes,
                report.overlap_rows,
                report.seam_error_pct,
                if method == "hash" { timings[2] } else { 0 },
                mem.PeakWorkingSetSize / 1048576
            )
            .unwrap();
        }
    }
}
#[test]
#[ignore = "requires S3.2 and holdout browser recordings"]
fn sequences() {
    let cancel = AtomicBool::new(false);
    for (env, groups) in [
        ("EZSNIP_PAIRS", 8),
        ("EZSNIP_HOLDOUT", 6),
        ("EZSNIP_VERIFY", 6),
    ] {
        let verify = env == "EZSNIP_VERIFY";
        let root = PathBuf::from(std::env::var_os(env).unwrap());
        let original = env == "EZSNIP_PAIRS";
        let mut times = vec![];
        let mut good = 0;
        let mut missed = 0;
        let mut wrong = 0;
        let mut rejected = 0;
        let mut bad_pixels = 0;
        let mut unsafe_accept = 0;

        let get = |i: usize, label: &str| {
            CapturedImage::load_png(&root.join(format!("{i}-{label}.png"))).unwrap()
        };
        for g in 0..groups {
            let (index, label) = if original {
                let pos = g % 4;
                (
                    (g / 4) * 22 + pos * 4,
                    ["plain", "rail", "glass", "wide"][pos],
                )
            } else {
                (
                    4 * g,
                    ["left", "combined", "bottom", "top", "interior", "conflict"][g],
                )
            };
            let base = get(index, "base");
            let mut engine = Stitcher::new(base.clone(), Limits::default(), &cancel).unwrap();
            let (w, h) = (base.width as usize, base.height as usize);
            let (left, right, top, bottom) = match label {
                "left" | "combined" if verify => (0, 92, 72, 45),
                "top" | "bottom" if verify => (0, 0, 72, 45),
                "left" | "combined" => (79, 0, 61, 39),
                "top" | "bottom" => (0, 0, 61, 39),
                "rail" => (0, 14, 48, 32),
                "wide" => (0, 66, 48, 32),
                _ => (0, 0, 48, 32),
            };
            let invalid = matches!(label, "interior" | "conflict");

            for j in 0..4 {
                let next = get(
                    index + j,
                    if original && (j == 1 || j == 2) {
                        "560"
                    } else {
                        "165"
                    },
                );
                let delta = if original {
                    [48, 120, 210, 360][j]
                } else if verify {
                    [52, 151, 290, 432][j]
                } else {
                    [54, 143, 267, 418][j]
                };
                let frame = next.clone();
                let start = Instant::now();
                let result = engine.push(frame, &cancel);
                times.push(start.elapsed().as_micros());
                let diag = engine.last_diagnostics();
                println!(
                    "{label} {w} y={delta} result={result:?} {:?} edges={:?} pending={:?}",
                    diag.reason,
                    engine.fixed,
                    engine.pending.as_ref().map(|p| p.edges)
                );
                if invalid {
                    if result.is_ok() {
                        unsafe_accept += 1;
                    }
                    continue;
                }
                if engine.awaiting_confirmation() && j == 0 {
                    assert_eq!(engine.image().bgra, base.bgra);
                    continue;
                }
                if result.is_err() {
                    missed += 1;
                    continue;
                }
                if engine.image().height as usize != h + delta {
                    wrong += 1;
                    continue;
                }
                good += if j == 1 && matches!(result,Ok(Step::Scrolled(d)) if d as usize==delta) {
                    2
                } else {
                    1
                };
                let image = engine.image();
                let mut mismatch = 0;
                for y in 0..h + delta {
                    for x in 0..w {
                        let side = x < left || x >= w - right;
                        if side && y >= h - bottom && y < h + delta - bottom {
                            // The extension beneath a fixed rail must be blank.
                            let pad = if x < left { 0 } else { w - 1 };
                            let p = 4 * (top * w + pad);
                            let dst = 4 * (y * w + x);
                            mismatch +=
                                usize::from(image.bgra[dst..dst + 4] != base.bgra[p..p + 4]);
                            continue;
                        }
                        let (src, row) = if y < h - bottom {
                            (&base, y)
                        } else {
                            (&next, y - delta)
                        };
                        let a = 4 * (y * w + x);
                        let b = 4 * (row * w + x);
                        if image.bgra[a..a + 4] != src.bgra[b..b + 4] {
                            mismatch += 1;
                        }
                    }
                }
                if mismatch > 0 {
                    println!("mismatch={mismatch}");
                }
                bad_pixels += mismatch;
            }
            if invalid {
                rejected += 4;
            }
        }
        if original {
            for start in [16, 38] {
                for i in start..start + 6 {
                    let mut engine =
                        Stitcher::new(get(i, "base"), Limits::default(), &cancel).unwrap();
                    if matches!(engine.push(get(i, "165"), &cancel), Ok(Step::Scrolled(_))) {
                        unsafe_accept += 1;
                    }
                    rejected += 1;
                }
            }
        }
        let mut mem = PROCESS_MEMORY_COUNTERS::default();
        unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut mem,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
            .unwrap();
        }
        let peak = mem.PeakWorkingSetSize / 1048576;
        times.sort_unstable();
        println!("{env}: good={good} missed={missed} wrong={wrong} controls={rejected} false={unsafe_accept} mismatches={bad_pixels} median_us={} p95_us={} peak_mib={peak}",times[times.len()/2],times[times.len()*95/100]);
        assert_eq!(
            (good, missed, wrong, unsafe_accept, bad_pixels),
            (if original { 32 } else { 16 }, 0, 0, 0, 0)
        );
    }
}
