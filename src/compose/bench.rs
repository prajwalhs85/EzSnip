use super::*;
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
    Threading::GetCurrentProcess,
};

#[test]
#[ignore = "run separately per engine and size after tools/fixtures.py"]
fn compare() {
    let n: usize = std::env::var("COUNT").unwrap().parse().unwrap();
    let mode = std::env::var("ENGINE").unwrap();
    let paths: Vec<_> = (0..n)
        .map(|i| PathBuf::from(format!("target/fixtures/{i}.png")))
        .collect();
    let cfg = ComposeConfig::default();
    let start = std::time::Instant::now();
    let result = adaptive::benchmark(&paths, cfg, &mode).unwrap();
    let elapsed = start.elapsed();
    let mut mem = PROCESS_MEMORY_COUNTERS::default();
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut mem,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .unwrap();
    }
    let mut area = 0u64;
    let mut content = 0usize;
    let mut tokens = Vec::new();
    for p in &result.pages {
        area += p.width as u64 * p.height as u64;
        content += p
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != [26, 28, 30, 255])
            .count();
        let words = ocr::read(&ocr::simulate(p, 2048).unwrap()).unwrap().words;
        tokens.extend(words.iter().map(|(s, _)| s.clone()));
    }
    let mut hits = 0;
    let mut critical = 0;
    let mut critical_count = 0;
    for i in 0..6 * n {
        let text = std::fs::read_to_string(format!("target/fixtures/{}.txt", i / 6)).unwrap();
        for word in text.lines().nth(i % 6).unwrap().split_whitespace() {
            let important = word
                .chars()
                .any(|c| c.is_ascii_punctuation() || c.is_numeric())
                || word == "Error";
            critical_count += usize::from(important);
            if let Some(j) = tokens.iter().position(|s| s == word) {
                tokens.swap_remove(j);
                hits += 1;
                critical += usize::from(important);
            }
        }
    }
    println!(
        "pages={} bytes={} critical={critical}/{critical_count}",
        result.pages.len(),
        result.png.iter().map(Vec::len).sum::<usize>()
    );
    println!(
        "RESULT {mode} {n} {:?} {:.2}% {hits}/{} {:?} {:.1}MiB",
        result
            .pages
            .iter()
            .map(|p| (p.width, p.height))
            .collect::<Vec<_>>(),
        100. * content as f64 / area as f64,
        n * 24,
        elapsed,
        mem.PeakWorkingSetSize as f64 / 1048576.
    );
}
