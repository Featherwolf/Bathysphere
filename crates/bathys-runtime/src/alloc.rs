// SPDX-License-Identifier: MIT
//! The QuickJS heap allocator: Rust's global allocator with a hard byte limit.
//!
//! QuickJS's own `JS_SetMemoryLimit` refuses allocations without telling anyone, and the
//! resulting `InternalError: out of memory` can be caught (and ignored) by plugin code. This
//! allocator enforces the limit itself and latches [`oom_hit`], which the event loop and the
//! interrupt handler check: once the heap limit has been hit, the runtime writes a crash line and
//! exits (§5.2 "handle out-of-memory as a clean crash line"), whatever JavaScript did with the
//! error.
//!
//! Each allocation is counted with [`PER_ALLOCATION_OVERHEAD`] on top of its usable size: QuickJS
//! makes millions of small allocations, and without the headers of rquickjs and of the system
//! allocator the real footprint of a heap full of small objects outgrew the sandbox's linear
//! memory before the counter reached the limit, so the next Rust allocation (not QuickJS's) failed
//! and aborted the instance with a trap instead of the clean out-of-memory exit.
//!
//! The runtime is single-threaded and has one QuickJS runtime per process, so the counters are
//! process-wide statics (relaxed atomics, no contention).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rquickjs::allocator::{Allocator, RustAllocator};

static USED: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
static OOM: AtomicBool = AtomicBool::new(false);
static OOM_REQUEST: AtomicUsize = AtomicUsize::new(0);

/// Bytes counted per allocation beyond its usable size: rquickjs's size header (8) plus the
/// system allocator's chunk header and rounding (8 for dlmalloc on wasm32, 8–16 for glibc).
pub const PER_ALLOCATION_OVERHEAD: usize = 16;

/// Bytes currently allocated by QuickJS (usable sizes plus [`PER_ALLOCATION_OVERHEAD`] each).
pub fn used() -> usize {
    USED.load(Ordering::Relaxed)
}

/// Highest [`used`] value so far.
pub fn peak() -> usize {
    PEAK.load(Ordering::Relaxed)
}

/// The limit in bytes.
pub fn limit() -> usize {
    LIMIT.load(Ordering::Relaxed)
}

/// Has an allocation been refused because of the limit (or because the system allocator failed)?
pub fn oom_hit() -> bool {
    OOM.load(Ordering::Relaxed)
}

/// Size of the first refused request.
pub fn oom_request() -> usize {
    OOM_REQUEST.load(Ordering::Relaxed)
}

/// QuickJS allocator with a byte limit.
pub struct LimitedAllocator;

impl LimitedAllocator {
    /// Allocator enforcing `limit` bytes.
    pub fn new(limit: usize) -> LimitedAllocator {
        LIMIT.store(limit, Ordering::Relaxed);
        LimitedAllocator
    }

    #[inline]
    fn reserve(size: usize) -> bool {
        let used = USED.load(Ordering::Relaxed);
        match used.checked_add(size).and_then(|n| n.checked_add(PER_ALLOCATION_OVERHEAD)) {
            Some(n) if n <= LIMIT.load(Ordering::Relaxed) => true,
            _ => {
                Self::refuse(size);
                false
            }
        }
    }

    /// Record that a Rust-side allocation of `size` bytes for the plugin (a native's buffer)
    /// failed: the runtime then ends with the out-of-memory crash line, as for QuickJS's own.
    #[cold]
    pub fn refuse_native(size: usize) {
        Self::refuse(size);
    }

    #[cold]
    fn refuse(size: usize) {
        if !OOM.swap(true, Ordering::Relaxed) {
            OOM_REQUEST.store(size, Ordering::Relaxed);
        }
    }

    #[inline]
    fn account_add(n: usize) {
        let now = USED.fetch_add(n, Ordering::Relaxed) + n;
        PEAK.fetch_max(now, Ordering::Relaxed);
    }
}

// SAFETY: every method forwards to `RustAllocator`, which upholds the trait contract; this type
// only adds bookkeeping and may return null (allowed by the contract) when the limit is reached.
unsafe impl Allocator for LimitedAllocator {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !Self::reserve(size) {
            return std::ptr::null_mut();
        }
        let p = RustAllocator.alloc(size);
        if p.is_null() {
            Self::refuse(size);
        } else {
            // SAFETY: `p` was just returned by RustAllocator.
            Self::account_add(unsafe { RustAllocator::usable_size(p) } + PER_ALLOCATION_OVERHEAD);
        }
        p
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        let Some(total) = count.checked_mul(size) else {
            Self::refuse(usize::MAX);
            return std::ptr::null_mut();
        };
        if !Self::reserve(total) {
            return std::ptr::null_mut();
        }
        let p = RustAllocator.calloc(count, size);
        if p.is_null() {
            Self::refuse(total);
        } else {
            // SAFETY: `p` was just returned by RustAllocator.
            Self::account_add(unsafe { RustAllocator::usable_size(p) } + PER_ALLOCATION_OVERHEAD);
        }
        p
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        // SAFETY: the caller passes a pointer from this allocator, i.e. from RustAllocator.
        let n = unsafe { RustAllocator::usable_size(ptr) } + PER_ALLOCATION_OVERHEAD;
        USED.fetch_sub(n, Ordering::Relaxed);
        // SAFETY: as above.
        unsafe { RustAllocator.dealloc(ptr) }
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        if ptr.is_null() {
            return self.alloc(new_size);
        }
        // SAFETY: the caller passes a pointer from this allocator.
        let old = unsafe { RustAllocator::usable_size(ptr) };
        if new_size > old && !Self::reserve(new_size - old) {
            return std::ptr::null_mut();
        }
        // SAFETY: as above.
        let p = unsafe { RustAllocator.realloc(ptr, new_size) };
        if p.is_null() {
            Self::refuse(new_size);
            return p;
        }
        // SAFETY: `p` was just returned by RustAllocator.
        let new = unsafe { RustAllocator::usable_size(p) };
        if new >= old {
            Self::account_add(new - old);
        } else {
            USED.fetch_sub(old - new, Ordering::Relaxed);
        }
        p
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize {
        // SAFETY: forwarded contract.
        unsafe { RustAllocator::usable_size(ptr) }
    }
}
