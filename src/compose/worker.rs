use std::sync::{Condvar, Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send>;
#[derive(Default)]
struct Queue {
    pending: Mutex<[Option<Job>; 2]>,
    ready: Condvar,
}
use std::sync::atomic::{AtomicUsize, Ordering};
static EPOCH: AtomicUsize = AtomicUsize::new(0);
pub fn epoch() -> usize {
    EPOCH.load(Ordering::Acquire)
}
static QUEUE: OnceLock<Queue> = OnceLock::new();

pub fn submit(history: bool, job: impl FnOnce() + Send + 'static) {
    let queue = QUEUE.get_or_init(|| {
        std::thread::spawn(|| {
            // windows-core retains agile factories across jobs. Tearing down the
            // last apartment during idle can unload the DLL behind their vtables.
            let _apartment = super::ocr::Apartment::enter();
            let mut lane = 0;
            loop {
                let q = QUEUE.wait();
                let mut pending = q.pending.lock().unwrap();
                while pending.iter().all(Option::is_none) {
                    pending = q.ready.wait(pending).unwrap();
                }
                if pending[lane].is_none() {
                    lane = 1 - lane;
                }
                let job = pending[lane].take().unwrap();
                drop(pending);
                lane = 1 - lane;
                job();
            }
        });
        Queue::default()
    });
    queue.pending.lock().unwrap()[history as usize] = Some(Box::new(job));
    queue.ready.notify_one();
}

pub fn invalidate_batch() {
    EPOCH.fetch_add(1, Ordering::Release);
    if let Some(q) = QUEUE.get() {
        q.pending.lock().unwrap()[0] = None;
    }
}
static HISTORY: AtomicUsize = AtomicUsize::new(0);
pub enum Ticket {
    Batch(usize),
    History(usize),
}
impl Ticket {
    pub fn stale(&self) -> bool {
        match *self {
            Self::Batch(v) => epoch() != v,
            Self::History(v) => HISTORY.load(Ordering::Acquire) != v,
        }
    }
}
pub fn invalidate_history() -> Ticket {
    let generation = HISTORY.fetch_add(1, Ordering::AcqRel) + 1;
    if let Some(q) = QUEUE.get() {
        q.pending.lock().unwrap()[1] = None;
    }
    Ticket::History(generation)
}
#[test]
fn ocr_factory_survives_idle_between_worker_jobs() {
    use std::{sync::mpsc, time::Duration};
    use windows::{core::w, Win32::System::LibraryLoader::GetModuleHandleW};
    let (tx, rx) = mpsc::channel();
    let mut first = None;
    for pass in 0..2 {
        let tx = tx.clone();
        submit(true, move || {
            let loaded = || unsafe { GetModuleHandleW(w!("Windows.Media.Ocr.dll")).is_ok() };
            if pass == 1 && !loaded() {
                // Do not dereference the dangling factory to demonstrate the failure.
                tx.send(Err("OCR module unloaded between worker jobs"))
                    .unwrap();
                return;
            }
            let img = crate::capture::CapturedImage {
                width: 320,
                height: 160,
                bgra: vec![255 - pass; 320 * 160 * 4],
            };
            let ok = super::ocr::read(&img).is_ok();
            tx.send(Ok((ok, loaded(), std::thread::current().id())))
                .unwrap();
        });
        let (ok, loaded, id) = rx.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();
        if pass == 0 {
            if !ok || !loaded {
                eprintln!("Windows OCR unavailable, lifecycle check skipped");
                return;
            }
            first = Some(id);
            std::thread::sleep(Duration::from_secs(75));
        } else {
            assert_eq!(first, Some(id));
            assert!(ok && loaded);
        }
    }
}
