// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-sandbox --precompile --wasm <file> --cache <dir>`: hostd runs this outside any
//! sandbox to compile a module once into `<dir>/<module sha256 prefix>-<engine fingerprint>.cwasm`
//! plus a `.sha256` sidecar. Both are written atomically (temp file, fsync, rename) with mode 0444.
//! An existing pair is reused when the file still matches its sidecar; files of other engine
//! builds are removed. Prints `{"path": …, "compiled": bool, "ms": …}` on stdout.

use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use sha2::{Digest, Sha256};
use wasmtime::Engine;

use super::wasm;
use crate::report::EXIT_INTERNAL;

/// Hash of a file, refusing symlinks.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    f.set_permissions(std::fs::Permissions::from_mode(0o444))?;
    drop(f);
    std::fs::rename(&tmp, dir.join(name))?;
    Ok(())
}

fn check_dir(dir: &Path) -> Result<(), String> {
    let m = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    if !m.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    if m.uid() != uid || m.mode() & 0o022 != 0 {
        return Err(format!("{} must be owned by uid {uid} and not writable by group or others", dir.display()));
    }
    Ok(())
}

/// Run the precompile mode.
pub fn run(wasm_path: &Path, cache: &Path, force: bool) -> i32 {
    match precompile(wasm_path, cache, force) {
        Ok((path, compiled, ms)) => {
            let out = serde_json::json!({ "path": path, "compiled": compiled, "ms": ms });
            println!("{out}");
            0
        }
        Err(e) => wasm::report_error("precompile", &e, EXIT_INTERNAL),
    }
}

fn precompile(wasm_path: &Path, cache: &Path, force: bool) -> Result<(PathBuf, bool, u64), String> {
    check_dir(cache)?;
    let engine = Engine::new(&wasm::engine_config()).map_err(|e| format!("engine: {e:#}"))?;
    let fp = wasm::engine_fingerprint(&engine);
    let bytes = std::fs::read(wasm_path).map_err(|e| format!("{}: {e}", wasm_path.display()))?;
    let module_sha = hex::encode(Sha256::digest(&bytes));
    let name = format!("{}-{fp}.cwasm", &module_sha[..32]);
    let side = format!("{name}.sha256");
    let path = cache.join(&name);
    if !force {
        if let (Ok(h), Ok(s)) = (sha256_file(&path), std::fs::read_to_string(cache.join(&side))) {
            if h == s.trim() {
                return Ok((path, false, 0));
            }
        }
    }
    let t = Instant::now();
    let compiled = engine.precompile_module(&bytes).map_err(|e| format!("{}: {e:#}", wasm_path.display()))?;
    let ms = t.elapsed().as_millis() as u64;
    let hash = hex::encode(Sha256::digest(&compiled));
    let _ = std::fs::remove_file(cache.join(&side));
    write_atomic(cache, &name, &compiled).map_err(|e| format!("{}: {e}", path.display()))?;
    write_atomic(cache, &side, format!("{hash}\n").as_bytes()).map_err(|e| format!("{side}: {e}"))?;
    if let Ok(d) = std::fs::File::open(cache) {
        let _ = d.sync_all();
    }
    // Entries of other engine builds can never load again.
    let suffix = format!("-{fp}.cwasm");
    if let Ok(rd) = std::fs::read_dir(cache) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let stem = n.strip_suffix(".sha256").unwrap_or(&n);
            if stem.ends_with(".cwasm") && !stem.ends_with(&suffix) && !n.starts_with('.') {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok((path, true, ms))
}
