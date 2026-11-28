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
    if bytes.len() < 64 || &bytes[..4] != b"\x7fELF" {
        return Err("not an ELF file".into());
    }
    if bytes[4] != 2 || bytes[5] != 1 {
        return Err("not a 64-bit little-endian ELF file".into());
    }
    let u16_at = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]) as usize;
    let u32_at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().expect("4 bytes"));
    let u64_at = |o: usize| u64::from_le_bytes(bytes[o..o + 8].try_into().expect("8 bytes")) as usize;
    let phoff = u64_at(32);
    let phentsize = u16_at(54);
    let phnum = u16_at(56);
    if phentsize < 56 {
        return Err("bad program header size".into());
    }
    for i in 0..phnum {
        let o = phoff.checked_add(i.checked_mul(phentsize).ok_or("overflow")?).ok_or("overflow")?;
        if o.checked_add(56).is_none_or(|end| end > bytes.len()) {
            return Err("truncated program headers".into());
        }
        if u32_at(o) != PT_INTERP {
            continue;
        }
        let off = u64_at(o + 8);
        let size = u64_at(o + 32);
        let s = bytes.get(off..off.checked_add(size).ok_or("overflow")?).ok_or("truncated PT_INTERP")?;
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

type Key = (PathBuf, Option<SystemTime>, u64);
static CACHE: Mutex<Option<HashMap<Key, Vec<PathBuf>>>> = Mutex::new(None);

/// The files to bind read-only (at the same path) so `exec` can start inside bwrap: none for a
/// static executable. Cached per path, size and modification time.
pub fn needed_binds(exec: &Path) -> Result<Vec<PathBuf>, String> {
    let meta = std::fs::metadata(exec).map_err(|e| e.to_string())?;
    let key = (exec.to_path_buf(), meta.modified().ok(), meta.len());
    if let Some(v) = CACHE.lock().expect("elf cache").as_ref().and_then(|m| m.get(&key)) {
        return Ok(v.clone());
    }
    let bytes = std::fs::read(exec).map_err(|e| e.to_string())?;
    let v = match interpreter(&bytes)? {
        None => Vec::new(),
        Some(interp) => {
            let out = std::process::Command::new(&interp)
                .arg("--list")
                .arg(exec)
                .env_clear()
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|e| format!("cannot run {}: {e}", interp.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "{} --list failed: {}",
                    interp.display(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            let mut v = parse_list(&String::from_utf8_lossy(&out.stdout))?;
            if !v.contains(&interp) {
                v.push(interp);
            }
            v
        }
    };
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
