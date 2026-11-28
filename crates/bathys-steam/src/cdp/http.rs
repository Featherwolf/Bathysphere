// SPDX-License-Identifier: GPL-2.0-or-later
//! A minimal HTTP/1.1 GET client for the DevTools endpoint on loopback (`/json`).
//!
//! It supports exactly what Chromium/CEF's DevTools HTTP handler sends: a status line, headers,
//! and a body delimited by `Content-Length`, `Transfer-Encoding: chunked`, or connection close.
//! Sizes are bounded and the whole exchange runs under one timeout.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::CdpError;

const MAX_HEADER: usize = 64 * 1024;

/// A parsed response.
#[derive(Debug)]
pub(crate) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

enum Framing {
    Length(usize),
    Chunked,
    Close,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Decode a complete chunked body. `Ok(None)` if more data is needed.
fn decode_chunked(mut data: &[u8], max_body: usize) -> Result<Option<Vec<u8>>, CdpError> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = find(data, b"\r\n") else { return Ok(None) };
        let line = std::str::from_utf8(&data[..eol]).map_err(|_| CdpError::InvalidResponse("bad chunk size".into()))?;
        let size_str = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| CdpError::InvalidResponse(format!("bad chunk size {size_str:?}")))?;
        data = &data[eol + 2..];
        if size == 0 {
            return Ok(Some(out));
        }
        // `size` comes from the peer: compare without arithmetic that could overflow. After this
        // check `size <= max_body`, so `size + 2` below cannot overflow either.
        if size > max_body.saturating_sub(out.len()) {
            return Err(CdpError::InvalidResponse(format!("body larger than {max_body} bytes")));
        }
        if data.len() < size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&data[..size]);
        if &data[size..size + 2] != b"\r\n" {
            return Err(CdpError::InvalidResponse("missing CRLF after chunk".into()));
        }
        data = &data[size + 2..];
    }
}

async fn get_inner(host: &str, port: u16, path: &str, max_body: usize) -> Result<Response, CdpError> {
    let endpoint = format!("{host}:{port}");
    let unreachable = |e: std::io::Error| CdpError::Unreachable { endpoint: endpoint.clone(), message: e.to_string() };
    let mut stream = TcpStream::connect((host, port)).await.map_err(unreachable)?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: application/json\r\nConnection: close\r\nUser-Agent: bathysphere\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await.map_err(unreachable)?;

    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEADER {
            return Err(CdpError::InvalidResponse("response header too large".into()));
        }
        let n = stream.read(&mut chunk).await.map_err(unreachable)?;
        if n == 0 {
            return Err(CdpError::InvalidResponse("connection closed before the response header".into()));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(CdpError::InvalidResponse(format!("bad status line {status_line:?}")));
    }
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| CdpError::InvalidResponse(format!("bad status line {status_line:?}")))?;
    let mut framing = Framing::Close;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name.eq_ignore_ascii_case("transfer-encoding") && value.to_ascii_lowercase().contains("chunked") {
            framing = Framing::Chunked;
        } else if name.eq_ignore_ascii_case("content-length") && !matches!(framing, Framing::Chunked) {
            let n: usize =
                value.parse().map_err(|_| CdpError::InvalidResponse(format!("bad Content-Length {value:?}")))?;
            if n > max_body {
                return Err(CdpError::InvalidResponse(format!("body larger than {max_body} bytes")));
            }
            framing = Framing::Length(n);
        }
    }
    let mut body = buf.split_off(header_end + 4);
    loop {
        match framing {
            Framing::Length(n) if body.len() >= n => {
                body.truncate(n);
                return Ok(Response { status, body });
            }
            Framing::Chunked => {
                if let Some(decoded) = decode_chunked(&body, max_body)? {
                    return Ok(Response { status, body: decoded });
                }
            }
            _ => {}
        }
        if body.len() > max_body + 64 * 1024 {
            return Err(CdpError::InvalidResponse(format!("body larger than {max_body} bytes")));
        }
        let n = stream.read(&mut chunk).await.map_err(unreachable)?;
        if n == 0 {
            return match framing {
                Framing::Close if body.len() <= max_body => Ok(Response { status, body }),
                Framing::Close => Err(CdpError::InvalidResponse(format!("body larger than {max_body} bytes"))),
                _ => Err(CdpError::InvalidResponse("connection closed before the end of the body".into())),
            };
        }
        body.extend_from_slice(&chunk[..n]);
    }
}

/// `GET http://host:port<path>` with an overall timeout.
pub(crate) async fn get(
    host: &str,
    port: u16,
    path: &str,
    timeout: Duration,
    max_body: usize,
) -> Result<Response, CdpError> {
    match tokio::time::timeout(timeout, get_inner(host, port, path, max_body)).await {
        Ok(r) => r,
        Err(_) => Err(CdpError::Timeout(format!("GET http://{host}:{port}{path}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn serve_once(response: &'static [u8]) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req).await;
            for piece in response.chunks(7) {
                s.write_all(piece).await.unwrap();
                tokio::task::yield_now().await;
            }
            // Keep the connection open for Content-Length/chunked framing to be exercised.
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        port
    }

    #[tokio::test]
    async fn content_length() {
        let port =
            serve_once(b"HTTP/1.1 200 OK\r\nContent-Length:5\r\nContent-Type:application/json\r\n\r\n[1,2]").await;
        let r = get("127.0.0.1", port, "/json", Duration::from_secs(2), 1024).await.unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, b"[1,2]".as_slice()));
    }

    #[tokio::test]
    async fn chunked() {
        let port =
            serve_once(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n[1,\r\n2;ext=1\r\n2]\r\n0\r\n\r\n")
                .await;
        let r = get("127.0.0.1", port, "/json", Duration::from_secs(2), 1024).await.unwrap();
        assert_eq!(r.body, b"[1,2]");
    }

    #[tokio::test]
    async fn limits_and_errors() {
        let port = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\n\r\n").await;
        let e = get("127.0.0.1", port, "/json", Duration::from_secs(2), 1024).await.unwrap_err();
        assert!(matches!(e, CdpError::InvalidResponse(_)), "{e:?}");
        let port = serve_once(b"garbage\r\n\r\n").await;
        assert!(matches!(
            get("127.0.0.1", port, "/", Duration::from_secs(2), 1024).await,
            Err(CdpError::InvalidResponse(_))
        ));
        // A closed port.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert!(matches!(
            get("127.0.0.1", port, "/", Duration::from_secs(2), 1024).await,
            Err(CdpError::Unreachable { .. })
        ));
    }
}
