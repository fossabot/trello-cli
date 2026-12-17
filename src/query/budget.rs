//! The heap budget of the query worker process.
//!
//! The binary installs [`BudgetAllocator`] as its global allocator. It only
//! counts until [`limit`] is called, which the query worker does at start;
//! after that, an allocation that would take the heap past the limit writes
//! [`EXCEEDED_MARKER`] to stderr and aborts the worker. The parent process
//! never sets a limit.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Written to stderr just before the worker aborts for exceeding its budget.
pub const EXCEEDED_MARKER: &str = "trello-query-worker: memory limit exceeded";

/// Bytes allowed on the heap; 0 means unlimited.
static LIMIT: AtomicUsize = AtomicUsize::new(0);
/// Bytes currently allocated.
static IN_USE: AtomicUsize = AtomicUsize::new(0);

/// Abort the process once the heap would exceed `bytes`.
pub fn limit(bytes: usize) {
    LIMIT.store(bytes, Ordering::SeqCst);
}

/// The system allocator with a byte count and an optional limit.
pub struct BudgetAllocator;

impl BudgetAllocator {
    fn reserve(size: usize) {
        let used = IN_USE.fetch_add(size, Ordering::Relaxed) + size;
        let limit = LIMIT.load(Ordering::Relaxed);
        if limit != 0 && used > limit {
            exceeded();
        }
    }

    fn release(size: usize) {
        IN_USE.fetch_sub(size, Ordering::Relaxed);
    }
}

#[cold]
fn exceeded() -> ! {
    // Lift the limit so reporting can allocate, then stop at once.
    LIMIT.store(0, Ordering::SeqCst);
    let _ = writeln!(std::io::stderr(), "{EXCEEDED_MARKER}");
    std::process::abort()
}

// SAFETY: every call is forwarded unchanged to `System`; the counters do not
// affect the returned memory.
unsafe impl GlobalAlloc for BudgetAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::reserve(layout.size());
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::reserve(layout.size());
        // SAFETY: as for `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was allocated by `System` with `layout`.
        unsafe { System.dealloc(ptr, layout) };
        Self::release(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size > layout.size() {
            Self::reserve(new_size - layout.size());
        }
        // SAFETY: the caller upholds `GlobalAlloc::realloc`'s contract.
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if new.is_null() {
            if new_size > layout.size() {
                Self::release(new_size - layout.size());
            }
        } else if new_size < layout.size() {
            Self::release(layout.size() - new_size);
        }
        new
    }
}
