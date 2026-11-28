// SPDX-License-Identifier: MIT
//! A catchable recursion limit for QuickJS on wasm32 (SPEC §5.2: "stack at 512 KiB").
//!
//! Natively, `JS_SetMaxStackSize` makes QuickJS throw `RangeError: Maximum call stack size
//! exceeded` before the thread stack runs out. QuickJS-ng turns that limit off on WASI:
//! `JS_NewRuntime` and `JS_SetMaxStackSize` leave `JSRuntime.stack_limit` at 0 there. Deep
//! recursion then ran the 512 KiB shadow stack (`build.rs`, `--stack-first`) below address 0, an
//! out-of-bounds trap that kills the whole sandbox and that no `try`/`catch` sees, so a plugin
//! could be crash-looped into suspension by data it does not control (deep JSON from a server, a
//! recursive walk over it).
//!
//! The check itself (`js_check_stack_overflow`: frame address below `stack_limit`) is still
//! compiled into every JavaScript call and into the parser and the regexp compiler; only the limit
//! is missing. [`arm`] sets it. `JSRuntime` is private to quickjs.c, so the field is located, not
//! assumed: `JS_SetMaxStackSize` still stores its argument in `stack_size`, which is followed by
//! `stack_top` and `stack_limit` (quickjs.c, `struct JSRuntime`, rquickjs-sys 0.9.0, pinned in
//! Cargo.toml). Two distinct sentinel sizes must each appear in exactly one word, the same one,
//! with every other word of the window unchanged, `stack_top` inside the shadow stack and
//! `stack_limit` still 0; otherwise nothing is written and the runtime logs that recursion is
//! bounded only by the trap. The limit leaves [`MARGIN`] of the shadow stack below it for what runs
//! after the last check: building the `RangeError` and its backtrace, and Rust natives.
//!
//! Recursion inside C functions that keep their frames off the shadow stack (QuickJS's JSON
//! parser) is not seen by this check; the prelude bounds JSON nesting for that (`JSON.parse`).

/// Room kept below the limit on the shadow stack.
pub const MARGIN: usize = 96 * 1024;

/// Turn on QuickJS's stack check for `rt`. Returns the recursion budget in bytes (`Ok(0)` when the
/// platform needs nothing: natively `JS_SetMaxStackSize` already works).
///
/// # Safety
///
/// `rt` must be the live QuickJS runtime of the calling thread, with no JavaScript running.
#[cfg(not(target_os = "wasi"))]
pub unsafe fn arm(_rt: *mut rquickjs::qjs::JSRuntime) -> Result<usize, String> {
    Ok(0)
}

/// Turn on QuickJS's stack check for `rt` (see the module docs). Returns the recursion budget in
/// bytes.
///
/// # Safety
///
/// `rt` must be the live QuickJS runtime of the calling thread, with no JavaScript running.
#[cfg(target_os = "wasi")]
pub unsafe fn arm(rt: *mut rquickjs::qjs::JSRuntime) -> Result<usize, String> {
    use rquickjs::qjs;

    extern "C" {
        // Synthesized by wasm-ld: the bounds of the shadow stack.
        static __stack_low: u8;
        static __stack_high: u8;
    }
    // Words searched from the start of JSRuntime; `stack_size` sits about 30 words in, and the
    // struct is several hundred bytes long, so the window stays inside it.
    const WINDOW: usize = 64;
    const A: u32 = 0x5a5a_1234;
    const B: u32 = 0x3c3c_5678;

    // Only the addresses of the linker-defined symbols are taken; nothing is read through them.
    let (low, high) = (core::ptr::addr_of!(__stack_low) as usize, core::ptr::addr_of!(__stack_high) as usize);
    let here = {
        let probe = 0u8;
        core::ptr::addr_of!(probe) as usize
    };
    if !(low < here && here <= high && high - low > 2 * MARGIN) {
        return Err(format!("unexpected shadow stack {low:#x}..{high:#x} (frame at {here:#x})"));
    }
    let words = rt.cast::<u32>();
    // SAFETY: `rt` is the live runtime, at least WINDOW words long (see above); u32 reads and the
    // single write below stay inside it, on the runtime's only thread.
    let snapshot = || -> [u32; WINDOW] {
        let mut v = [0u32; WINDOW];
        for (i, w) in v.iter_mut().enumerate() {
            *w = unsafe { core::ptr::read_volatile(words.add(i)) };
        }
        v
    };
    unsafe { qjs::JS_SetMaxStackSize(rt, A as _) };
    let a = snapshot();
    unsafe { qjs::JS_SetMaxStackSize(rt, B as _) };
    let b = snapshot();
    let changed: Vec<usize> = (0..WINDOW).filter(|&i| a[i] != b[i]).collect();
    let i = match changed.as_slice() {
        [i] if a[*i] == A && b[*i] == B && *i + 2 < WINDOW => *i,
        _ => return Err(format!("JSRuntime.stack_size not found (changed words {changed:?})")),
    };
    let (top, limit) = (b[i + 1] as usize, b[i + 2]);
    if limit != 0 || !(low < top && top <= high) {
        return Err(format!("JSRuntime layout check failed (stack_top {top:#x}, stack_limit {limit:#x})"));
    }
    let new_limit = low + MARGIN;
    // SAFETY: as above; word i is stack_size, i + 2 is stack_limit.
    unsafe {
        core::ptr::write_volatile(words.add(i), (top - new_limit) as u32);
        core::ptr::write_volatile(words.add(i + 2), new_limit as u32);
    }
    Ok(top - new_limit)
}
