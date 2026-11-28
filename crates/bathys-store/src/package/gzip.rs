// SPDX-License-Identifier: GPL-2.0-or-later
//! Strict gzip (RFC 1952) framing around a raw DEFLATE stream.
//!
//! A `.bpk` is exactly one gzip member and nothing else. Decoders disagree on what follows a
//! member: Node's gunzip and GNU gzip read every concatenated member, flate2's `GzDecoder` and
//! others stop after the first, some skip trailing zeros or garbage. So anything after the first
//! member's trailer is refused, the header flags must be ones RFC 1952 defines, the optional
//! header CRC and the trailer CRC-32 and ISIZE are checked, and decompression stops as soon as the
//! output would exceed the caller's limit (gzip bombs never allocate more than that). DEFLATE
//! back-references to before the start of the stream are refused, as zlib refuses them.

use flate2::{Decompress, FlushDecompress, Status};

use super::PackageError;

const FTEXT: u8 = 1;
const FHCRC: u8 = 2;
const FEXTRA: u8 = 4;
const FNAME: u8 = 8;
const FCOMMENT: u8 = 16;
const RESERVED: u8 = 0xe0;
/// Longest `FNAME`/`FCOMMENT` accepted (they are informational; real ones are short).
const MAX_HEADER_STRING: usize = 4096;

fn gz(reason: impl Into<String>) -> PackageError {
    PackageError::Gzip(reason.into())
}

/// Decompress a single-member gzip file. `max_out` bounds the decompressed size: more than that is
/// [`PackageError::TooLarge`] (the stream is not decoded further).
pub fn gunzip_single_member(input: &[u8], max_out: usize) -> Result<Vec<u8>, PackageError> {
    if input.len() < 18 {
        return Err(gz("shorter than a gzip header and trailer"));
    }
    if input[0] != 0x1f || input[1] != 0x8b {
        return Err(gz("not a gzip file (bad magic)"));
    }
    if input[2] != 8 {
        return Err(gz(format!("unsupported compression method {}", input[2])));
    }
    let flags = input[3];
    if flags & RESERVED != 0 {
        return Err(PackageError::Ambiguous(format!(
            "gzip header has reserved flag bits set ({flags:#04x})"
        )));
    }
    let _ = FTEXT; // informational only
    let mut pos = 10usize;
    if flags & FEXTRA != 0 {
        let len = input
            .get(pos..pos + 2)
            .ok_or_else(|| gz("truncated FEXTRA length"))?;
        let xlen = usize::from(u16::from_le_bytes([len[0], len[1]]));
        pos += 2;
        if pos + xlen > input.len() {
            return Err(gz("truncated FEXTRA field"));
        }
        pos += xlen;
    }
    for (flag, what) in [(FNAME, "FNAME"), (FCOMMENT, "FCOMMENT")] {
        if flags & flag != 0 {
            let rest = input.get(pos..).unwrap_or_default();
            let nul = rest
                .iter()
                .take(MAX_HEADER_STRING + 1)
                .position(|&b| b == 0)
                .ok_or_else(|| {
                    gz(format!(
                        "{what} is not terminated within {MAX_HEADER_STRING} bytes"
                    ))
                })?;
            pos += nul + 1;
        }
    }
    if flags & FHCRC != 0 {
        let stored = input
            .get(pos..pos + 2)
            .ok_or_else(|| gz("truncated header CRC"))?;
        let stored = u16::from_le_bytes([stored[0], stored[1]]);
        let computed = (crc32fast::hash(&input[..pos]) & 0xffff) as u16;
        if stored != computed {
            return Err(gz("gzip header CRC mismatch"));
        }
        pos += 2;
    }
    if pos >= input.len() {
        return Err(gz("no compressed data after the gzip header"));
    }

    // Decode in a single call into one buffer of `max_out + 1` bytes. With the whole output in
    // one buffer, miniz_oxide runs in its non-wrapping mode, where a back-reference to before the
    // start of the stream is an error, as in zlib. Fed in pieces it keeps a zero-filled 32 KiB
    // window and silently reads zeros for such a reference, so a package could hold bytes that
    // zlib-based readers (tools/review's Node, GNU gzip, Python) refuse to decode. The buffer is
    // zero-initialised by the allocator (fresh pages, only touched as they are written), and the
    // spare byte tells "exactly `max_out`" from "more": decoding never writes past the limit.
    let deflate = &input[pos..];
    let mut d = Decompress::new(false);
    let mut out = vec![0u8; max_out.saturating_add(1)];
    let status = d
        .decompress(deflate, &mut out, FlushDecompress::Finish)
        .map_err(|e| gz(format!("corrupt DEFLATE data: {e}")))?;
    let produced = usize::try_from(d.total_out()).map_err(|_| gz("output overflow"))?;
    if produced > max_out {
        return Err(PackageError::TooLarge {
            limit: max_out as u64,
        });
    }
    match status {
        Status::StreamEnd => out.truncate(produced),
        Status::Ok | Status::BufError => {
            return Err(gz("truncated DEFLATE stream (no end-of-stream block)"))
        }
    }
    let used = usize::try_from(d.total_in()).map_err(|_| gz("input offset overflow"))?;
    let trailer_at = pos + used;
    let trailer = input
        .get(trailer_at..trailer_at + 8)
        .ok_or_else(|| gz("truncated gzip trailer"))?;
    let crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let isize_field = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    if crc != crc32fast::hash(&out) {
        return Err(gz(
            "CRC-32 of the decompressed data does not match the gzip trailer",
        ));
    }
    if isize_field != (out.len() as u64 & 0xffff_ffff) as u32 {
        return Err(gz(
            "ISIZE in the gzip trailer does not match the decompressed size",
        ));
    }
    let end = trailer_at + 8;
    if end != input.len() {
        let rest = &input[end..];
        let what = if rest.len() >= 2 && rest[0] == 0x1f && rest[1] == 0x8b {
            "a second gzip member follows the first; decoders that stop after one member see less"
        } else if rest.iter().all(|&b| b == 0) {
            "zero bytes follow the gzip member"
        } else {
            "data follows the gzip member"
        };
        return Err(PackageError::Ambiguous(format!(
            "{what} ({} bytes)",
            rest.len()
        )));
    }
    Ok(out)
}

/// The fixed gzip header `bathys-plugin pack` writes: no flags, mtime 0, XFL 2 (best
/// compression), OS 255 (unknown), so the same files always give the same bytes.
pub const DETERMINISTIC_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 0xff];

/// Compress `data` into one deterministic gzip member.
pub fn gzip_deterministic(data: &[u8]) -> Vec<u8> {
    use flate2::{Compress, Compression, FlushCompress};
    let mut c = Compress::new(Compression::best(), false);
    let mut out = Vec::with_capacity(data.len() / 2 + 64);
    out.extend_from_slice(&DETERMINISTIC_HEADER);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let consumed = usize::try_from(c.total_in()).unwrap_or(usize::MAX);
        let before = c.total_out();
        let status = c
            .compress(
                &data[consumed.min(data.len())..],
                &mut buf,
                FlushCompress::Finish,
            )
            .unwrap_or(Status::StreamEnd);
        let produced = usize::try_from(c.total_out() - before).unwrap_or(0);
        out.extend_from_slice(&buf[..produced]);
        if status == Status::StreamEnd {
            break;
        }
    }
    out.extend_from_slice(&crc32fast::hash(data).to_le_bytes());
    out.extend_from_slice(&((data.len() as u64 & 0xffff_ffff) as u32).to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flate2_gzip(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn round_trip_and_interop() {
        let data = b"hello hello hello hello".repeat(100);
        let ours = gzip_deterministic(&data);
        assert_eq!(gunzip_single_member(&ours, 1 << 20).unwrap(), data);
        assert_eq!(gzip_deterministic(&data), ours, "deterministic");
        // flate2's own encoder output (FNAME-less header with OS byte) decodes too.
        assert_eq!(
            gunzip_single_member(&flate2_gzip(&data), 1 << 20).unwrap(),
            data
        );
        // And flate2's decoder reads ours.
        use std::io::Read;
        let mut back = Vec::new();
        flate2::read::GzDecoder::new(&ours[..])
            .read_to_end(&mut back)
            .unwrap();
        assert_eq!(back, data);
    }

    #[test]
    fn empty_input_member() {
        let g = gzip_deterministic(b"");
        assert_eq!(gunzip_single_member(&g, 10).unwrap(), b"");
    }

    #[test]
    fn refuses_second_member_and_trailing_bytes() {
        let a = gzip_deterministic(b"one");
        let b = gzip_deterministic(b"two");
        let two = [a.clone(), b].concat();
        assert!(
            matches!(gunzip_single_member(&two, 100), Err(PackageError::Ambiguous(m)) if m.contains("second gzip member"))
        );
        let zeros = [a.clone(), vec![0; 8]].concat();
        assert!(matches!(
            gunzip_single_member(&zeros, 100),
            Err(PackageError::Ambiguous(_))
        ));
        let junk = [a, b"x".to_vec()].concat();
        assert!(matches!(
            gunzip_single_member(&junk, 100),
            Err(PackageError::Ambiguous(_))
        ));
    }

    #[test]
    fn refuses_bad_crc_isize_truncation_and_flags() {
        let g = gzip_deterministic(b"payload payload");
        let mut bad_crc = g.clone();
        let n = bad_crc.len();
        bad_crc[n - 8] ^= 1;
        assert!(
            matches!(gunzip_single_member(&bad_crc, 100), Err(PackageError::Gzip(m)) if m.contains("CRC-32"))
        );
        let mut bad_isize = g.clone();
        bad_isize[n - 1] ^= 1;
        assert!(
            matches!(gunzip_single_member(&bad_isize, 100), Err(PackageError::Gzip(m)) if m.contains("ISIZE"))
        );
        assert!(gunzip_single_member(&g[..n - 3], 100).is_err());
        assert!(gunzip_single_member(&g[..12], 100).is_err());
        let mut reserved = g.clone();
        reserved[3] = 0x20;
        assert!(matches!(
            gunzip_single_member(&reserved, 100),
            Err(PackageError::Ambiguous(_))
        ));
        let mut method = g;
        method[2] = 7;
        assert!(gunzip_single_member(&method, 100).is_err());
    }

    #[test]
    fn header_fields_and_hcrc() {
        let body = gzip_deterministic(b"abc");
        // Rebuild with FEXTRA + FNAME + FCOMMENT + FHCRC.
        let mut h = vec![
            0x1f,
            0x8b,
            8,
            FEXTRA | FNAME | FCOMMENT | FHCRC,
            0,
            0,
            0,
            0,
            0,
            3,
        ];
        h.extend_from_slice(&[3, 0, b'a', b'b', b'c']);
        h.extend_from_slice(b"name.tar\0");
        h.extend_from_slice(b"comment\0");
        let crc = (crc32fast::hash(&h) & 0xffff) as u16;
        h.extend_from_slice(&crc.to_le_bytes());
        let full = [h.clone(), body[10..].to_vec()].concat();
        assert_eq!(gunzip_single_member(&full, 100).unwrap(), b"abc");
        let mut bad = full.clone();
        let at = h.len() - 1;
        bad[at] ^= 0xff;
        assert!(
            matches!(gunzip_single_member(&bad, 100), Err(PackageError::Gzip(m)) if m.contains("header CRC"))
        );
    }

    #[test]
    fn bomb_stops_at_limit() {
        let big = vec![0u8; 8 << 20];
        let g = gzip_deterministic(&big);
        assert!(g.len() < 64 * 1024);
        assert!(matches!(
            gunzip_single_member(&g, 1 << 20),
            Err(PackageError::TooLarge { .. })
        ));
        assert_eq!(gunzip_single_member(&g, 8 << 20).unwrap().len(), 8 << 20);
        // Exactly at the limit is fine, one byte more is not.
        let g = gzip_deterministic(&[7u8; 1000]);
        assert_eq!(gunzip_single_member(&g, 1000).unwrap().len(), 1000);
        assert!(matches!(
            gunzip_single_member(&g, 999),
            Err(PackageError::TooLarge { .. })
        ));
    }

    fn wrap(deflate: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut g = DETERMINISTIC_HEADER.to_vec();
        g.extend_from_slice(deflate);
        g.extend_from_slice(&crc32fast::hash(plain).to_le_bytes());
        g.extend_from_slice(&(plain.len() as u32).to_le_bytes());
        g
    }

    #[test]
    fn back_reference_before_the_start_is_refused() {
        // Fixed-Huffman blocks: 'a' then a 3-byte match at distance 1 ("aaaa"), and the same
        // with distance 2, which reaches before the first byte. zlib: "invalid distance too far
        // back". A zero-filled window would decode it as "a\0\0\0" with a valid CRC.
        let ok = [0x4b, 0x04, 0x02, 0x00];
        assert_eq!(
            gunzip_single_member(&wrap(&ok, b"aaaa"), 100).unwrap(),
            b"aaaa"
        );
        let far = [0x4b, 0x04, 0x42, 0x00];
        let r = gunzip_single_member(&wrap(&far, b"a\0\0\0"), 100);
        assert!(
            matches!(&r, Err(PackageError::Gzip(m)) if m.contains("corrupt DEFLATE")),
            "{r:?}"
        );
    }
}
