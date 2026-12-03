// SPDX-License-Identifier: GPL-2.0-or-later
//! Which shared libraries the exec needs inside bwrap.
//!
//! The shipping exec is a static `x86_64-unknown-linux-musl` binary: no `PT_INTERP`, nothing to
//! bind. A dynamically linked exec (a glibc development build) gets read-only binds of exactly the
//! objects its dynamic loader resolves (`<PT_INTERP> --list <exec>`, which glibc's and musl's
//! loaders both support and which does not run the program), each at the same path.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

const PT_INTERP: u32 = 3;

/// The `PT_INTERP` path of an ELF64 little-endian file, `None` for a static executable.
pub fn interpreter(bytes: &[u8]) -> Result<Option<PathBuf>, String> {
    interpreter_with(&|off, len| bytes.get(off..off.checked_add(len)?).map(<[u8]>::to_vec))
}

/// [`interpreter`] of the file at `path`, reading only its headers and that path.
pub fn file_interpreter(path: &Path) -> Result<Option<PathBuf>, String> {
    use std::os::unix::fs::FileExt;
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    interpreter_with(&|off, len| {
        let mut b = vec![0; len];
        f.read_exact_at(&mut b, off as u64).ok().map(|_| b)
    })
}

/// `read(offset, len)`: those bytes of the file, `None` past its end.
fn interpreter_with(read: &dyn Fn(usize, usize) -> Option<Vec<u8>>) -> Result<Option<PathBuf>, String> {
    let h = read(0, 64).filter(|h| &h[..4] == b"\x7fELF").ok_or("not an ELF file")?;
    if h[4] != 2 || h[5] != 1 {
        return Err("not a 64-bit little-endian ELF file".into());
    }
    let u16_at = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as usize;
    let u64_at = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes")) as usize;
    let phoff = u64_at(&h, 32);
    let phentsize = u16_at(&h, 54);
    let phnum = u16_at(&h, 56);
    if phentsize < 56 {
        return Err("bad program header size".into());
    }
    for i in 0..phnum {
        let o = phoff.checked_add(i.checked_mul(phentsize).ok_or("overflow")?).ok_or("overflow")?;
        let ph = read(o, 56).ok_or("truncated program headers")?;
        if u32::from_le_bytes(ph[..4].try_into().expect("4 bytes")) != PT_INTERP {
            continue;
        }
        let (off, size) = (u64_at(&ph, 8), u64_at(&ph, 32));
        if size > 4096 {
            return Err("PT_INTERP is longer than a path".into());
        }
        let s = read(off, size).ok_or("truncated PT_INTERP")?;
        let s = s.split(|&b| b == 0).next().unwrap_or(&[]);
        let p = std::str::from_utf8(s).map_err(|_| "PT_INTERP is not UTF-8")?;
        if !p.starts_with('/') {
            return Err(format!("PT_INTERP {p:?} is not absolute"));
        }
        return Ok(Some(PathBuf::from(p)));
    }
    Ok(None)
}

/// Parse the dynamic loader's `--list` output into absolute object paths (the loader included,
/// the vDSO skipped).
pub fn parse_list(out: &str) -> Result<Vec<PathBuf>, String> {
    let mut v = Vec::new();
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("statically linked") {
            continue;
        }
        let path = match line.split_once(" => ") {
            Some((name, rest)) => {
                if rest.trim_start().starts_with("not found") {
                    return Err(format!("{name}: not found"));
                }
                rest.split(" (").next().unwrap_or("").trim()
            }
            None => line.split(" (").next().unwrap_or("").trim(),
        };
        if path.starts_with('/') && !v.iter().any(|p: &PathBuf| p == Path::new(path)) {
            v.push(PathBuf::from(path));
        }
    }
    Ok(v)
}

type Key = (PathBuf, PathBuf, Option<SystemTime>, u64);
static CACHE: Mutex<Option<HashMap<Key, Vec<PathBuf>>>> = Mutex::new(None);

/// The files to bind read-only (at the same path) so `exec` can start inside bwrap: none for a
/// static executable. Cached per path, size and modification time.
pub fn needed_binds(exec: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(match file_interpreter(exec)? {
        None => Vec::new(),
        Some(interp) => {
            let mut v = list(&interp, exec)?;
            if !v.contains(&interp) {
                v.push(interp);
            }
            v
        }
    })
}

/// What `loader --list file` prints for a program or shared object of the host (never a file a
/// package names: that is listed in a sandbox, [`crate::native`]). Cached per loader, path, size
/// and modification time.
pub fn list(loader: &Path, file: &Path) -> Result<Vec<PathBuf>, String> {
    let meta = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let key = (loader.to_path_buf(), file.to_path_buf(), meta.modified().ok(), meta.len());
    if let Some(v) = CACHE.lock().expect("elf cache").as_ref().and_then(|m| m.get(&key)) {
        return Ok(v.clone());
    }
    let out = std::process::Command::new(loader)
        .arg("--list")
        .arg(file)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", loader.display()))?;
    if !out.status.success() {
        return Err(format!("{} --list failed: {}", loader.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v = parse_list(&String::from_utf8_lossy(&out.stdout))?;
    CACHE.lock().expect("elf cache").get_or_insert_with(HashMap::new).insert(key, v.clone());
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glibc_list_output() {
        let out = "\tlinux-vdso.so.1 (0x00007ffc8b5f2000)\n\
                   \tlibgcc_s.so.1 => /lib/x86_64-linux-gnu/libgcc_s.so.1 (0x00007f2a)\n\
                   \tlibc.so.6 => /lib/x86_64-linux-gnu/libc.so.6 (0x00007f2b)\n\
                   \t/lib64/ld-linux-x86-64.so.2 (0x00007f2c)\n";
        assert_eq!(
            parse_list(out).unwrap(),
            vec![
                PathBuf::from("/lib/x86_64-linux-gnu/libgcc_s.so.1"),
                PathBuf::from("/lib/x86_64-linux-gnu/libc.so.6"),
                PathBuf::from("/lib64/ld-linux-x86-64.so.2"),
            ]
        );
        assert!(parse_list("\tlibfoo.so => not found\n").unwrap_err().contains("libfoo.so"));
        assert!(parse_list("\tstatically linked\n").unwrap().is_empty());
    }

    #[test]
    fn rejects_non_elf() {
        assert!(interpreter(b"#!/bin/sh\n").is_err());
        assert!(interpreter(&[0u8; 100]).is_err());
    }

    /// An ELF64 header with one program header, `PT_INTERP` at `off`, `size` bytes long.
    fn elf_with_interp(off: usize, size: usize) -> Vec<u8> {
        let mut b = vec![0u8; off + size];
        b[..6].copy_from_slice(b"\x7fELF\x02\x01");
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&1u16.to_le_bytes());
        b[64..68].copy_from_slice(&PT_INTERP.to_le_bytes());
        b[72..80].copy_from_slice(&(off as u64).to_le_bytes());
        b[96..104].copy_from_slice(&(size as u64).to_le_bytes());
        b
    }

    #[test]
    fn the_interpreter_is_read_where_it_lies() {
        let path = b"/lib64/ld-linux-x86-64.so.2\0";
        let mut far = elf_with_interp(0x1d048, path.len());
        far[0x1d048..].copy_from_slice(path);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("far"), &far).unwrap();
        assert_eq!(
            file_interpreter(&d.path().join("far")).unwrap(),
            Some(PathBuf::from("/lib64/ld-linux-x86-64.so.2"))
        );
        assert_eq!(interpreter(&elf_with_interp(128, 5000)), Err("PT_INTERP is longer than a path".into()));
    }

    #[test]
    fn this_test_binary_is_classified() {
        let exe = std::env::current_exe().unwrap();
        let bytes = std::fs::read(&exe).unwrap();
        let interp = interpreter(&bytes).unwrap();
        let binds = needed_binds(&exe).unwrap();
        match interp {
            None => assert!(binds.is_empty()),
            Some(i) => {
                assert!(binds.contains(&i), "{binds:?}");
                assert!(binds.iter().all(|p| p.is_absolute() && p.exists()), "{binds:?}");
            }
        }
    }
}
