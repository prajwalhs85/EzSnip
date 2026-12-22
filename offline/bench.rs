use super::*;
use std::{path::PathBuf, time::Instant};
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
    Threading::GetCurrentProcess,
};
fn peak() -> usize {
    let mut mem = PROCESS_MEMORY_COUNTERS::default();
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut mem,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .unwrap();
    }
    mem.PeakWorkingSetSize
}
fn frame(doc: &CapturedImage, y: usize, sticky: bool, animated: bool) -> CapturedImage {
    let stride = doc.width as usize * 4;
    let mut img = CapturedImage {
        width: doc.width,
        height: 720,
        bgra: doc.bgra[y * stride..(y + 720) * stride].to_vec(),
    };
    if sticky {
        img.bgra[..52 * stride].fill(40);
        img.bgra[680 * stride..].fill(65);
    }
    if animated {
        for r in 52..680 {
            let i = r * stride + 4 * 270;
            img.bgra[i..i + 32].fill((y % 251) as u8);
        }
    }
    img
}
fn load(kind: &str) -> CapturedImage {
    CapturedImage::load_png(&PathBuf::from(format!("target/s1-fixtures/{kind}.png"))).unwrap()
}
const DIST: [usize; 10] = [9, 43, 101, 322, 0, 211, 75, 488, 27, 163];

#[test]
#[ignore = "run tools/scroll_fixtures.py first"]
fn compare() {
    let bands = std::env::var("BANDS")
        .unwrap_or_else(|_| "4".into())
        .parse()
        .unwrap();
    assert!(matches!(bands, 1 | 4));
    let cancel = AtomicBool::new(false);
    let mut times = vec![];
    for kind in [
        "texture",
        "text",
        "code",
        "browser",
        "animation",
        "pattern",
        "reverse",
        "short",
    ] {
        let doc = load(match kind {
            "animation" | "reverse" | "short" => "browser",
            v => v,
        });
        let mut correct = 0;
        let mut wrong = 0;
        let mut y = 1200;
        for step in DIST {
            if kind == "short" {
                y = 1200;
            }
            let d = match kind {
                "reverse" => -50,
                "short" => 600,
                "pattern" => 87,
                _ => step as isize,
            };
            let sticky = matches!(kind, "browser" | "animation" | "short");
            let a = frame(&doc, y, sticky, kind == "animation");
            y = y.checked_add_signed(d).unwrap();
            let b = frame(&doc, y, sticky, kind == "animation");
            let start = Instant::now();
            let result = if a.bgra == b.bgra {
                Ok(0)
            } else {
                estimate(&a, &b, bands, &cancel)
                    .and_then(|offset| seam(&a, &b, offset, &cancel).map(|_| offset))
            };
            times.push(start.elapsed().as_micros());
            if matches!(kind, "reverse" | "short" | "pattern") {
                correct += usize::from(result.is_err());
                wrong += usize::from(result.is_ok());
            } else {
                correct += usize::from(result == Ok(step));
                wrong += usize::from(result.is_ok_and(|v| v != step));
            }
        }
        println!("{kind}: {correct}/10 wrong={wrong}");
        assert_eq!(wrong, 0);
        if bands == 4 {
            assert_eq!(correct, 10);
        }
    }
    times.sort_unstable();
    println!(
        "bands={bands} median={}us p95={}us peak={}MiB",
        times[40],
        times[75],
        peak() / 1048576
    );
}
#[test]
#[ignore = "run tools/scroll_fixtures.py first"]
fn stitched_documents() {
    let cancel = AtomicBool::new(false);
    for kind in ["texture", "text", "code", "browser", "animation"] {
        let doc = load(if kind == "animation" { "browser" } else { kind });
        let sticky = matches!(kind, "browser" | "animation");
        let animated = kind == "animation";
        let mut engine =
            Stitcher::new(frame(&doc, 0, sticky, animated), Limits::default(), &cancel).unwrap();
        let mut y = 0;
        let mut times = vec![];
        for step in DIST.into_iter().cycle().take(30) {
            y += step;
            let input = frame(&doc, y, sticky, animated);
            let start = Instant::now();
            let result = engine.push(input, &cancel);
            times.push(start.elapsed().as_micros());
            assert_eq!(
                result,
                Ok(if step == 0 {
                    Step::Duplicate
                } else {
                    Step::Scrolled(step as u32)
                }),
                "{kind} y={y}"
            );
        }
        times.sort_unstable();
        let out = engine.finish();
        assert_eq!(out.height as usize, y + 720);
        let mut diff = 0;
        let mut masked = 0;
        for (i, px) in out.bgra.as_chunks::<4>().0.iter().enumerate() {
            let r = i / 960;
            let expected = if sticky && r < 52 {
                [40; 4]
            } else if sticky && r >= 680 + y {
                [65; 4]
            } else {
                doc.bgra.as_chunks::<4>().0[i]
            };
            if animated && (270..278).contains(&(i % 960)) && (52..680 + y).contains(&r) {
                masked += 1;
                continue;
            }
            diff += usize::from(*px != expected);
        }
        println!(
            "{kind} height={} mismatch={diff} masked={masked} median={}us p95={}us peak={}MiB",
            out.height,
            times[15],
            times[28],
            peak() / 1048576
        );
        assert_eq!(diff, 0);
    }
}
