//! FT-1913: what the scrubber keeps on the heap once it has scrubbed, on both
//! of its threads. Alone in its binary, so that nothing else is counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use kora_core::scrub::Scrubber;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's pointer and layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

/// It was 95 MB with every pattern run as written, and is about 32 MB.
const MOST: usize = 38 << 20;

#[test]
fn the_scrubber_keeps_little() {
    let part = "curl -u admin:pw1 https://u:p@host.example/x password=x1 bob@example.com \
                Ab3dEf6hIj9lMn2pQr5tUv8x ünïcödé — \u{a0} ";
    let before = LIVE.load(Ordering::Relaxed);
    // a short text and a long one: one thread each
    Scrubber::new().clean(part);
    Scrubber::new().clean(&part.repeat(16 * 1024 / part.len()));
    let kept = LIVE.load(Ordering::Relaxed).saturating_sub(before);
    assert!(kept < MOST, "the scrubber keeps {kept} bytes");
}
