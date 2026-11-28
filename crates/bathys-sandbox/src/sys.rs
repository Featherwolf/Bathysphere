// SPDX-License-Identifier: GPL-2.0-or-later
//! Small libc wrappers shared by the launcher and the exec.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::time::{Duration, Instant};

/// `LANDLOCK_CREATE_RULESET_VERSION`.
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;

/// The kernel's Landlock ABI: `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`.
/// `None` when Landlock is not built in (`ENOSYS`) or not enabled at boot (`EOPNOTSUPP`).
pub fn landlock_abi() -> Option<u32> {
    // SAFETY: with a NULL attr and size 0 the kernel reads no memory; it only returns the ABI.
    let r = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    u32::try_from(r).ok().filter(|&v| v >= 1)
}

/// The running kernel's release string (`uname -r`).
pub fn kernel_release() -> String {
    // SAFETY: utsname is plain old data; uname fills it.
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer to a utsname.
    if unsafe { libc::uname(&mut u) } != 0 {
        return String::new();
    }
    // SAFETY: the kernel NUL-terminates release.
    let c = unsafe { std::ffi::CStr::from_ptr(u.release.as_ptr()) };
    c.to_string_lossy().into_owned()
}

/// `n` bytes from the kernel CSPRNG.
pub fn random_bytes(n: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    let mut off = 0;
    while off < n {
        // SAFETY: writes at most n - off bytes into buf[off..].
        let r = unsafe { libc::getrandom(buf[off..].as_mut_ptr().cast(), n - off, 0) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        off += r as usize;
    }
    Ok(buf)
}

/// Lowercase hex of `n` random bytes.
pub fn random_hex(n: usize) -> io::Result<String> {
    Ok(hex::encode(random_bytes(n)?))
}

/// Wait until `fd` is readable (or hung up) or `timeout` passes. `Ok(true)` = readable.
pub fn poll_readable(fd: BorrowedFd<'_>, timeout: Option<Duration>) -> io::Result<bool> {
    let deadline = timeout.map(|t| Instant::now() + t);
    loop {
        let ms: libc::c_int = match deadline {
            None => -1,
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                left.as_millis().min(i32::MAX as u128) as libc::c_int
            }
        };
        let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if r > 0 {
            return Ok(true);
        }
        if ms == 0 || deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
    }
}

/// `read(2)` once into `buf`, retrying on `EINTR`.
pub fn read_once(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        // SAFETY: buf is valid for buf.len() bytes.
        let r = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        return Ok(r as usize);
    }
}

/// `write(2)` all of `buf`, retrying on `EINTR` and short writes.
pub fn write_all(fd: RawFd, mut buf: &[u8]) -> io::Result<()> {
    while !buf.is_empty() {
        // SAFETY: buf is valid for buf.len() bytes.
        let r = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if r == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        buf = &buf[r as usize..];
    }
    Ok(())
}

/// Result of [`read_line`].
#[derive(Debug, PartialEq, Eq)]
pub enum LineRead {
    /// A complete line, without its `\n`.
    Line(Vec<u8>),
    /// End of file before a newline; carries the partial bytes.
    Eof(Vec<u8>),
    /// The deadline passed; carries the partial bytes.
    Timeout(Vec<u8>),
    /// The line is longer than the limit.
    TooLong,
}

/// Read one line from `fd` byte by byte (so nothing after the newline is consumed), giving up at
/// `deadline` or after `max` bytes.
pub fn read_line(fd: BorrowedFd<'_>, deadline: Instant, max: usize) -> io::Result<LineRead> {
    let mut out = Vec::new();
    let mut b = [0u8; 1];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if !poll_readable(fd, Some(left))? {
            return Ok(LineRead::Timeout(out));
        }
        match read_once(fd.as_raw_fd(), &mut b)? {
            0 => return Ok(LineRead::Eof(out)),
            _ if b[0] == b'\n' => return Ok(LineRead::Line(out)),
            _ => {
                if out.len() >= max {
                    return Ok(LineRead::TooLong);
                }
                out.push(b[0]);
            }
        }
    }
}

/// Clear `FD_CLOEXEC` on `fd`.
pub fn clear_cloexec(fd: RawFd) -> io::Result<()> {
    // SAFETY: fcntl on an fd number; failure is reported.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: as above.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Parse a kernel release like `6.18.44-fc-v880` into `(major, minor)`.
pub fn parse_kernel_version(release: &str) -> Option<(u32, u32)> {
    let mut it = release.split(|c: char| !c.is_ascii_digit());
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};

    fn pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0; 2];
        // SAFETY: valid array of two ints.
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        // SAFETY: fresh fds owned here.
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    #[test]
    fn read_line_stops_at_newline() {
        let (r, w) = pipe();
        write_all(w.as_raw_fd(), b"first\nsecond").unwrap();
        let d = Instant::now() + Duration::from_secs(5);
        assert_eq!(read_line(r.as_fd(), d, 100).unwrap(), LineRead::Line(b"first".to_vec()));
        drop(w);
        assert_eq!(read_line(r.as_fd(), d, 100).unwrap(), LineRead::Eof(b"second".to_vec()));
    }

    #[test]
    fn read_line_times_out_and_limits() {
        let (r, w) = pipe();
        write_all(w.as_raw_fd(), b"abc").unwrap();
        let d = Instant::now() + Duration::from_millis(50);
        assert_eq!(read_line(r.as_fd(), d, 100).unwrap(), LineRead::Timeout(b"abc".to_vec()));
        write_all(w.as_raw_fd(), b"defgh\n").unwrap();
        let d = Instant::now() + Duration::from_secs(5);
        assert_eq!(read_line(r.as_fd(), d, 4).unwrap(), LineRead::TooLong);
    }

    #[test]
    fn kernel_versions_parse() {
        assert_eq!(parse_kernel_version("6.18.44-fc-v880"), Some((6, 18)));
        assert_eq!(parse_kernel_version("5.13.0"), Some((5, 13)));
        assert_eq!(parse_kernel_version("garbage"), None);
        assert!(parse_kernel_version(&kernel_release()).is_some());
    }

    #[test]
    fn random_hex_has_the_right_length() {
        let a = random_hex(32).unwrap();
        assert_eq!(a.len(), 64);
        assert_ne!(a, random_hex(32).unwrap());
    }
}
