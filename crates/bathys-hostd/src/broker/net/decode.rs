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

/// The decoded-size cap shared by the decoder's output buffer.
#[derive(Debug)]
struct Capped {
    buf: Vec<u8>,
    total: u64,
    cap: u64,
    exceeded: bool,
}

impl Write for Capped {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.total = self.total.saturating_add(data.len() as u64);
        if self.total > self.cap {
            self.exceeded = true;
            return Err(std::io::Error::other("decoded body over its limit"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

enum Stage {
    Identity { total: u64, cap: u64 },
    Gzip(Box<flate2::write::MultiGzDecoder<Capped>>),
    Brotli(Box<brotli_decompressor::DecompressorWriter<Capped>>),
}

/// A streaming decoder for one response body.
pub struct Decoder {
    stage: Stage,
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

impl Decoder {
    /// A decoder for the `content-encoding` header values `codings`, with a decoded cap.
    pub fn new(codings: &[String], cap: u64) -> Decoder {
        let list: Vec<String> = codings
            .iter()
            .flat_map(|v| v.split(','))
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty() && t != "identity")
            .collect();
        let out = || Capped { buf: Vec::new(), total: 0, cap, exceeded: false };
        let stage = match list.as_slice() {
            [one] if one == "gzip" || one == "x-gzip" => {
                Stage::Gzip(Box::new(flate2::write::MultiGzDecoder::new(out())))
            }
            [one] if one == "br" => {
                Stage::Brotli(Box::new(brotli_decompressor::DecompressorWriter::new(out(), 16 * 1024)))
            }
            _ => Stage::Identity { total: 0, cap },
        };
        let decodes = !matches!(stage, Stage::Identity { .. });
        Decoder { stage, decodes }
    }

    /// Feed raw bytes; decoded bytes go to `sink`.
    pub fn write(&mut self, raw: &[u8], sink: &mut dyn FnMut(&[u8]) -> RpcResult<()>) -> RpcResult<()> {
        match &mut self.stage {
            Stage::Identity { total, cap } => {
                *total = total.saturating_add(raw.len() as u64);
                if *total > *cap {
                    return Err(over(*cap));
                }
                sink(raw)
            }
            Stage::Gzip(d) => {
                let r = d.write_all(raw);
                drain(d.get_mut(), r, sink)
            }
            Stage::Brotli(d) => {
                let r = d.write_all(raw);
                drain(d.get_mut(), r, sink)
            }
        }
    }

    /// The body ended: flush the decoder; a truncated stream is an error.
    pub fn finish(&mut self, sink: &mut dyn FnMut(&[u8]) -> RpcResult<()>) -> RpcResult<()> {
        match &mut self.stage {
            Stage::Identity { .. } => Ok(()),
            Stage::Gzip(d) => {
                let r = d.try_finish();
                drain(d.get_mut(), r, sink)
            }
            Stage::Brotli(d) => {
                let r = d.close();
                drain(d.get_mut(), r, sink)
            }
        }
    }
}

fn drain(out: &mut Capped, r: std::io::Result<()>, sink: &mut dyn FnMut(&[u8]) -> RpcResult<()>) -> RpcResult<()> {
    if out.exceeded {
        return Err(over(out.cap));
    }
    if r.is_err() {
        return Err(undecodable());
    }
    if !out.buf.is_empty() {
        let chunk = std::mem::take(&mut out.buf);
        sink(&chunk)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(codings: &[&str], raw: &[u8], cap: u64) -> RpcResult<Vec<u8>> {
        let mut d = Decoder::new(&codings.iter().map(|s| s.to_string()).collect::<Vec<_>>(), cap);
        let mut out = Vec::new();
        for chunk in raw.chunks(7) {
            d.write(chunk, &mut |c| {
                out.extend_from_slice(c);
                Ok(())
            })?;
        }
        d.finish(&mut |c| {
            out.extend_from_slice(c);
            Ok(())
        })?;
        Ok(out)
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
        assert!(Decoder::new(&["gzip".into()], 1).decodes);
        assert!(!Decoder::new(&[], 1).decodes);
        // Unknown or stacked codings pass through.
        assert_eq!(run(&["zstd"], b"raw", 10).unwrap(), b"raw");
        assert!(!Decoder::new(&["gzip, br".into()], 1).decodes);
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
