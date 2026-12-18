//! Minimal counting global allocator for the performance ledger (std only).
//!
//! Timing passes leave `COUNTING` off so the hot path pays only one relaxed
//! atomic load per allocation. The counted pass enables exact allocation
//! counts, requested bytes and the peak net live-byte delta observed during
//! one workload operation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYTES: AtomicI64 = AtomicI64::new(0);
static PEAK_BYTES: AtomicI64 = AtomicI64::new(0);

pub struct CountingAllocator;

#[inline]
fn counting() -> bool {
    COUNTING.load(Ordering::Relaxed)
}

#[inline]
fn track_alloc(size: usize) {
    ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
    ALLOC_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    let added = size as i64;
    let live = LIVE_BYTES.fetch_add(added, Ordering::Relaxed) + added;
    if live > PEAK_BYTES.load(Ordering::Relaxed) {
        PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
    }
}

#[inline]
fn track_free(size: usize) {
    LIVE_BYTES.fetch_sub(size as i64, Ordering::Relaxed);
}

#[inline]
fn track_realloc(old_size: usize, new_size: usize) {
    ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
    ALLOC_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
    let delta = new_size as i64 - old_size as i64;
    let live = LIVE_BYTES.fetch_add(delta, Ordering::Relaxed) + delta;
    if live > PEAK_BYTES.load(Ordering::Relaxed) {
        PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() && counting() {
            track_alloc(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() && counting() {
            track_alloc(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        if counting() {
            track_free(layout.size());
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() && counting() {
            track_realloc(layout.size(), new_size);
        }
        new_ptr
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AllocStats {
    pub alloc_count: u64,
    pub alloc_bytes: u64,
    pub peak_live_bytes: u64,
}

fn reset_counters() {
    ALLOC_COUNT.store(0, Ordering::Relaxed);
    ALLOC_BYTES.store(0, Ordering::Relaxed);
    LIVE_BYTES.store(0, Ordering::Relaxed);
    PEAK_BYTES.store(0, Ordering::Relaxed);
}

/// Enable allocation counting with fresh counters.
pub fn start() {
    reset_counters();
    COUNTING.store(true, Ordering::SeqCst);
}

/// Disable counting and read the counters for the pass that just ended.
pub fn stop() -> AllocStats {
    COUNTING.store(false, Ordering::SeqCst);
    AllocStats {
        alloc_count: ALLOC_COUNT.load(Ordering::Relaxed),
        alloc_bytes: ALLOC_BYTES.load(Ordering::Relaxed),
        peak_live_bytes: PEAK_BYTES.load(Ordering::Relaxed).max(0) as u64,
    }
}
