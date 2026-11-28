// SPDX-License-Identifier: GPL-2.0-or-later
//! The systemd readiness protocol (`sd_notify(3)`), without libsystemd.
//!
//! `bathys-hostd` runs as `bathysphere-hostd.service` (§2). When systemd sets `NOTIFY_SOCKET`
//! (a `Type=notify` unit), hostd sends `READY=1` once its unix socket listens and `STOPPING=1`
//! when it starts shutting down. With the default `Type=simple` unit the variable is unset and
//! nothing is sent. `main` reads the variable once and removes it from the environment so no
//! child process (overlay, `systemd-run`, bwrap) inherits it.

use std::io;
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;

/// Where to send notifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifySocket {
    /// A filesystem path.
    Path(PathBuf),
    /// A Linux abstract socket (`NOTIFY_SOCKET=@name`).
    Abstract(Vec<u8>),
}

impl NotifySocket {
    /// Parse `NOTIFY_SOCKET`. Only absolute paths and `@abstract` names are accepted.
    pub fn parse(value: &str) -> Option<NotifySocket> {
        if let Some(name) = value.strip_prefix('@') {
            (!name.is_empty()).then(|| NotifySocket::Abstract(name.as_bytes().to_vec()))
        } else if value.starts_with('/') {
            Some(NotifySocket::Path(PathBuf::from(value)))
        } else {
            None
        }
    }

    /// Send one notification (`READY=1`, `STOPPING=1`, `STATUS=…`; lines joined by `\n`).
    pub fn send(&self, state: &str) -> io::Result<()> {
        let sock = UnixDatagram::unbound()?;
        match self {
            NotifySocket::Path(p) => {
                sock.send_to(state.as_bytes(), p)?;
            }
            NotifySocket::Abstract(name) => {
                use std::os::linux::net::SocketAddrExt;
                let addr = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
                sock.send_to_addr(state.as_bytes(), &addr)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_paths_and_abstract_names_only() {
        assert_eq!(NotifySocket::parse("/run/user/1000/n"), Some(NotifySocket::Path("/run/user/1000/n".into())));
        assert_eq!(NotifySocket::parse("@sd"), Some(NotifySocket::Abstract(b"sd".to_vec())));
        assert_eq!(NotifySocket::parse("relative"), None);
        assert_eq!(NotifySocket::parse("@"), None);
    }

    #[test]
    fn send_reaches_a_listening_socket() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("notify");
        let rx = UnixDatagram::bind(&p).unwrap();
        NotifySocket::Path(p).send("READY=1\nSTATUS=listening").unwrap();
        let mut buf = [0u8; 64];
        let n = rx.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"READY=1\nSTATUS=listening");
    }
}
