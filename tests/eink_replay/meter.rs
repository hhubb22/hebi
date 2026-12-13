//! Test-binary-only probes. Count live requested heap bytes, not process RSS.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Duration,
};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static MAX_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static JOB: AtomicUsize = AtomicUsize::new(0);
static GROWTH: AtomicUsize = AtomicUsize::new(0);

struct Counted;

#[global_allocator]
static HEAP: Counted = Counted;

// SAFETY: Forward each allocation and its matching pointer/layout to System.
// The instrumentation uses only non-allocating, non-panicking atomic operations.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: The caller supplies the unmodified, valid allocation layout.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let live = LIVE
                .fetch_add(layout.size(), Relaxed)
                .wrapping_add(layout.size());
            PEAK.fetch_max(live, Relaxed);
            if ACTIVE.load(Relaxed) != 0 {
                JOB.fetch_max(live, Relaxed);
            }
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: All pointers handed out above came from System.
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }
}

pub fn reset() {
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    GROWTH.store(0, Relaxed);
    MAX_ACTIVE.store(0, Relaxed);
}

// Admission is synchronous: reject even nested jobs before starting another decode.
pub fn decode<T>(work: impl FnOnce() -> T) -> T {
    let count = ACTIVE.fetch_add(1, Relaxed) + 1;
    assert_eq!(count, 1, "overlapping decode");
    MAX_ACTIVE.fetch_max(count, Relaxed);
    let before = LIVE.load(Relaxed);
    JOB.store(before, Relaxed);
    let result = work();
    GROWTH.fetch_max(JOB.load(Relaxed) - before, Relaxed);
    ACTIVE.fetch_sub(1, Relaxed);
    result
}

pub fn peaks() -> (usize, usize, usize) {
    (
        PEAK.load(Relaxed),
        GROWTH.load(Relaxed),
        MAX_ACTIVE.load(Relaxed),
    )
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub fn cpu() -> Option<Duration> {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, out: *mut Timespec) -> i32;
    }
    const CLOCK_THREAD_CPUTIME_ID: i32 = 3;
    let mut time = Timespec { sec: 0, nsec: 0 };
    // SAFETY: Linux LP64 timespec is two signed longs. The output lives across the call.
    let rc = unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    Some(Duration::new(time.sec as u64, time.nsec as u32))
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
pub fn cpu() -> Option<Duration> {
    None
}

pub fn p95(samples: &mut [Option<Duration>]) -> String {
    samples.sort_unstable();
    samples[(95 * samples.len()).div_ceil(100) - 1]
        .map(|d| format!("{:.3}ms", d.as_secs_f64() * 1e3))
        .unwrap_or_else(|| "unmeasured".into())
}
