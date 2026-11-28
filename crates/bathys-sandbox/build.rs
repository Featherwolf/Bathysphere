// SPDX-License-Identifier: GPL-2.0-or-later
//! For the `bathys-sandbox` binary (feature `exec`): assemble the selftest modules (wat/*.wat)
//! into OUT_DIR so the binary embeds plain wasm and needs no text-format parser at run time, and
//! record the locked wasmtime version for `--version`. The library alone needs nothing here.

fn main() {
    #[cfg(feature = "exec")]
    exec();
}

#[cfg(feature = "exec")]
fn exec() {
    use std::path::PathBuf;
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    for name in ["alloc", "spin"] {
        let src = PathBuf::from("wat").join(format!("{name}.wat"));
        println!("cargo:rerun-if-changed={}", src.display());
        let bytes = wat::parse_file(&src).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
        std::fs::write(out.join(format!("{name}.wasm")), bytes).expect("write wasm");
    }
    let lock = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir")).join("../../Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock.display());
    let version = std::fs::read_to_string(&lock)
        .ok()
        .and_then(|s| {
            let i = s.find("\nname = \"wasmtime\"\n")?;
            let v = s[i..].lines().nth(2)?.strip_prefix("version = \"")?.strip_suffix('"')?.to_owned();
            Some(v)
        })
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=BATHYS_WASMTIME_VERSION={version}");
}
