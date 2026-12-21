// SPDX-License-Identifier: GPL-2.0-or-later
//! Content decoding for egress responses (§5.4: `Accept-Encoding: gzip, br`, decoded before the
//! limits apply). Decoding streams through a cap: a decompression bomb fails with `EQUOTA` as
//! soon as the decoded size passes the limit, without ever holding more than the limit.
//!
//! One coding is decoded (`gzip`, `x-gzip` or `br`); `identity` or none passes the bytes
//! through. A body in any other coding, or several codings, is passed through as received with
//! its `content-encoding` header kept, so the plugin can tell.

use std::io::Write;

use crate::types::{rpc_err, ErrorCode, RpcError, RpcResult};

/// The sink a decoded body goes to.
pub type Sink<'s> = &'s mut (dyn FnMut(&[u8]) -> RpcResult<()> + Send);

/// The decoded-size cap in front of the sink. Decoded bytes go straight on, so a fetch holds no
/// more than the decoder's own window, however far a chunk expands.
struct Capped<'s> {
    sink: Sink<'s>,
    total: u64,
    cap: u64,
    err: Option<RpcError>,
    /// Set with the first error and never cleared: nothing reaches the sink after it (a decoder's
    /// `Drop` flushes).
    failed: bool,
}

impl Capped<'_> {
    fn push(&mut self, data: &[u8]) -> RpcResult<()> {
        self.total = self.total.saturating_add(data.len() as u64);
        if self.total > self.cap {
            return Err(over(self.cap));
        }
        (self.sink)(data)
    }

    /// After a decoder call: the sink's or the cap's error first, else a decoding error.
    fn check(&mut self, r: std::io::Result<()>) -> RpcResult<()> {
        match (self.err.take(), r) {
            (Some(e), _) => Err(e),
            (None, Err(_)) => Err(undecodable()),
            (None, Ok(())) => Ok(()),
        }
    }
}

impl Write for Capped<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.failed {
            return Err(std::io::Error::other("the decoded body was refused"));
        }
        match self.push(data) {
            Ok(()) => Ok(data.len()),
            Err(e) => {
                self.err = Some(e);
                self.failed = true;
                Err(std::io::Error::other("the decoded body was refused"))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

enum Stage<'s> {
    Identity(Capped<'s>),
    Gzip(Box<flate2::write::MultiGzDecoder<Capped<'s>>>),
    Brotli(Box<brotli_decompressor::DecompressorWriter<Capped<'s>>>),
}

/// A streaming decoder for one response body.
pub struct Decoder<'s> {
    stage: Stage<'s>,
    /// `true` when the body is decoded (the caller drops `content-encoding` and
    /// `content-length` from the result headers).
    pub decodes: bool,
}

fn over(cap: u64) -> RpcError {
    let mib = cap / (1024 * 1024);
    rpc_err(ErrorCode::Equota, format!("the response body is over {mib} MiB"))
}

fn undecodable() -> RpcError {
    rpc_err(ErrorCode::Enet, "the response body could not be decoded")
}

impl<'s> Decoder<'s> {
    /// A decoder for the `content-encoding` header values `codings`, with a decoded cap; decoded
    /// bytes go to `sink`.
    pub fn new(codings: &[String], cap: u64, sink: Sink<'s>) -> Decoder<'s> {
        let list: Vec<String> = codings
            .iter()
            .flat_map(|v| v.split(','))
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty() && t != "identity")
            .collect();
        let out = Capped { sink, total: 0, cap, err: None, failed: false };
        let stage = match list.as_slice() {
            [one] if one == "gzip" || one == "x-gzip" => Stage::Gzip(Box::new(flate2::write::MultiGzDecoder::new(out))),
            [one] if one == "br" => {
                Stage::Brotli(Box::new(brotli_decompressor::DecompressorWriter::new(out, 16 * 1024)))
            }
            _ => Stage::Identity(out),
        };
        let decodes = !matches!(stage, Stage::Identity(_));
        Decoder { stage, decodes }
    }

    /// Feed raw bytes.
    pub fn write(&mut self, raw: &[u8]) -> RpcResult<()> {
        match &mut self.stage {
            Stage::Identity(out) => out.push(raw),
            Stage::Gzip(d) => {
                let r = d.write_all(raw);
                d.get_mut().check(r)
            }
            Stage::Brotli(d) => {
                let r = d.write_all(raw);
                d.get_mut().check(r)
            }
        }
    }

    /// The body ended: flush the decoder; a truncated stream is an error.
    pub fn finish(&mut self) -> RpcResult<()> {
        match &mut self.stage {
            Stage::Identity(_) => Ok(()),
            Stage::Gzip(d) => {
                let r = d.try_finish();
                d.get_mut().check(r)
            }
            Stage::Brotli(d) => {
                let r = d.close();
                d.get_mut().check(r)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codings(c: &[&str]) -> Vec<String> {
        c.iter().map(|s| s.to_string()).collect()
    }

    fn run(c: &[&str], raw: &[u8], cap: u64) -> RpcResult<Vec<u8>> {
        let mut out = Vec::new();
        let mut sink = |c: &[u8]| -> RpcResult<()> {
            out.extend_from_slice(c);
            Ok(())
        };
        let mut d = Decoder::new(&codings(c), cap, &mut sink);
        for chunk in raw.chunks(7) {
            d.write(chunk)?;
        }
        d.finish()?;
        drop(d);
        Ok(out)
    }

    fn decodes(c: &[&str]) -> bool {
        Decoder::new(&codings(c), 1, &mut |_: &[u8]| -> RpcResult<()> { Ok(()) }).decodes
    }

    pub(crate) fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn gzip_and_identity() {
        let text = b"hello hello hello hello".repeat(100);
        assert_eq!(run(&["gzip"], &gzip(&text), 1 << 20).unwrap(), text);
        assert_eq!(run(&["x-gzip"], &gzip(&text), 1 << 20).unwrap(), text);
        assert_eq!(run(&[], &text, 1 << 20).unwrap(), text);
        assert_eq!(run(&["identity"], &text, 1 << 20).unwrap(), text);
        assert!(decodes(&["gzip"]));
        assert!(!decodes(&[]));
        // Unknown or stacked codings pass through.
        assert_eq!(run(&["zstd"], b"raw", 10).unwrap(), b"raw");
        assert!(!decodes(&["gzip, br"]));
    }

    #[test]
    fn a_chunk_that_expands_reaches_the_sink_in_pieces() {
        let bomb = gzip(&vec![0u8; 8 * 1024 * 1024]);
        let (mut largest, mut total) = (0, 0);
        let mut sink = |c: &[u8]| -> RpcResult<()> {
            largest = largest.max(c.len());
            total += c.len();
            Ok(())
        };
        let mut d = Decoder::new(&codings(&["gzip"]), 16 * 1024 * 1024, &mut sink);
        d.write(&bomb).unwrap();
        d.finish().unwrap();
        drop(d);
        assert_eq!(total, 8 * 1024 * 1024);
        assert!(largest <= 64 * 1024, "the decoded body is not held whole: {largest} bytes at once");
    }

    #[test]
    fn bombs_and_garbage_fail() {
        let zeros = vec![0u8; 8 * 1024 * 1024];
        let bomb = gzip(&zeros);
        assert!(bomb.len() < 64 * 1024);
        let e = run(&["gzip"], &bomb, 5 * 1024 * 1024).unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        let e = run(&["gzip"], b"definitely not gzip", 1 << 20).unwrap_err();
        assert_eq!(e.code, ErrorCode::Enet);
        let good = gzip(b"truncated stream test data");
        let e = run(&["gzip"], &good[..good.len() - 6], 1 << 20).unwrap_err();
        assert_eq!(e.code, ErrorCode::Enet);
        let e = run(&["br"], b"\xff\xff\xff\xff not brotli", 1 << 20).unwrap_err();
        assert_eq!(e.code, ErrorCode::Enet);
        let e = run(&[], &[1u8; 11], 10).unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
    }

    #[test]
    fn brotli_decodes() {
        // RFC 7932 by hand: WBITS=16 (0), ISLAST=0, MNIBBLES=4, MLEN-1=4, ISUNCOMPRESSED=1,
        // padding, "hello", then an empty last meta-block (ISLAST=1, ISLASTEMPTY=1).
        let br = [0x40, 0x00, 0x10, b'h', b'e', b'l', b'l', b'o', 0x03];
        assert_eq!(run(&["br"], &br, 1 << 20).unwrap(), b"hello");
        let e = run(&["br"], &br, 3).unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
    }
}
