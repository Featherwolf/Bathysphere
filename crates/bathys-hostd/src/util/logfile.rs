// SPDX-License-Identifier: GPL-2.0-or-later
//! A size-capped log file with one rotation (§2: each log ≤ 1 MiB with one rotation, so at most
//! 2 MiB per log). Used for hostd's own log (`state/logs/hostd.log`); M1 uses the same writer
//! for per-plugin logs.
//!
//! When a write would grow the file past the cap, `<name>` is renamed to `<name>.1` (replacing
//! the previous rotation) and a fresh `<name>` is started. Files are created 0600 and opened
//! without following a symlink at the final component.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// A capped, rotating log file.
#[derive(Debug)]
pub struct RotatingFile {
    path: PathBuf,
    rotated: PathBuf,
    cap: u64,
    file: File,
    size: u64,
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(path)
}

impl RotatingFile {
    /// Open (or create) `path` with a cap of `cap` bytes.
    pub fn open(path: impl Into<PathBuf>, cap: u64) -> io::Result<RotatingFile> {
        let path = path.into();
        let mut rotated = path.clone().into_os_string();
        rotated.push(".1");
        let file = open(&path)?;
        let size = file.metadata()?.len();
        Ok(RotatingFile { rotated: PathBuf::from(rotated), path, cap, file, size })
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        std::fs::rename(&self.path, &self.rotated)?;
        self.file = open(&self.path)?;
        self.size = 0;
        Ok(())
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.size > 0 && self.size + buf.len() as u64 > self.cap {
            self.rotate()?;
        }
        // A single record larger than the cap is cut to the cap.
        let take = buf.len().min(self.cap as usize);
        self.file.write_all(&buf[..take])?;
        self.size += take as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_once_and_caps_both_files() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hostd.log");
        let mut f = RotatingFile::open(&p, 100).unwrap();
        for _ in 0..30 {
            f.write_all(b"0123456789\n").unwrap();
        }
        let cur = std::fs::metadata(&p).unwrap().len();
        let old = std::fs::metadata(d.path().join("hostd.log.1")).unwrap().len();
        assert!(cur <= 100 && old <= 100, "{cur} {old}");
        assert!(!d.path().join("hostd.log.2").exists());
    }

    #[test]
    fn refuses_a_symlinked_log() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("elsewhere");
        std::fs::write(&target, b"").unwrap();
        let p = d.path().join("hostd.log");
        std::os::unix::fs::symlink(&target, &p).unwrap();
        assert!(RotatingFile::open(&p, 100).is_err());
    }
}
