// SPDX-License-Identifier: GPL-2.0-or-later
//! The report archive (SPEC §10.1): `bathys-report-<kit>-<profile>-<UTC>-<6 hex>.tar.gz` in the
//! reports directory, at most 25 MiB. A plain ustar writer: regular files only, mode 0644,
//! numeric owner 0 with no user or group names (kit v0 packs with `--numeric-owner` for the same
//! reason), one top-level directory named like the archive.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};

/// Why the archive was not written.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    /// I/O.
    #[error("{0}: {1}")]
    Io(String, std::io::Error),
    /// Over 25 MiB.
    #[error("the archive would be {0} bytes, more than 25 MiB")]
    TooBig(u64),
    /// A file name that does not fit ustar or is not a plain relative path.
    #[error("bad file name in the archive: {0}")]
    Name(String),
}

fn header(name: &str, size: u64, mtime: u64) -> Result<[u8; 512], ArchiveError> {
    let mut h = [0u8; 512];
    let (prefix, base) = if name.len() <= 100 {
        ("", name)
    } else {
        let cut = name[..name.len().min(155)].rfind('/').ok_or_else(|| ArchiveError::Name(name.into()))?;
        (&name[..cut], &name[cut + 1..])
    };
    if base.len() > 100 || prefix.len() > 155 {
        return Err(ArchiveError::Name(name.into()));
    }
    h[..base.len()].copy_from_slice(base.as_bytes());
    let oct = |v: u64, w: usize| format!("{v:0w$o}\0", w = w - 1);
    h[100..108].copy_from_slice(oct(0o644, 8).as_bytes());
    h[108..116].copy_from_slice(oct(0, 8).as_bytes());
    h[116..124].copy_from_slice(oct(0, 8).as_bytes());
    h[124..136].copy_from_slice(oct(size, 12).as_bytes());
    h[136..148].copy_from_slice(oct(mtime, 12).as_bytes());
    h[148..156].copy_from_slice(b"        ");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    Ok(h)
}

fn plain(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && rel.split('/').all(|s| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

/// The gzip'd tar of `files` (`(relative path, bytes)`) under `top/`, with `SHA256SUMS` added.
pub fn build(top: &str, files: &[(String, Vec<u8>)], mtime: u64) -> Result<Vec<u8>, ArchiveError> {
    let mut sums = String::new();
    for (n, b) in files {
        if !plain(n) {
            return Err(ArchiveError::Name(n.clone()));
        }
        sums.push_str(&format!("{}  {n}\n", hex::encode(Sha256::digest(b))));
    }
    let mut all: Vec<(String, Vec<u8>)> = files.to_vec();
    all.push(("SHA256SUMS".into(), sums.into_bytes()));
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    let io = |e| ArchiveError::Io("gzip".into(), e);
    for (n, b) in &all {
        let h = header(&format!("{top}/{n}"), b.len() as u64, mtime)?;
        gz.write_all(&h).map_err(io)?;
        gz.write_all(b).map_err(io)?;
        let pad = (512 - b.len() % 512) % 512;
        gz.write_all(&vec![0u8; pad]).map_err(io)?;
    }
    gz.write_all(&[0u8; 1024]).map_err(io)?;
    let out = gz.finish().map_err(io)?;
    if out.len() as u64 > bathys_proto::doctor::MAX_ARCHIVE_BYTES {
        return Err(ArchiveError::TooBig(out.len() as u64));
    }
    Ok(out)
}

/// Write the archive into `dir` (created 0700 if missing) as a new file (never replacing or
/// following anything), mode 0600. Returns its path.
pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, ArchiveError> {
    use std::os::unix::fs::DirBuilderExt;
    if !dir.is_dir() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| ArchiveError::Io(dir.display().to_string(), e))?;
    }
    let path = dir.join(name);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| ArchiveError::Io(path.display().to_string(), e))?;
    if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
        let _ = std::fs::remove_file(&path);
        return Err(ArchiveError::Io(path.display().to_string(), e));
    }
    Ok(path)
}

/// SHA-256 of bytes, lowercase hex.
pub fn sha256_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tar_reads_back_with_system_tar() {
        let files = vec![
            ("report.json".to_owned(), b"{}\n".to_vec()),
            ("measurements/a.csv".to_owned(), b"sample,ms\n1,2\n".to_vec()),
        ];
        let gz = build("bathys-report-x", &files, 1_700_000_000).unwrap();
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "a.tar.gz", &gz).unwrap();
        assert!(write(d.path(), "a.tar.gz", &gz).is_err(), "never replaces");
        if std::path::Path::new("/usr/bin/tar").exists() || std::path::Path::new("/bin/tar").exists() {
            let out = std::process::Command::new("tar").arg("-tzvf").arg(&p).output().unwrap();
            let l = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{l}");
            assert!(
                l.contains("bathys-report-x/report.json")
                    && l.contains("bathys-report-x/SHA256SUMS")
                    && l.contains("0/0"),
                "{l}"
            );
        }
        assert!(build("t", &[("../x".into(), vec![])], 0).is_err());
        assert!(build("t", &[("/x".into(), vec![])], 0).is_err());
    }
}
