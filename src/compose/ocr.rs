use super::*;
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Mutex,
};
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

#[derive(Clone)]
pub(super) struct Reading {
    pub words: Words,
    pub text: Arc<str>,
}
pub(super) struct Apartment(());
impl Apartment {
    pub(super) fn enter() -> windows::core::Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self(()))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}
pub(super) fn read(img: &CapturedImage) -> windows::core::Result<Reading> {
    // Also used directly by the standalone benchmark. Nested initialization
    // balances this call without releasing the worker's apartment.
    let _apt = Apartment::enter()?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(&img.bgra)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        img.width as i32,
        img.height as i32,
    )?;
    let result = engine.RecognizeAsync(&bitmap)?.get()?;
    let mut words = Vec::new();
    let mut lines = Vec::new();
    for line in result.Lines()? {
        lines.push(line.Text()?.to_string());
        for word in line.Words()? {
            words.push((word.Text()?.to_string(), word.BoundingRect()?.Height as u32));
        }
    }
    Ok(Reading {
        words: Arc::new(words),
        text: lines.join("\n").into(),
    })
}

use std::sync::Arc;
pub(super) type Words = Arc<Vec<(String, u32)>>;
type Entry = ((u32, u32, u64), Option<Reading>);

pub(super) fn cached(img: &CapturedImage) -> Option<Words> {
    reading(img).map(|v| v.words)
}
pub(super) fn reading(img: &CapturedImage) -> Option<Reading> {
    static CACHE: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
    if img.width.max(img.height) > 4096 || img.width as u64 * img.height as u64 > 16_000_000 {
        return None;
    }
    let mut hash = DefaultHasher::new();
    img.bgra.hash(&mut hash);
    let key = (img.width, img.height, hash.finish());
    if let Some((_, v)) = CACHE.lock().ok()?.iter().find(|e| e.0 == key) {
        return v.clone();
    }
    let value = read(img)
        .ok()
        .filter(|v| v.words.len() <= 8192 && v.text.len() <= 256_000);
    let mut cache = CACHE.lock().ok()?;
    while cache.len() >= 256
        || cache
            .iter()
            .filter_map(|(_, w)| w.as_ref())
            .map(|w| w.words.len())
            .sum::<usize>()
            > 100_000
    {
        cache.pop_front();
    }
    cache.push_back((key, value.clone()));
    value
}

pub(super) fn height(img: &CapturedImage) -> Option<u32> {
    let words = cached(img)?;
    let mut sizes: Vec<_> = words
        .iter()
        .filter(|(s, _)| s.chars().filter(|c| c.is_alphanumeric()).count() >= 3)
        .map(|(_, h)| *h)
        .collect();
    sizes.sort_unstable();
    (sizes.len() >= 8 && sizes[0] >= 8 && sizes[sizes.len() / 2] <= sizes[0] * 2).then(|| sizes[0])
}

pub(super) fn simulate(
    img: &CapturedImage,
    edge: u32,
) -> Result<std::borrow::Cow<'_, CapturedImage>, String> {
    let ratio = edge as f64 / img.width.max(img.height) as f64;
    if ratio >= 1. {
        return Ok(std::borrow::Cow::Borrowed(img));
    }
    resize_lanczos3(
        img,
        ((img.width as f64 * ratio).round() as u32).max(1),
        ((img.height as f64 * ratio).round() as u32).max(1),
    )
    .map(std::borrow::Cow::Owned)
}

fn critical(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_numeric() || c.is_ascii_punctuation())
        || [
            "error",
            "exception",
            "failed",
            "warning",
            "fatal",
            "panic",
            "denied",
        ]
        .iter()
        .any(|k| s.to_ascii_lowercase().contains(k))
}

// Compare exact recognized words with multiplicity. Require error context in sequence.
pub(super) fn retained(src: &[Words], out: &Words) -> bool {
    let mut counts = std::collections::HashMap::new();
    for (w, _) in out.iter() {
        *counts.entry(w.as_str()).or_insert(0usize) += 1;
    }
    for words in src {
        if words.is_empty() {
            return false;
        }
        let mut hits = 0;
        for (i, (w, _)) in words.iter().enumerate() {
            if ["error", "exception", "fatal", "failed", "panic"]
                .iter()
                .any(|k| w.to_ascii_lowercase().contains(k))
            {
                let context = &words[i..(i + 5).min(words.len())];
                if !out
                    .windows(context.len())
                    .any(|seq| seq.iter().zip(context).all(|(a, b)| a.0 == b.0))
                {
                    return false;
                }
            }
            let n = counts.entry(w.as_str()).or_default();
            if *n > 0 {
                *n -= 1;
                hits += 1;
            } else if critical(w) {
                return false;
            }
        }
        if hits * 100 < words.len() * 97 {
            return false;
        }
    }
    true
}

#[test]
fn loss_of_critical_tokens_rejects_otherwise_high_recall() {
    for token in ["1234", "main.rs", "!=", "Error:"] {
        let mut baseline = vec![("word".to_string(), 15); 100];
        let output = Arc::new(baseline.clone());
        baseline.push((token.into(), 15));
        assert!(!retained(&[Arc::new(baseline)], &output));
    }
}
// Treat native OCR as a noisy baseline. Missing readings, small samples and
// isolated mismatches are insufficient evidence to break up a page.
pub(super) fn material_loss(src: &[Words], out: &Words, floor: usize) -> bool {
    if out.is_empty() {
        return false;
    }
    let mut available = std::collections::HashMap::new();
    for (word, _) in out.iter() {
        *available.entry(word.as_str()).or_insert(0usize) += 1;
    }
    let (mut total, mut lost, mut key, mut lost_key) = (0, 0, 0, 0);
    for (word, _) in src.iter().flat_map(|v| v.iter()) {
        let important = critical(word) as usize;
        total += 1;
        key += important;
        let count = available.entry(word.as_str()).or_default();
        if *count > 0 {
            *count -= 1;
        } else {
            lost += 1;
            lost_key += important;
        }
    }
    total >= 24
        && (lost >= 6 && lost * 100 > total * (100 - floor)
            || key >= 8 && lost_key >= 4 && lost_key * 100 > key * (110 - floor))
}

#[test]
fn balanced_tolerates_minor_ocr_drift() {
    let source = Arc::new(
        (0..50)
            .map(|i| (format!("file{i}.rs"), 12))
            .collect::<Vec<_>>(),
    );
    let loss = |n| {
        material_loss(
            std::slice::from_ref(&source),
            &Arc::new(source[n..].to_vec()),
            83,
        )
    };
    assert!(!loss(1));
    assert!(loss(20));
    assert!(!loss(50));
}
