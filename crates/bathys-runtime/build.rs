// SPDX-License-Identifier: MIT
//! Link settings for the shipping wasm build.
//!
//! QuickJS compiles its own stack-depth check out on WASI, so on wasm32 the recursion limit is
//! the linker's shadow stack. Rust's wasm32 targets link with `--stack-first`, which makes an
//! overflow a trap (writes below address 0) instead of silent data corruption; this sets the
//! stack to the same 512 KiB as the native QuickJS limit (SPEC §5.2).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if arch == "wasm32" {
        println!("cargo:rustc-link-arg-bins=-zstack-size=524288");
    }
}
