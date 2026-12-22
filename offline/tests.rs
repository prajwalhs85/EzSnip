use super::*;
fn frame(y: usize, period: usize) -> CapturedImage {
    let bgra = (y..y + 320)
        .flat_map(|v| ((v % period) as u32).to_le_bytes().repeat(128))
        .collect();
    CapturedImage {
        width: 128,
        height: 320,
        bgra,
    }
}
fn sample(y: usize) -> CapturedImage {
    frame(y, 100000)
}
#[test]
fn variable_distance_exact_duplicate_and_reverse() {
    let flag = AtomicBool::new(false);
    let mut engine = Stitcher::new(sample(0), Limits::default(), &flag).unwrap();
    let mut pos = 0;
    for d in [1, 40, 0, 220, 15, 75, 3] {
        pos += d;
        assert_eq!(
            engine.push(sample(pos), &flag),
            Ok(if d == 0 {
                Step::Duplicate
            } else {
                Step::Scrolled(d as u32)
            })
        );
    }
    assert_eq!(engine.push(sample(pos - 20), &flag), Err(Error::Reverse));
    let output = engine.finish();
    assert_eq!(output.height, 320 + pos as u32);
    for (i, row) in output.bgra.as_chunks::<512>().0.iter().enumerate() {
        assert_eq!(row.as_slice(), (i as u32).to_le_bytes().repeat(128));
    }
}

#[test]
fn insufficient_repetitive_conflicting_and_near_duplicates() {
    let flag = AtomicBool::new(false);
    let mut engine = Stitcher::new(frame(0, 16), Limits::default(), &flag).unwrap();
    assert_eq!(engine.push(frame(7, 16), &flag), Err(Error::Uncertain));
    let mut engine = Stitcher::new(sample(0), Limits::default(), &flag).unwrap();
    let mut near = sample(0);
    near.bgra[12] ^= 1;
    let mut conflict = sample(70);
    conflict.bgra[160 * 512..].copy_from_slice(&sample(90).bgra[160 * 512..]);
    for bad in [sample(257), near, conflict, sample(400)] {
        assert_eq!(engine.push(bad, &flag), Err(Error::Uncertain));
        assert_eq!(engine.image().bgra, sample(0).bgra);
    }
}

#[test]
fn limits_and_cancellation_leave_state_reusable() {
    let flag = AtomicBool::new(false);
    for limits in [
        Limits {
            max_height: 360,
            ..Limits::default()
        },
        Limits {
            max_bytes: 360 * 512,
            ..Limits::default()
        },
    ] {
        let mut engine = Stitcher::new(sample(0), limits, &flag).unwrap();
        assert_eq!(engine.push(sample(41), &flag), Err(Error::Limit));
        flag.store(true, Ordering::Relaxed);
        assert_eq!(engine.push(sample(40), &flag), Err(Error::Cancelled));
        flag.store(false, Ordering::Relaxed);
        let mut bad = sample(40);
        bad.bgra.pop();
        assert_eq!(engine.push(bad, &flag), Err(Error::InvalidFrame));
        assert_eq!(engine.push(sample(40), &flag), Ok(Step::Scrolled(40)));
        assert_eq!(engine.image().height, 360);
    }
}

#[test]
fn fixed_bars_and_local_motion() {
    let flag = AtomicBool::new(false);
    let viewport = |y| {
        let mut f = sample(y);
        f.bgra[..32 * 512].fill(111);
        f.bgra[296 * 512..].fill(222);
        for r in 70..150 {
            f.bgra[r * 512..r * 512 + 8].fill(y as u8);
        }
        f
    };
    let mut engine = Stitcher::new(viewport(0), Limits::default(), &flag).unwrap();
    for y in [90, 180, 270] {
        assert_eq!(engine.push(viewport(y), &flag), Ok(Step::Scrolled(90)));
    }
    let out = engine.finish();
    for (y, row) in out.bgra.as_chunks::<512>().0.iter().enumerate() {
        if y < 32 {
            assert!(row.iter().all(|&v| v == 111));
        } else if y >= 566 {
            assert!(row.iter().all(|&v| v == 222));
        } else {
            assert_eq!(row[8..], (y as u32).to_le_bytes().repeat(126));
        }
    }
}
#[test]
fn moving_badge_on_static_canvas_is_not_a_scroll() {
    let flag = AtomicBool::new(false);
    let badge = |start: usize| {
        let mut f = sample(0);
        f.bgra.fill(0);
        for y in 0..100 {
            let p = (start + y) * 512;
            f.bgra[p..p + 24].fill(y as u8 + 1);
        }
        f
    };
    let mut engine = Stitcher::new(badge(120), Limits::default(), &flag).unwrap();
    assert_eq!(engine.push(badge(80), &flag), Err(Error::Uncertain));
}

#[test]
fn rendering_change_is_distinguished_from_excessive_scroll() {
    let flag = AtomicBool::new(false);
    let mut engine = Stitcher::new(sample(0), Limits::default(), &flag).unwrap();
    let mut hover = sample(0);
    // Simulate hover-off / blinking caret changing 10 rows at x=0..24 while viewport is stationary.
    for r in 40..50 {
        let p = r * 512;
        hover.bgra[p..p + 24].fill(0xAA);
    }
    assert_eq!(engine.push(hover, &flag), Err(Error::Uncertain));
    let diag = engine.last_diagnostics();
    assert_eq!(diag.reason, RejectReason::RenderingChange);
    assert_eq!(diag.best_displacement, 0);
    assert!(diag.stationary_votes >= 12);
}

#[test]
fn slow_scroll_with_sparse_third_and_single_column_succeeds() {
    let flag = AtomicBool::new(false);
    // Left-aligned content (left 2 bands) with blank right half and a blank middle band of rows.
    let sparse_doc = |y: usize| {
        let mut bgra = Vec::with_capacity(320 * 512);
        for r in y..y + 320 {
            let is_blank = (r % 120) >= 85;
            for x in 0..128usize {
                if is_blank || x >= 64 {
                    bgra.extend([255, 255, 255, 255]);
                } else {
                    let b = (r * 128 + x).wrapping_mul(2654435761).to_le_bytes();
                    bgra.extend([b[0], b[1], b[2], 255]);
                }
            }
        }
        CapturedImage {
            width: 128,
            height: 320,
            bgra,
        }
    };
    let mut engine = Stitcher::new(sparse_doc(0), Limits::default(), &flag).unwrap();
    let mut pos = 0;
    for d in [4, 6, 3, 8, 5] {
        pos += d;
        assert_eq!(
            engine.push(sparse_doc(pos), &flag),
            Ok(Step::Scrolled(d as u32))
        );
    }
    assert_eq!(engine.finish().height, 320 + pos as u32);
}

#[test]
fn diagnostics_distinguish_overlap_excessive_and_reverse() {
    let flag = AtomicBool::new(false);
    let mut engine = Stitcher::new(sample(100), Limits::default(), &flag).unwrap();

    // Reverse scroll
    assert_eq!(engine.push(sample(70), &flag), Err(Error::Reverse));
    assert_eq!(engine.last_diagnostics().reason, RejectReason::Reverse);
    assert_eq!(engine.last_diagnostics().best_displacement, -30);

    // Insufficient overlap (320 - 260 = 60 < 64)
    assert_eq!(engine.push(sample(360), &flag), Err(Error::Uncertain));
    assert_eq!(
        engine.last_diagnostics().reason,
        RejectReason::ExcessiveScroll
    );
}

#[test]
fn rail_requires_two_moves_and_commits_atomically() {
    fn rail(y: usize) -> CapturedImage {
        let mut f = sample(y);
        for (i, row) in f.bgra.as_chunks_mut::<512>().0.iter_mut().enumerate() {
            row[448..].fill(100 + (i % 80) as u8);
        }
        f
    }
    let flag = AtomicBool::new(false);
    for max_height in [400, 500] {
        let mut s = Stitcher::new(
            rail(0),
            Limits {
                max_height,
                ..Limits::default()
            },
            &flag,
        )
        .unwrap();
        assert_eq!(s.push(rail(53), &flag), Err(Error::Uncertain));
        assert!(s.awaiting_confirmation());
        assert_eq!(s.push(rail(53), &flag), Err(Error::Uncertain));
        let mut changed = rail(106);
        changed.bgra[510] ^= 1;
        assert_eq!(s.push(changed, &flag), Err(Error::Uncertain));
        assert_eq!(
            s.push(rail(106), &AtomicBool::new(true)),
            Err(Error::Cancelled)
        );
        assert_eq!(s.output.bgra, rail(0).bgra);
        if max_height == 400 {
            assert_eq!(s.push(rail(106), &flag), Err(Error::Limit));
            assert_eq!(s.finish().bgra, rail(0).bgra);
        } else {
            assert_eq!(s.push(rail(106), &flag), Ok(Step::Scrolled(106)));
            for (i, row) in s.finish().bgra.as_chunks::<512>().0.iter().enumerate() {
                assert_eq!(&row[..448], (i as u32).to_le_bytes().repeat(112));
                assert_eq!(
                    &row[448..],
                    &[if i < 320 { 100 + (i % 80) as u8 } else { 100 }; 64]
                );
            }
        }
    }
}
