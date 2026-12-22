# S1 · Offline vertical stitching

The ezsnip_scroll library is a separate Cargo target. It reuses the existing CapturedImage type and PNG helpers by compiling the capture module privately. No UI or screen acquisition runs in the engine. No dependencies were added. The existing batch composer's exact suffix/prefix check stays unchanged. Its minimum novel-row requirements and full-row equality are unsuitable for small scrolls and fixed chrome.

Feed equal-sized, top-down BGRA frames from a single viewport using Stitcher::new and Stitcher::push. A successful step returns Duplicate or Scrolled(delta_rows). image() borrows the current result. finish() returns it without another copy. Push consumes its input. Retain original files separately for retries. Error::Reverse and Error::Uncertain preserve the last accepted image, as do cancellation and size errors. Retry from the last accepted position with a smaller step. Set the AtomicBool to cancel, then clear it before retrying.

## Matching and safety

Hash exact row slices in four vertical bands. Only slices unique in both frames vote. Require at least twelve nonstationary votes and 75% consensus for one signed offset. Hash collisions are checked against bytes. Ignore identical top and bottom runs for verification. Require at least 64 moving overlap rows and 20% of the moving range. Each third must show motion in two or more bands on at least four rows. At most 3% of aligned pixels can differ. Select the lowest-difference row near the middle, allowing at most 1% change there. Keep the existing prefix and replace the tail from the next viewport, including its footer. No blending, interpolation, OCR or network access.

The defaults cap the result at 65,536 rows or 256 MiB, whichever comes first. Inputs must be 32–16,384 pixels wide and 64–8,192 high, with at most 16,777,216 pixels. Memory also includes the last frame, incoming frame, row tables proportional to viewport height, and possible transient allocation during buffer growth. The byte cap is for output storage, not total process RAM. Cancellation is cooperative between row groups and before commit. A single allocation or copy may complete first.

Only downward integer translation is supported. Repeated or sparse content, narrow scrolling panes, moving chrome, large animations, layout reflow and insufficient overlap can cause rejection. Identical frames are indistinguishable from a whole period of perfectly repeating content. An animated region may show different moments across the seam. A match is evidence of alignment, not a guarantee against coincidental patterns.

## Reproduce

From the EzSnip project root on Windows, with Python, Pillow, Segoe UI and Consolas for synthetic fixtures only, run

```powershell
$env:CARGO_TARGET_DIR = "$PWD\target\s1"
python tools/scroll_fixtures.py
foreach ($b in 1,4) {
    $env:BANDS = "$b"
    cargo test --offline --locked --release --lib bench::compare -- --ignored --nocapture
}
cargo test --offline --locked --release --lib bench::stitched_documents -- --ignored --nocapture
```

The pair benchmark times duplicate detection, displacement and seam validation on 80 pairs. The document benchmark times push including output updates. Both exclude fixture generation and PNG decoding from latency. Peak working set includes the test harness, fixture document and PNG decoding. Each command runs a fresh process. Synthetic fixtures are also used for tuning. No desktop or private screenshots are used.


## S1 measurements

| Matcher | Valid pairs and duplicates handled | Unsafe pairs rejected | Median | p95 | Peak working set |
|---|---:|---:|---:|---:|---:|
| Whole row | 41/50 | 30/30 | 1.456 ms | 1.979 ms | 47 MiB |
| Four bands | 50/50 | 30/30 | 2.241 ms | 2.973 ms | 47 MiB |

The whole-row matcher rejected nine valid animated movements. Both rejected all periodic, reverse and low-overlap cases. The selected four-band engine handled 150 further transitions in five 31-frame sequences. Each 960×720 viewport produced a 960×5037 image. There were zero missing or duplicated rows and zero mismatches among 24,138,040 checked pixels. The animated eight-pixel strip accounted for 39,560 excluded pixels. Exact offsets were still checked for those frames.

| Document | Median push | p95 push |
|---|---:|---:|
| Texture | 2.684 ms | 3.885 ms |
| Dense text | 2.285 ms | 3.585 ms |
| Code | 2.152 ms | 3.244 ms |
| Browser with fixed bars | 2.135 ms | 3.293 ms |
| Animated browser | 2.173 ms | 3.225 ms |

Peak test-process working set was 55 MiB across the five sequences. These are synthetic single-run measurements on this machine.
