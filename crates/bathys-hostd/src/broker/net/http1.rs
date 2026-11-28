// SPDX-License-Identifier: GPL-2.0-or-later
//! A strict, bounded HTTP/1.1 client exchange for `net.fetch` and remote media: one request
//! per connection (`Connection: close`), no redirects, no cookies, no keep-alive.
//!
//! Response heads are parsed with `httparse` (at most [`MAX_HEAD_BYTES`] and
//! [`MAX_HEADERS`]); `1xx` heads before the final one are skipped (`101` is refused). Body
//! framing follows RFC 9112 §6.3: none for `HEAD`, `1xx`, `204` and `304`; `chunked` when it is
//! the final transfer coding (another final coding reads until close); else a `Content-Length`
//! whose values all agree; else until close. A body that ends early is an error, never a
//! truncated success. Chunk-size lines, trailers and the raw body are bounded.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::types::RpcError;

/// Largest response head (status line and headers).
pub const MAX_HEAD_BYTES: usize = 64 * 1024;
/// Most response headers.
pub const MAX_HEADERS: usize = 128;
/// Largest chunk-size line.
const MAX_CHUNK_LINE: usize = 1024;
/// Largest trailer section.
const MAX_TRAILERS: usize = 64 * 1024;
const READ_CHUNK: usize = 16 * 1024;

/// What went wrong in the exchange.
#[derive(Debug)]
pub enum HttpError {
    /// The connection failed.
    Io(std::io::Error),
    /// The server's response is not valid HTTP/1.1.
    Malformed(&'static str),
    /// The raw body exceeded its bound.
    TooLarge,
    /// The body consumer refused (its error is passed through).
    Sink(RpcError),
}

impl From<std::io::Error> for HttpError {
    fn from(e: std::io::Error) -> HttpError {
        HttpError::Io(e)
    }
}

/// A final response head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// Status code.
    pub status: u16,
    /// Headers in order, names lowercased, values as bytes.
    pub headers: Vec<(String, Vec<u8>)>,
}

impl Head {
    fn values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.headers.iter().filter(move |(n, _)| n == name).map(|(_, v)| v.as_slice())
    }
}

/// How the body is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// No body.
    None,
    /// Exactly this many bytes.
    Length(u64),
    /// Chunked transfer coding.
    Chunked,
    /// Until the server closes the connection.
    Close,
}

/// Write the request: head, then the body. `headers` must already be valid header lines (names
/// RFC 9110 tokens, values visible ASCII, space and tab).
pub async fn write_request<W: AsyncWrite + Unpin>(
    w: &mut W,
    method: &str,
    target: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!("{method} {target} HTTP/1.1\r\n");
    for (k, v) in headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    w.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        w.write_all(body).await?;
    }
    w.flush().await
}

/// The body framing of `head` for a request with method `method`.
pub fn framing(head: &Head, method: &str) -> Result<Framing, HttpError> {
    if method == "HEAD" || (100..200).contains(&head.status) || head.status == 204 || head.status == 304 {
        return Ok(Framing::None);
    }
    let mut te: Vec<String> = Vec::new();
    for v in head.values("transfer-encoding") {
        let s = std::str::from_utf8(v).map_err(|_| HttpError::Malformed("invalid transfer-encoding"))?;
        te.extend(s.split(',').map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()));
    }
    if !te.is_empty() {
        return Ok(if te.last().map(String::as_str) == Some("chunked") { Framing::Chunked } else { Framing::Close });
    }
    let mut len: Option<u64> = None;
    for v in head.values("content-length") {
        let s = std::str::from_utf8(v).map_err(|_| HttpError::Malformed("invalid content-length"))?;
        for part in s.split(',') {
            let part = part.trim();
            if part.is_empty() || part.len() > 19 || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(HttpError::Malformed("invalid content-length"));
            }
            let n: u64 = part.parse().map_err(|_| HttpError::Malformed("invalid content-length"))?;
            if len.is_some_and(|l| l != n) {
                return Err(HttpError::Malformed("conflicting content-length values"));
            }
            len = Some(n);
        }
    }
    Ok(len.map_or(Framing::Close, Framing::Length))
}

/// A buffered reader over the connection.
pub struct Reader<R> {
    io: R,
    buf: Vec<u8>,
    start: usize,
    eof: bool,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    /// Read from `io`.
    pub fn new(io: R) -> Reader<R> {
        Reader { io, buf: Vec::with_capacity(READ_CHUNK), start: 0, eof: false }
    }

    fn pending(&self) -> &[u8] {
        &self.buf[self.start..]
    }

    fn consume(&mut self, n: usize) {
        self.start += n;
        if self.start == self.buf.len() {
            self.buf.clear();
            self.start = 0;
        } else if self.start > READ_CHUNK * 4 {
            self.buf.drain(..self.start);
            self.start = 0;
        }
    }

    /// Read more bytes; `false` at end of stream. A TLS peer that closes without
    /// `close_notify` reads as end of stream; callers decide whether that is premature.
    async fn fill(&mut self) -> Result<bool, HttpError> {
        if self.eof {
            return Ok(false);
        }
        let old = self.buf.len();
        self.buf.resize(old + READ_CHUNK, 0);
        let r = self.io.read(&mut self.buf[old..]).await;
        match r {
            Ok(0) => {
                self.buf.truncate(old);
                self.eof = true;
                Ok(false)
            }
            Ok(n) => {
                self.buf.truncate(old + n);
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                self.buf.truncate(old);
                self.eof = true;
                Ok(false)
            }
            Err(e) => {
                self.buf.truncate(old);
                Err(HttpError::Io(e))
            }
        }
    }

    /// The final response head (informational `1xx` heads are skipped).
    pub async fn read_head(&mut self) -> Result<Head, HttpError> {
        loop {
            let head = loop {
                let mut hs = [httparse::EMPTY_HEADER; MAX_HEADERS];
                let mut resp = httparse::Response::new(&mut hs);
                match resp.parse(self.pending()) {
                    Ok(httparse::Status::Complete(n)) => {
                        if resp.version != Some(1) {
                            return Err(HttpError::Malformed("not an HTTP/1.1 response"));
                        }
                        let status = resp.code.ok_or(HttpError::Malformed("no status code"))?;
                        let headers =
                            resp.headers.iter().map(|h| (h.name.to_ascii_lowercase(), h.value.to_vec())).collect();
                        self.consume(n);
                        break Head { status, headers };
                    }
                    Ok(httparse::Status::Partial) => {
                        if self.pending().len() > MAX_HEAD_BYTES {
                            return Err(HttpError::Malformed("the response head is too large"));
                        }
                        if !self.fill().await? {
                            return Err(HttpError::Malformed("the connection closed before a response"));
                        }
                    }
                    Err(httparse::Error::TooManyHeaders) => {
                        return Err(HttpError::Malformed("too many response headers"))
                    }
                    Err(_) => return Err(HttpError::Malformed("invalid response head")),
                }
            };
            if head.status < 100 || head.status > 999 {
                return Err(HttpError::Malformed("invalid status code"));
            }
            if head.status == 101 {
                return Err(HttpError::Malformed("protocol switch refused"));
            }
            if (100..200).contains(&head.status) {
                continue;
            }
            return Ok(head);
        }
    }

    /// Read one line (without its `\n` and any `\r`), at most `max` bytes.
    async fn read_line(&mut self, max: usize) -> Result<Vec<u8>, HttpError> {
        loop {
            if let Some(i) = self.pending().iter().position(|&b| b == b'\n') {
                let mut line = self.pending()[..i].to_vec();
                self.consume(i + 1);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(line);
            }
            if self.pending().len() > max {
                return Err(HttpError::Malformed("a chunk line is too long"));
            }
            if !self.fill().await? {
                return Err(HttpError::Malformed("the connection closed before the response ended"));
            }
        }
    }

    /// Hand up to `n` body bytes to `sink` (all of them unless the stream ends: `false`).
    async fn pass(
        &mut self,
        mut n: u64,
        sink: &mut (dyn FnMut(&[u8]) -> Result<(), RpcError> + Send),
    ) -> Result<bool, HttpError> {
        while n > 0 {
            if self.pending().is_empty() && !self.fill().await? {
                return Ok(false);
            }
            let take = (self.pending().len() as u64).min(n) as usize;
            sink(&self.pending()[..take]).map_err(HttpError::Sink)?;
            self.consume(take);
            n -= take as u64;
        }
        Ok(true)
    }

    /// Read the body with `framing`, handing raw (still content-coded) bytes to `sink`; at
    /// most `max_raw` bytes.
    pub async fn read_body(
        &mut self,
        framing: Framing,
        max_raw: u64,
        sink: &mut (dyn FnMut(&[u8]) -> Result<(), RpcError> + Send),
    ) -> Result<(), HttpError> {
        match framing {
            Framing::None => Ok(()),
            Framing::Length(n) => {
                if n > max_raw {
                    return Err(HttpError::TooLarge);
                }
                if self.pass(n, sink).await? {
                    Ok(())
                } else {
                    Err(HttpError::Malformed("the connection closed before the response ended"))
                }
            }
            Framing::Close => {
                let mut total = 0u64;
                loop {
                    if self.pending().is_empty() && !self.fill().await? {
                        return Ok(());
                    }
                    let n = self.pending().len();
                    total += n as u64;
                    if total > max_raw {
                        return Err(HttpError::TooLarge);
                    }
                    sink(self.pending()).map_err(HttpError::Sink)?;
                    self.consume(n);
                }
            }
            Framing::Chunked => {
                let mut total = 0u64;
                loop {
                    let line = self.read_line(MAX_CHUNK_LINE).await?;
                    let size_part = line.split(|&b| b == b';').next().unwrap_or_default();
                    let size_txt =
                        std::str::from_utf8(size_part).map_err(|_| HttpError::Malformed("invalid chunk size"))?;
                    let size_txt = size_txt.trim_matches([' ', '\t']);
                    if size_txt.is_empty() || size_txt.len() > 16 || !size_txt.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(HttpError::Malformed("invalid chunk size"));
                    }
                    let size =
                        u64::from_str_radix(size_txt, 16).map_err(|_| HttpError::Malformed("invalid chunk size"))?;
                    if size == 0 {
                        let mut trailers = 0usize;
                        loop {
                            let t = self.read_line(MAX_TRAILERS).await?;
                            if t.is_empty() {
                                return Ok(());
                            }
                            trailers += t.len() + 2;
                            if trailers > MAX_TRAILERS {
                                return Err(HttpError::Malformed("the trailers are too large"));
                            }
                        }
                    }
                    total = total.saturating_add(size);
                    if total > max_raw {
                        return Err(HttpError::TooLarge);
                    }
                    if !self.pass(size, sink).await? {
                        return Err(HttpError::Malformed("the connection closed before the response ended"));
                    }
                    if !self.read_line(2).await?.is_empty() {
                        return Err(HttpError::Malformed("a chunk is longer than its size"));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn exchange(raw: &[u8], method: &str, max: u64) -> Result<(Head, Vec<u8>), HttpError> {
        let mut r = Reader::new(raw);
        let head = r.read_head().await?;
        let f = framing(&head, method)?;
        let mut body = Vec::new();
        r.read_body(f, max, &mut |c: &[u8]| {
            body.extend_from_slice(c);
            Ok(())
        })
        .await?;
        Ok((head, body))
    }

    #[tokio::test]
    async fn framings() {
        let (h, b) =
            exchange(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-A: 1\r\nx-a: 2\r\n\r\nhelloEXTRA", "GET", 100)
                .await
                .unwrap();
        assert_eq!(h.status, 200);
        assert_eq!(b, b"hello");
        assert_eq!(h.headers.iter().filter(|(n, _)| n == "x-a").count(), 2);
        let (_, b) = exchange(
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n5;ext=1\r\nhello\r\n6\r\n world\r\n0\r\nT: x\r\n\r\n",
            "GET",
            100,
        )
        .await
        .unwrap();
        assert_eq!(b, b"hello world");
        let (_, b) = exchange(b"HTTP/1.1 200 OK\r\n\r\nuntil close", "GET", 100).await.unwrap();
        assert_eq!(b, b"until close");
        let (_, b) = exchange(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n", "HEAD", 100).await.unwrap();
        assert!(b.is_empty());
        let (h, b) = exchange(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 5\r\n\r\n", "GET", 100).await.unwrap();
        assert_eq!((h.status, b.len()), (304, 0));
        let (h, _) = exchange(
            b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/\r\nContent-Length: 0\r\n\r\n",
            "GET",
            100,
        )
        .await
        .unwrap();
        assert_eq!(h.status, 302);
    }

    #[tokio::test]
    async fn malformed_and_oversized_responses_fail() {
        for raw in [
            &b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort"[..],
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello!",
            b"HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhelloXX\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n",
            b"HTTP/1.1 101 Switching Protocols\r\n\r\n",
            b"HTTP/1.0 200 OK\r\n\r\n",
            b"SSH-2.0-OpenSSH\r\n\r\n",
            b"HTTP/1.1 200 OK\r\n",
            b"",
        ] {
            assert!(exchange(raw, "GET", 100).await.is_err(), "{}", String::from_utf8_lossy(raw));
        }
        let mut big = b"HTTP/1.1 200 OK\r\n".to_vec();
        for i in 0..200 {
            big.extend_from_slice(format!("X-{i}: v\r\n").as_bytes());
        }
        big.extend_from_slice(b"\r\n");
        assert!(matches!(exchange(&big, "GET", 100).await, Err(HttpError::Malformed(_))));
        let mut huge = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
        huge.extend(std::iter::repeat_n(b'a', MAX_HEAD_BYTES + 10));
        assert!(matches!(exchange(&huge, "GET", 100).await, Err(HttpError::Malformed(_))));
        assert!(matches!(
            exchange(b"HTTP/1.1 200 OK\r\nContent-Length: 101\r\n\r\n", "GET", 100).await,
            Err(HttpError::TooLarge)
        ));
        let close = [&b"HTTP/1.1 200 OK\r\n\r\n"[..], &[b'x'; 101][..]].concat();
        assert!(matches!(exchange(&close, "GET", 100).await, Err(HttpError::TooLarge)));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n40\r\n";
        assert!(matches!(exchange(chunked, "GET", 63).await, Err(HttpError::TooLarge)));
        let chunk_size = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffffff\r\n";
        assert!(matches!(exchange(chunk_size, "GET", 100).await, Err(HttpError::Malformed(_))));
    }

    #[tokio::test]
    async fn requests_are_written_verbatim() {
        let mut out = Vec::new();
        write_request(&mut out, "POST", "/a?b=1", &[("Host".into(), "api.example.com".into())], b"{}").await.unwrap();
        assert_eq!(out, b"POST /a?b=1 HTTP/1.1\r\nHost: api.example.com\r\n\r\n{}");
    }
}
