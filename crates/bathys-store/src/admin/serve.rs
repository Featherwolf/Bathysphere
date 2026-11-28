// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-catalog serve`: a minimal static HTTP/1.1 server for a catalog directory, for tests
//! and local development (`catalogUrl` `http://127.0.0.1:<port>/`). It serves only
//! `metadata/` and `targets/` below the repository, GET and HEAD only, one request per
//! connection, no directory listings, no symlinks.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A running server; dropping it (or [`ServeHandle::stop`]) stops accepting connections.
#[derive(Debug)]
pub struct ServeHandle {
    /// The bound address.
    pub addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl ServeHandle {
    /// `http://<addr>/`.
    pub fn url(&self) -> String {
        format!("http://{}/", self.addr)
    }

    /// Stop the server.
    pub fn stop(self) {
        self.task.abort();
    }
}

impl Drop for ServeHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Map a request path to a file under `root`, or `None`.
pub fn resolve(root: &Path, path: &str) -> Option<PathBuf> {
    let path = path.split(['?', '#']).next()?;
    let rel = path.strip_prefix('/')?;
    let mut segs = rel.split('/');
    let top = segs.next()?;
    if top != "metadata" && top != "targets" {
        return None;
    }
    let mut p = root.join(top);
    for s in segs {
        if s.is_empty()
            || s == "."
            || s == ".."
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
        {
            return None;
        }
        p.push(s);
    }
    let md = std::fs::symlink_metadata(&p).ok()?;
    md.is_file().then_some(p)
}

async fn handle(root: Arc<PathBuf>, mut s: TcpStream) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = s.read(&mut chunk).await?;
        if n == 0 || buf.len() > 16 * 1024 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf);
    let line = head.lines().next().unwrap_or("");
    let mut parts = line.split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let respond = |code: &str, len: usize| {
        format!("HTTP/1.1 {code}\r\nContent-Length: {len}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n")
    };
    if method != "GET" && method != "HEAD" {
        s.write_all(respond("405 Method Not Allowed", 0).as_bytes())
            .await?;
        return s.shutdown().await;
    }
    match resolve(&root, target) {
        Some(p) => {
            let body = tokio::fs::read(&p).await?;
            s.write_all(respond("200 OK", body.len()).as_bytes())
                .await?;
            if method == "GET" {
                s.write_all(&body).await?;
            }
        }
        None => s.write_all(respond("404 Not Found", 0).as_bytes()).await?,
    }
    s.shutdown().await
}

/// Serve `root` on `addr` (use port 0 for a free port) until the handle is dropped.
pub async fn spawn(root: &Path, addr: SocketAddr) -> std::io::Result<ServeHandle> {
    let listener = TcpListener::bind(addr).await?;
    let addr = listener.local_addr()?;
    let root = Arc::new(root.to_path_buf());
    let task = tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else {
                continue;
            };
            let root = root.clone();
            tokio::spawn(async move {
                let _ = handle(root, s).await;
            });
        }
    });
    Ok(ServeHandle { addr, task })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_mapping() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("metadata")).unwrap();
        std::fs::write(d.path().join("metadata/root.json"), b"{}").unwrap();
        std::fs::write(d.path().join("secret.pem"), b"k").unwrap();
        assert!(resolve(d.path(), "/metadata/root.json").is_some());
        assert!(resolve(d.path(), "/metadata/root.json?x=1").is_some());
        for bad in [
            "/secret.pem",
            "/metadata/../secret.pem",
            "/metadata//root.json",
            "metadata/root.json",
            "/metadata/",
            "/targets/%2e%2e/secret.pem",
            "/metadata/nope.json",
        ] {
            assert!(resolve(d.path(), bad).is_none(), "{bad}");
        }
        std::os::unix::fs::symlink(
            d.path().join("secret.pem"),
            d.path().join("metadata/link.json"),
        )
        .unwrap();
        assert!(
            resolve(d.path(), "/metadata/link.json").is_none(),
            "no symlinks"
        );
    }
}
