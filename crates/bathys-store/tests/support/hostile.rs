// SPDX-License-Identifier: GPL-2.0-or-later
//! A hostile catalog mirror for network-attacker tests: it serves a repository directory like
//! `bathys-catalog serve`, except for chosen paths, where it stalls, trickles or never ends.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// What the mirror does for one path.
#[derive(Debug, Clone, Copy)]
pub enum Misbehave {
    /// Accept the request and never answer (no status line).
    Stall,
    /// Send the real headers, then the body one byte every `every`.
    Trickle { every: Duration },
    /// A chunked body of zeros that never ends.
    Endless,
}

/// A running hostile mirror.
pub struct Hostile {
    pub addr: SocketAddr,
    rules: Arc<Mutex<HashMap<String, Misbehave>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Hostile {
    pub async fn spawn(root: &Path) -> Hostile {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let rules: Arc<Mutex<HashMap<String, Misbehave>>> = Arc::default();
        let root = Arc::new(root.to_path_buf());
        let r = rules.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else {
                    continue;
                };
                let (root, rules) = (root.clone(), r.clone());
                tokio::spawn(async move {
                    let _ = handle(&root, &rules, s).await;
                });
            }
        });
        Hostile { addr, rules, task }
    }

    pub fn url(&self) -> String {
        format!("http://{}/", self.addr)
    }

    /// Misbehave for every path ending in `suffix` (e.g. `timestamp.json`, `.bpk`).
    pub fn set(&self, suffix: &str, m: Misbehave) {
        self.rules.lock().unwrap().insert(suffix.to_owned(), m);
    }

    /// Serve every path honestly again.
    pub fn clear(&self) {
        self.rules.lock().unwrap().clear();
    }
}

impl Drop for Hostile {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle(
    root: &Path,
    rules: &Mutex<HashMap<String, Misbehave>>,
    mut s: TcpStream,
) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = s.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf).into_owned();
    let path = head
        .lines()
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .unwrap_or("")
        .to_owned();
    let rule = rules
        .lock()
        .unwrap()
        .iter()
        .find(|(k, _)| path.ends_with(k.as_str()))
        .map(|(_, m)| *m);
    let file = bathys_store::admin::serve::resolve(root, &path);
    match (rule, file) {
        (Some(Misbehave::Stall), _) => {
            tokio::time::sleep(Duration::from_secs(3600)).await;
            Ok(())
        }
        (Some(Misbehave::Endless), _) => {
            s.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            )
            .await?;
            let block = vec![b'0'; 16 * 1024];
            loop {
                s.write_all(format!("{:x}\r\n", block.len()).as_bytes())
                    .await?;
                s.write_all(&block).await?;
                s.write_all(b"\r\n").await?;
            }
        }
        (Some(Misbehave::Trickle { every }), Some(p)) => {
            let body = tokio::fs::read(&p).await?;
            s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
            for b in body {
                s.write_all(&[b]).await?;
                s.flush().await?;
                tokio::time::sleep(every).await;
            }
            s.shutdown().await
        }
        (_, Some(p)) => {
            let body = tokio::fs::read(&p).await?;
            s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
            s.write_all(&body).await?;
            s.shutdown().await
        }
        (_, None) => {
            s.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await?;
            s.shutdown().await
        }
    }
}
