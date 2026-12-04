//! Run timing and allocation measurements separately to avoid instrumenting timings.
use liftgate_scheduler::{Config, Policy, Spec, Wheel};
use std::{collections::BTreeMap, hint::black_box, time::Instant};

#[cfg(feature = "bench-alloc")]
mod allocation {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
    };
    struct Counting;
    #[global_allocator]
    static ALLOC: Counting = Counting;
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static BYTES: AtomicUsize = AtomicUsize::new(0);
    static LIVE: AtomicUsize = AtomicUsize::new(0);
    fn add(size: usize) {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size, Relaxed);
        LIVE.fetch_add(size, Relaxed);
    }
    // SAFETY: all layouts, pointers and sizes are forwarded unchanged to System.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            // SAFETY: caller provides a valid nonempty layout.
            let p = unsafe { System.alloc(l) };
            if !p.is_null() {
                add(l.size());
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            LIVE.fetch_sub(l.size(), Relaxed);
            // SAFETY: same allocator and original layout.
            unsafe { System.dealloc(p, l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            // SAFETY: System owns p and the caller guarantees the new size is valid.
            let p = unsafe { System.realloc(p, l, n) };
            if !p.is_null() {
                LIVE.fetch_sub(l.size(), Relaxed);
                add(n);
            }
            p
        }
    }
    pub fn stats() -> (usize, usize, usize) {
        (CALLS.load(Relaxed), BYTES.load(Relaxed), LIVE.load(Relaxed))
    }
}
#[cfg(feature = "bench-alloc")]
use allocation::stats;
#[cfg(not(feature = "bench-alloc"))]
fn stats() -> (usize, usize, usize) {
    (0, 0, 0)
}

fn measure(label: &str, ops: usize, f: impl FnOnce()) {
    let before = stats();
    let t = Instant::now();
    f();
    let elapsed = t.elapsed();
    let after = stats();
    if cfg!(feature = "bench-alloc") {
        println!(
            "{label} calls={} bytes={} live_delta={}",
            after.0 - before.0,
            after.1 - before.1,
            after.2 as i64 - before.2 as i64
        );
    } else {
        println!(
            "{label} ns/op={:.2}",
            elapsed.as_nanos() as f64 / ops as f64
        );
    }
}

fn suite(n: usize) {
    println!("jobs={n}");
    let start = stats().2;
    let mut config = Config::new(BTreeMap::from([("quota".into(), Policy::every(86400, 0))]));
    config.concurrency = 8;
    let mut w = Wheel::new(config).unwrap();
    let specs = (0..n)
        .map(|i| {
            (
                format!("quota/codex-instance-{i:08}"),
                Spec {
                    group: "quota".into(),
                    revision: "12345678abcdef".into(),
                    initial_secs: None,
                },
            )
        })
        .collect();
    measure("register", n, || w.reconcile(black_box(specs), 0));
    if cfg!(feature = "bench-alloc") {
        println!("registered_live={}", stats().2 - start);
    }
    measure("distant_tick", 4096, || {
        for tick in 1..=4096 {
            assert!(black_box(w.advance(tick * 1000)).is_empty());
        }
    });
    let day = 86_400_000;
    for round in 1..=2 {
        measure(if round == 1 { "burst" } else { "repeat" }, n, || {
            let mut count = 0;
            loop {
                let runs = w.advance(round * day);
                if runs.is_empty() {
                    break;
                }
                for run in runs {
                    count += 1;
                    w.finish(black_box(run), "ok", round * day);
                }
            }
            assert_eq!(count, n);
        });
    }
    let active = w.advance(3 * day);
    measure("remove_queued", n, || w.reconcile(BTreeMap::new(), 3 * day));
    for run in active {
        w.finish(run, "ok", 3 * day);
    }
    if cfg!(feature = "bench-alloc") {
        println!("removed_live={}", stats().2 - start);
    }
}
fn main() {
    for _ in 0..if cfg!(feature = "bench-alloc") { 1 } else { 7 } {
        for n in [8, 1024, 8192] {
            suite(n)
        }
    }
}
