// SPDX-License-Identifier: GPL-2.0-or-later
//! The media framing of SPEC §5.1 ("Media framing"; it is not the §5.2 protocol).
//!
//! Request frame (hostd → worker stdin), one per image:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | u8 | request: 0 = PNG if the image has alpha, else WebP; 1 = PNG |
//! | 1 | u32 LE | length `n` (≤ 10 MiB) |
//! | 5 | `n` | the image bytes, any supported type (sniffed from the bytes) |
//!
//! Result (worker stdout → hostd), exactly one per frame, in order:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | u8 | status: 0 ok, 1 refused, 2 error |
//! | 1 | u8 | format: 0 PNG, 1 WebP |
//! | 2 | u16 LE | width |
//! | 4 | u16 LE | height |
//! | 6 | u32 LE | length `m` (≤ 6 MiB) |
//! | 10 | `m` | the encoded image (status 0), else nothing |
//!
//! A refused or failed result carries format 0, size 0×0 and no bytes. bathys-sandbox (`--media`)
//! reads the frames, runs each one in a fresh instance of media.wasm, and answers status 2 itself
//! when the instance traps, overruns its 2 s or writes a malformed result. A frame over 10 MiB or
//! a malformed frame header ends the worker. This module is shared by media.wasm, the host client
//! and the tests; it has no dependencies.

/// Largest image in a frame (§5.1: ≤ 10 MiB).
pub const MAX_INPUT_BYTES: usize = 10 << 20;
/// Largest encoded image in a result (§5.1: ≤ 6 MiB).
pub const MAX_OUTPUT_BYTES: usize = 6 << 20;
/// Largest accepted and produced image side (§5.1: at most 4096×4096).
pub const MAX_SIDE: u32 = 4096;
/// Request frame header: u8 request + u32 length.
pub const FRAME_HEADER_LEN: usize = 5;
/// Result header: status, format, width, height, length.
pub const RESULT_HEADER_LEN: usize = 10;
/// Re-encodes at half size when the output is over 6 MiB, at most this many times (§5.1).
pub const MAX_HALVINGS: u32 = 3;

/// What hostd asks for (the request byte).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Request {
    /// 0: PNG when the image has alpha, else lossy WebP (quality 90).
    Auto,
    /// 1: always PNG.
    Png,
}

impl Request {
    /// The request byte.
    pub const fn byte(self) -> u8 {
        match self {
            Request::Auto => 0,
            Request::Png => 1,
        }
    }

    /// Parse a request byte.
    pub const fn from_byte(b: u8) -> Option<Request> {
        match b {
            0 => Some(Request::Auto),
            1 => Some(Request::Png),
            _ => None,
        }
    }
}

/// Result status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// 0: the image was re-encoded.
    Ok,
    /// 1: refused (unsupported type, too large, still over 6 MiB after halving, …).
    Refused,
    /// 2: the image could not be decoded (corrupt or truncated), or the instance failed.
    Error,
}

impl Status {
    /// The status byte.
    pub const fn byte(self) -> u8 {
        match self {
            Status::Ok => 0,
            Status::Refused => 1,
            Status::Error => 2,
        }
    }

    /// Parse a status byte.
    pub const fn from_byte(b: u8) -> Option<Status> {
        match b {
            0 => Some(Status::Ok),
            1 => Some(Status::Refused),
            2 => Some(Status::Error),
            _ => None,
        }
    }
}

/// Output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// 0: PNG (8-bit gray, gray+alpha, RGB or RGBA; IHDR, IDAT and IEND only).
    Png,
    /// 1: lossy WebP (a simple-format `VP8 ` file, no alpha, no metadata chunks).
    Webp,
}

impl Format {
    /// The format byte.
    pub const fn byte(self) -> u8 {
        match self {
            Format::Png => 0,
            Format::Webp => 1,
        }
    }

    /// Parse a format byte.
    pub const fn from_byte(b: u8) -> Option<Format> {
        match b {
            0 => Some(Format::Png),
            1 => Some(Format::Webp),
            _ => None,
        }
    }

    /// MIME type of the format.
    pub const fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Webp => "image/webp",
        }
    }
}

/// A framing problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// The request byte is not 0 or 1.
    UnknownRequest(u8),
    /// The frame announces more than 10 MiB.
    TooLarge(usize),
    /// A result field is out of range or inconsistent.
    BadResult(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::UnknownRequest(b) => write!(f, "unknown request byte {b}"),
            FrameError::TooLarge(n) => write!(f, "frame of {n} bytes is over the 10 MiB limit"),
            FrameError::BadResult(m) => write!(f, "malformed result: {m}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Encode a request frame header.
pub fn frame_header(request: Request, len: usize) -> Result<[u8; FRAME_HEADER_LEN], FrameError> {
    if len > MAX_INPUT_BYTES {
        return Err(FrameError::TooLarge(len));
    }
    let n = (len as u32).to_le_bytes();
    Ok([request.byte(), n[0], n[1], n[2], n[3]])
}

/// Parse a request frame header: `(request, length)`.
pub fn parse_frame_header(h: &[u8; FRAME_HEADER_LEN]) -> Result<(Request, usize), FrameError> {
    let request = Request::from_byte(h[0]).ok_or(FrameError::UnknownRequest(h[0]))?;
    let len = u32::from_le_bytes([h[1], h[2], h[3], h[4]]) as usize;
    if len > MAX_INPUT_BYTES {
        return Err(FrameError::TooLarge(len));
    }
    Ok((request, len))
}

/// A parsed result header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultHeader {
    /// Status.
    pub status: Status,
    /// Format (meaningful for [`Status::Ok`]).
    pub format: Format,
    /// Width in pixels (0 unless ok).
    pub width: u16,
    /// Height in pixels (0 unless ok).
    pub height: u16,
    /// Length of the encoded bytes that follow.
    pub len: usize,
}

impl ResultHeader {
    /// A refused or error result (no bytes).
    pub const fn failure(status: Status) -> ResultHeader {
        ResultHeader { status, format: Format::Png, width: 0, height: 0, len: 0 }
    }

    /// Serialise.
    pub fn to_bytes(&self) -> [u8; RESULT_HEADER_LEN] {
        let w = self.width.to_le_bytes();
        let h = self.height.to_le_bytes();
        let n = (self.len as u32).to_le_bytes();
        [self.status.byte(), self.format.byte(), w[0], w[1], h[0], h[1], n[0], n[1], n[2], n[3]]
    }

    /// Parse and check a result header (the same rules bathys-sandbox applies).
    pub fn parse(b: &[u8; RESULT_HEADER_LEN]) -> Result<ResultHeader, FrameError> {
        let status = Status::from_byte(b[0]).ok_or_else(|| FrameError::BadResult(format!("status {}", b[0])))?;
        let format = Format::from_byte(b[1]).ok_or_else(|| FrameError::BadResult(format!("format {}", b[1])))?;
        let width = u16::from_le_bytes([b[2], b[3]]);
        let height = u16::from_le_bytes([b[4], b[5]]);
        let len = u32::from_le_bytes([b[6], b[7], b[8], b[9]]) as usize;
        if len > MAX_OUTPUT_BYTES {
            return Err(FrameError::BadResult(format!("{len} bytes is over the 6 MiB limit")));
        }
        match status {
            Status::Ok => {
                if width == 0 || height == 0 || u32::from(width) > MAX_SIDE || u32::from(height) > MAX_SIDE || len == 0
                {
                    return Err(FrameError::BadResult(format!("ok result of {width}x{height} with {len} bytes")));
                }
            }
            Status::Refused | Status::Error => {
                if len != 0 {
                    return Err(FrameError::BadResult(format!("{status:?} result carries {len} bytes")));
                }
            }
        }
        Ok(ResultHeader { status, format, width, height, len })
    }
}

/// Serialise a whole result (header + bytes).
pub fn encode_result(header: ResultHeader, body: &[u8]) -> Vec<u8> {
    debug_assert_eq!(header.len, body.len());
    let mut v = Vec::with_capacity(RESULT_HEADER_LEN + body.len());
    v.extend_from_slice(&header.to_bytes());
    v.extend_from_slice(body);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_frames() {
        assert_eq!(frame_header(Request::Auto, 3).unwrap(), [0, 3, 0, 0, 0]);
        assert_eq!(frame_header(Request::Png, MAX_INPUT_BYTES).unwrap(), [1, 0, 0, 0xa0, 0]);
        assert_eq!(frame_header(Request::Png, MAX_INPUT_BYTES + 1), Err(FrameError::TooLarge(MAX_INPUT_BYTES + 1)));
        assert_eq!(parse_frame_header(&[1, 0, 0, 0xa0, 0]).unwrap(), (Request::Png, 10 << 20));
        assert_eq!(parse_frame_header(&[0, 1, 0, 0xa0, 0]), Err(FrameError::TooLarge((10 << 20) + 1)));
        assert_eq!(parse_frame_header(&[2, 0, 0, 0, 0]), Err(FrameError::UnknownRequest(2)));
        for r in [Request::Auto, Request::Png] {
            let h = frame_header(r, 12345).unwrap();
            assert_eq!(parse_frame_header(&h).unwrap(), (r, 12345));
        }
    }

    #[test]
    fn result_headers() {
        let ok = ResultHeader { status: Status::Ok, format: Format::Webp, width: 640, height: 480, len: 99 };
        assert_eq!(ok.to_bytes(), [0, 1, 0x80, 2, 0xe0, 1, 99, 0, 0, 0]);
        assert_eq!(ResultHeader::parse(&ok.to_bytes()).unwrap(), ok);
        for s in [Status::Refused, Status::Error] {
            let f = ResultHeader::failure(s);
            assert_eq!(ResultHeader::parse(&f.to_bytes()).unwrap(), f);
        }
        assert_eq!(ResultHeader::failure(Status::Error).to_bytes(), [2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let bad = |mut h: [u8; 10], i: usize, v: u8| {
            h[i] = v;
            ResultHeader::parse(&h).is_err()
        };
        assert!(bad(ok.to_bytes(), 0, 3), "status");
        assert!(bad(ok.to_bytes(), 1, 2), "format");
        let zero_w = ResultHeader { width: 0, ..ok };
        assert!(ResultHeader::parse(&zero_w.to_bytes()).is_err());
        let wide = ResultHeader { width: 4097, ..ok };
        assert!(ResultHeader::parse(&wide.to_bytes()).is_err());
        let empty = ResultHeader { len: 0, ..ok };
        assert!(ResultHeader::parse(&empty.to_bytes()).is_err());
        let big = ResultHeader { len: MAX_OUTPUT_BYTES + 1, ..ok };
        assert!(ResultHeader::parse(&big.to_bytes()).is_err());
        let refused_with_body = ResultHeader { len: 1, ..ResultHeader::failure(Status::Refused) };
        assert!(ResultHeader::parse(&refused_with_body.to_bytes()).is_err());
        assert_eq!(encode_result(ok, &[7; 99]).len(), RESULT_HEADER_LEN + 99);
    }
}
