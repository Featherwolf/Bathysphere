// SPDX-License-Identifier: GPL-2.0-or-later
//! Bounded, non-blocking reads of small files (sysfs, procfs, os-release, the gamescope
//! environment file, `.cube` LUTs).
//!
//! Every read here goes through [`open_regular`]: the file is opened with `O_NONBLOCK` (so a
//! FIFO or device swapped in for a regular file cannot block the caller), checked with
//! `fstat` to be a regular file (so `/dev/zero` or a FIFO is refused on the descriptor
//! actually read, without a check-then-open race), and then read with a hard size limit.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Limit for small system text files (os-release, sysfs/procfs attributes).
pub(crate) const SMALL_FILE_LIMIT: u64 = 64 * 1024;

/// Open `path` read-only without blocking on FIFOs or devices, and require a regular file.
/// The returned file is switched back to blocking mode (irrelevant for regular files, but
/// the descriptor may be handed to another process).
pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{}: not a regular file", path.display()),
        ));
    }
    let fd = file.as_raw_fd();
    // SAFETY: `fd` is a valid open descriptor owned by `file` for the duration of both calls.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
    Ok(file)
}

/// Read the rest of `file`, failing with `InvalidData` if it holds more than `limit` bytes.
pub(crate) fn read_capped(file: &mut File, limit: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    file.by_ref()
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file larger than {limit} bytes"),
        ));
    }
    Ok(buf)
}

/// Read a small text file: regular files only, at most `limit` bytes, invalid UTF-8
/// replaced with U+FFFD (os-release and sysfs values are byte strings, not guaranteed UTF-8).
pub(crate) fn read_text(path: &Path, limit: u64) -> io::Result<String> {
    let mut f = open_regular(path)?;
    let bytes = read_capped(&mut f, limit)?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn refuses_devices_fifos_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        // A symlink to /dev/zero would otherwise be read forever.
        let zero = dir.path().join("zero");
        symlink("/dev/zero", &zero).unwrap();
        assert_eq!(
            read_text(&zero, SMALL_FILE_LIMIT).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );

        // A FIFO with no writer would block a plain open() forever.
        let fifo = dir.path().join("fifo");
        if Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success())
        {
            let start = Instant::now();
            assert!(read_text(&fifo, SMALL_FILE_LIMIT).is_err());
            assert!(start.elapsed() < Duration::from_secs(2));
        } else {
            eprintln!("SKIP: mkfifo not available");
        }

        let big = dir.path().join("big");
        std::fs::write(&big, vec![b'a'; 100]).unwrap();
        assert_eq!(
            read_text(&big, 99).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(read_text(&big, 100).unwrap().len(), 100);

        // Invalid UTF-8 is replaced, not an error.
        let latin1 = dir.path().join("latin1");
        std::fs::write(&latin1, b"NAME=Caf\xe9\n").unwrap();
        assert_eq!(read_text(&latin1, 100).unwrap(), "NAME=Caf\u{fffd}\n");

        assert_eq!(
            read_text(&dir.path().join("missing"), 10)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        // A directory is not a regular file.
        assert!(read_text(dir.path(), 10).is_err());
    }

    #[test]
    fn descriptor_is_blocking_again() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        std::fs::write(&p, "x").unwrap();
        let f = open_regular(&p).unwrap();
        // SAFETY: valid descriptor owned by `f`.
        let flags = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0);
        assert_eq!(flags & libc::O_NONBLOCK, 0);
    }
}
