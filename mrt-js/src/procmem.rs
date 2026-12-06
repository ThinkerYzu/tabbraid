//! Where this process's memory is (GAPS A16): a counting allocator for the Rust heap, and the
//! process's unique memory split by what each mapping holds.
//!
//! Everything in the process allocates through glibc malloc (SpiderMonkey is built with
//! `--disable-jemalloc`), so the heap in use is Rust's, SpiderMonkey's and the C++ layer's together.
//! The Rust part is counted by `CountingAlloc` when a binary installs it as its global allocator;
//! SpiderMonkey's comes from its own memory report (`Page::memory_detail`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(not(target_os = "macos"))]
unsafe extern "C" {
    fn malloc_usable_size(p: *mut u8) -> usize;
}

#[cfg(target_os = "macos")]
unsafe fn malloc_usable_size(p: *mut u8) -> usize {
    unsafe { libc::malloc_size(p.cast()) }
}

#[cfg(not(target_os = "macos"))]
mod linux;
#[cfg(not(target_os = "macos"))]
pub use linux::{ArenaWalk, arena_walk, split_unique, thread_stack};

static RUST_LIVE: AtomicUsize = AtomicUsize::new(0);

/// System allocator that counts the usable size of every live Rust allocation.
pub struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            RUST_LIVE.fetch_add(unsafe { malloc_usable_size(p) }, Ordering::Relaxed);
        }
        p
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            RUST_LIVE.fetch_add(unsafe { malloc_usable_size(p) }, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        RUST_LIVE.fetch_sub(unsafe { malloc_usable_size(p) }, Ordering::Relaxed);
        unsafe { System.dealloc(p, layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let old = unsafe { malloc_usable_size(p) };
        let q = unsafe { System.realloc(p, layout, new_size) };
        if !q.is_null() {
            RUST_LIVE.fetch_sub(old, Ordering::Relaxed);
            RUST_LIVE.fetch_add(unsafe { malloc_usable_size(q) }, Ordering::Relaxed);
        }
        q
    }
}

/// Bytes of the Rust heap in use (0 unless the binary installed `CountingAlloc`).
pub fn rust_heap() -> usize {
    RUST_LIVE.load(Ordering::Relaxed)
}
