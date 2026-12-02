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

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rquickjs::allocator::{Allocator, RustAllocator};

static USED: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
static OOM: AtomicBool = AtomicBool::new(false);
static OOM_REQUEST: AtomicUsize = AtomicUsize::new(0);
static OOM_NATIVE: AtomicBool = AtomicBool::new(false);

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

/// Was the first refused request a native's buffer outside the QuickJS heap
/// ([`LimitedAllocator::refuse_native`])?
pub fn oom_native() -> bool {
    OOM_NATIVE.load(Ordering::Relaxed)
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
        if !OOM.load(Ordering::Relaxed) {
            OOM_NATIVE.store(true, Ordering::Relaxed);
        }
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

// ---------------------------------------------------------------------------------------------
// Fallible buffers for the natives
// ---------------------------------------------------------------------------------------------

/// A buffer a native needed could not be allocated (`.0` bytes were asked for).
///
/// The natives behind `atob`, `btoa`, `TextDecoder`, `TextEncoder` and `URL` build their buffers
/// with Rust's allocator, outside the QuickJS heap limit but inside the same linear memory. An
/// infallible allocation that fails there aborts the instance (a trap that ends the sandbox), so
/// they reserve with `try_reserve_exact` and report this instead; [`crate::natives`] turns it into
/// the runtime's out-of-memory exit through [`LimitedAllocator::refuse_native`]. Code they do not
/// control (the `url` crate) runs inside [`fatal_on_failure`] instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfMemory(pub usize);

/// An empty `Vec` with room for exactly `n` elements.
pub fn try_vec<T>(n: usize) -> Result<Vec<T>, OutOfMemory> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| OutOfMemory(n.saturating_mul(std::mem::size_of::<T>())))?;
    Ok(v)
}

/// An empty `String` with room for exactly `n` bytes.
pub fn try_string(n: usize) -> Result<String, OutOfMemory> {
    let mut s = String::new();
    s.try_reserve_exact(n).map_err(|_| OutOfMemory(n))?;
    Ok(s)
}

/// Append `s` to `out`, growing it fallibly.
pub fn try_push_str(out: &mut String, s: &str) -> Result<(), OutOfMemory> {
    out.try_reserve(s.len()).map_err(|_| OutOfMemory(out.len().saturating_add(s.len())))?;
    out.push_str(s);
    Ok(())
}

/// Append `b` to `out`, growing it fallibly.
pub fn try_extend(out: &mut Vec<u8>, b: &[u8]) -> Result<(), OutOfMemory> {
    out.try_reserve(b.len()).map_err(|_| OutOfMemory(out.len().saturating_add(b.len())))?;
    out.extend_from_slice(b);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The process's allocator: the out-of-memory exit for code that allocates infallibly
// ---------------------------------------------------------------------------------------------

static FATAL_ON_FAILURE: AtomicBool = AtomicBool::new(false);

/// The runtime binary's global allocator: the system allocator, except that inside
/// [`fatal_on_failure`] an allocation that fails ends the runtime with its out-of-memory exit
/// ([`crate::EXIT_OOM`], `BATHYS-CRASH oom`) instead of returning null to code that would abort the
/// instance on it (a trap). Everywhere else a failure returns null as usual: QuickJS and
/// `try_reserve` handle that themselves.
pub struct ProcessAllocator;

// SAFETY: every method forwards to `System`, which upholds the contract; this type only ends the
// process instead of returning null inside `fatal_on_failure`.
unsafe impl GlobalAlloc for ProcessAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarded contract.
        checked(unsafe { System.alloc(layout) }, layout.size())
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarded contract.
        checked(unsafe { System.alloc_zeroed(layout) }, layout.size())
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded contract.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: forwarded contract.
        checked(unsafe { System.realloc(ptr, layout, new_size) }, new_size)
    }
}

#[inline]
fn checked(p: *mut u8, size: usize) -> *mut u8 {
    if p.is_null() && FATAL_ON_FAILURE.load(Ordering::Relaxed) {
        native_oom_exit(size);
    }
    p
}

/// Write the out-of-memory log and crash lines for a native's buffer of `size` bytes and exit 5.
/// Nothing here allocates: the lines are formatted straight into stdout and stderr. Output still
/// buffered in [`crate::engine::Output`] is lost, as with any crash; it only ever holds whole
/// lines, so stdout is at a line boundary.
#[cold]
fn native_oom_exit(size: usize) -> ! {
    use std::io::Write;
    // A failure while writing these lines returns null (and aborts) instead of coming back here.
    FATAL_ON_FAILURE.store(false, Ordering::Relaxed);
    LimitedAllocator::refuse_native(size);
    let msg = OomMessage { request: size, native: true };
    // The message is ASCII without quotes, backslashes or control characters: valid in a JSON
    // string as it is.
    let _ = writeln!(std::io::stdout(), "{{\"t\":\"log\",\"level\":\"error\",\"msg\":\"runtime: oom: {msg}\"}}");
    let _ = std::io::stdout().flush();
    let _ = writeln!(std::io::stderr(), "BATHYS-CRASH oom {msg}");
    std::process::exit(crate::EXIT_OOM)
}

/// Run `f`, code that allocates infallibly and that the runtime does not control (the `url`
/// crate), so that an allocation failing inside it ends the runtime with its out-of-memory exit
/// rather than aborting the instance. Only the runtime binary installs [`ProcessAllocator`]; in
/// any other program this just runs `f`.
pub fn fatal_on_failure<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            FATAL_ON_FAILURE.store(self.0, Ordering::Relaxed);
        }
    }
    let _restore = Restore(FATAL_ON_FAILURE.swap(true, Ordering::Relaxed));
    f()
}

/// The message of the out-of-memory crash line.
#[derive(Debug, Clone, Copy)]
pub struct OomMessage {
    /// Size of the refused request.
    pub request: usize,
    /// It was a native's buffer outside the QuickJS heap.
    pub native: bool,
}

impl fmt::Display for OomMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.native {
            write!(
                f,
                "out of memory: a buffer of {} bytes outside the QuickJS heap could not be allocated in the sandbox's \
                 linear memory (heap limit {} KiB, peak use {} KiB)",
                self.request,
                limit() / 1024,
                peak() / 1024
            )
        } else {
            write!(
                f,
                "out of memory: the plugin's QuickJS heap reached its limit of {} KiB (a request for {} bytes was \
                 refused; peak use {} KiB)",
                limit() / 1024,
                self.request,
                peak() / 1024
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallible_buffers_report_the_request() {
        assert_eq!(try_vec::<u8>(16).unwrap().capacity(), 16);
        assert_eq!(try_string(16).unwrap().capacity(), 16);
        // More than any address space: refused, reported with the size, nothing aborts.
        assert_eq!(try_vec::<u8>(usize::MAX).unwrap_err(), OutOfMemory(usize::MAX));
        assert_eq!(try_vec::<u32>(usize::MAX / 2).unwrap_err(), OutOfMemory(usize::MAX));
        assert_eq!(try_string(usize::MAX).unwrap_err(), OutOfMemory(usize::MAX));
        let mut s = String::from("ab");
        try_push_str(&mut s, "cd").unwrap();
        assert_eq!(s, "abcd");
        let mut v = b"ab".to_vec();
        try_extend(&mut v, b"cd").unwrap();
        assert_eq!(v, b"abcd");
    }

    #[test]
    fn fatal_on_failure_is_scoped_and_nests() {
        assert!(!FATAL_ON_FAILURE.load(Ordering::Relaxed));
        let inner = fatal_on_failure(|| {
            let outer = FATAL_ON_FAILURE.load(Ordering::Relaxed);
            (
                outer,
                fatal_on_failure(|| FATAL_ON_FAILURE.load(Ordering::Relaxed)),
                FATAL_ON_FAILURE.load(Ordering::Relaxed),
            )
        });
        assert_eq!(inner, (true, true, true));
        assert!(!FATAL_ON_FAILURE.load(Ordering::Relaxed), "restored");
        // Outside it a failed request is an error the caller handles (the test binary does not
        // install ProcessAllocator, so this only checks the flag is off).
        assert!(try_vec::<u8>(usize::MAX).is_err());
    }
}
