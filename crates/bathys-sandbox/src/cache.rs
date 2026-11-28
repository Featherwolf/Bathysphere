// SPDX-License-Identifier: GPL-2.0-or-later
//! Precompiled module cache (hostd side).
//!
//! hostd compiles each module once with `bathys-sandbox --precompile` (outside any sandbox) into
//! a private cache directory, hashes the result itself and hands the path and hash to every
//! launch ([`crate::SandboxSpec::precompiled`]). The sandbox maps the `.cwasm` read-only and
//! refuses it unless its SHA-256 matches, so it only ever deserializes the exact bytes hostd
//! vetted. A cache entry whose bytes no longer match the sidecar hash the exec wrote is rebuilt.

use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::launch::Precompiled;

/// Why precompiling failed.
#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    /// The cache directory is unusable (not ours, or writable by others).
    #[error("cache directory {0}")]
    Dir(String),
    /// `bathys-sandbox --precompile` failed.
    #[error("precompile failed: {0}")]
    Compile(String),
    /// The file it produced does not verify.
    #[error("precompiled module does not verify: {0}")]
    Verify(String),
    /// I/O error.
    #[error("cache I/O error: {0}")]
    Io(#[from] std::io::Error),
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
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

/// Create (0700) or check the cache directory: ours and not writable by group or others.
pub fn ensure_dir(dir: &Path) -> Result<(), CacheError> {
    if !dir.is_absolute() {
        return Err(CacheError::Dir(format!("{} must be absolute", dir.display())));
    }
    if !dir.exists() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let m = std::fs::symlink_metadata(dir)?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    if !m.is_dir() || m.uid() != uid || m.mode() & 0o022 != 0 {
        return Err(CacheError::Dir(format!(
            "{} must be a directory owned by uid {uid} and not writable by group or others",
            dir.display()
        )));
    }
    Ok(())
}

fn run_exec(exec: &Path, wasm: &Path, dir: &Path, force: bool) -> Result<PathBuf, CacheError> {
    let mut cmd = Command::new(exec);
    cmd.arg("--precompile").arg("--wasm").arg(wasm).arg("--cache").arg(dir);
    if force {
        cmd.arg("--force");
    }
    let out = cmd.env_clear().stdin(Stdio::null()).output()?;
    if !out.status.success() {
        return Err(CacheError::Compile(format!("{}: {}", out.status, String::from_utf8_lossy(&out.stderr).trim())));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| CacheError::Compile(format!("bad output ({e}): {}", String::from_utf8_lossy(&out.stdout))))?;
    let p = v["path"].as_str().ok_or_else(|| CacheError::Compile("no path in output".into()))?;
    Ok(PathBuf::from(p))
}

fn verify(dir: &Path, path: &Path) -> Result<String, CacheError> {
    if path.parent() != Some(dir) {
        return Err(CacheError::Verify(format!("{} is not in {}", path.display(), dir.display())));
    }
    let m = std::fs::symlink_metadata(path)?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    if !m.is_file() || m.uid() != uid || m.mode() & 0o222 != 0 {
        return Err(CacheError::Verify(format!(
            "{} must be a read-only regular file owned by uid {uid}",
            path.display()
        )));
    }
    let hash = sha256_file(path)?;
    let mut side = path.as_os_str().to_owned();
    side.push(".sha256");
    let recorded = std::fs::read_to_string(PathBuf::from(side)).unwrap_or_default();
    if recorded.trim() != hash {
        return Err(CacheError::Verify(format!("{}: contents do not match the recorded hash", path.display())));
    }
    Ok(hash)
}

/// Precompile `wasm` into `cache_dir` with `exec` (reusing a verified entry) and return the file
/// with the hash hostd computed.
pub fn precompile(exec: &Path, wasm: &Path, cache_dir: &Path) -> Result<Precompiled, CacheError> {
    ensure_dir(cache_dir)?;
    let path = run_exec(exec, wasm, cache_dir, false)?;
    match verify(cache_dir, &path) {
        Ok(sha256) => Ok(Precompiled { path, sha256 }),
        Err(_) => {
            let path = run_exec(exec, wasm, cache_dir, true)?;
            let sha256 = verify(cache_dir, &path)?;
            Ok(Precompiled { path, sha256 })
        }
    }
}

/// Remove every cache entry except `keep` (e.g. after an update replaced runtime.wasm).
pub fn prune(cache_dir: &Path, keep: &[&Precompiled]) -> std::io::Result<usize> {
    let mut n = 0;
    for e in std::fs::read_dir(cache_dir)?.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let stem = name.strip_suffix(".sha256").unwrap_or(&name);
        if !stem.ends_with(".cwasm") {
            continue;
        }
        let base = cache_dir.join(stem);
        if keep.iter().any(|k| k.path == base) {
            continue;
        }
        std::fs::remove_file(&p)?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn cache_dir_must_be_private() {
        let d = tempfile::tempdir().unwrap();
        let c = d.path().join("cache");
        ensure_dir(&c).unwrap();
        assert_eq!(std::fs::metadata(&c).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(ensure_dir(&c), Err(CacheError::Dir(_))));
        assert!(ensure_dir(Path::new("relative")).is_err());
    }

    #[test]
    fn verify_checks_sidecar_and_mode() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let f = dir.join("a.cwasm");
        std::fs::write(&f, b"module").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o444)).unwrap();
        let h = hex::encode(Sha256::digest(b"module"));
        std::fs::write(dir.join("a.cwasm.sha256"), format!("{h}\n")).unwrap();
        assert_eq!(verify(dir, &f).unwrap(), h);
        std::fs::write(dir.join("a.cwasm.sha256"), "00\n").unwrap();
        assert!(verify(dir, &f).is_err());
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(dir.join("a.cwasm.sha256"), format!("{h}\n")).unwrap();
        assert!(verify(dir, &f).is_err(), "a writable file is refused");
        assert!(verify(Path::new("/other"), &f).is_err());
        let keep = Precompiled { path: f.clone(), sha256: h };
        std::fs::write(dir.join("b.cwasm"), b"x").unwrap();
        std::fs::write(dir.join("b.cwasm.sha256"), b"x").unwrap();
        std::fs::write(dir.join("unrelated.txt"), b"x").unwrap();
        assert_eq!(prune(dir, &[&keep]).unwrap(), 2);
        assert!(f.exists() && dir.join("a.cwasm.sha256").exists() && dir.join("unrelated.txt").exists());
    }
}
