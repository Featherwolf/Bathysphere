// SPDX-License-Identifier: GPL-2.0-or-later
//! media.wasm: decode one image and re-encode it (SPEC §5.1).
//!
//! bathys-sandbox in media mode runs this program once per frame in a fresh wasm instance. It
//! reads exactly one frame from stdin (u8 request, u32 LE length, the image) and writes exactly
//! one result to stdout (u8 status, u8 format, u16 LE width, u16 LE height, u32 LE length, the
//! encoded image). A refusal (status 1) or decode error (status 2) is a normal result and exits
//! 0; the reason goes to stderr as one short line. A panic or an allocation failure aborts the
//! instance, which bathys-sandbox reports as status 2; the worker itself carries on.

use std::io::{Read, Write};

use bathys_media::codec::{self, Failure};
use bathys_media::frame::{self, ResultHeader, Status, FRAME_HEADER_LEN};

fn main() {
    let (header, body, reason) = match read_frame().and_then(|(request, image)| {
        codec::process(request, image).map_err(|f| match f {
            Failure::Refused(m) => (Status::Refused, m),
            Failure::Error(m) => (Status::Error, m),
        })
    }) {
        Ok(e) => (
            ResultHeader {
                status: Status::Ok,
                format: e.format,
                width: e.width as u16,
                height: e.height as u16,
                len: e.bytes.len(),
            },
            e.bytes,
            None,
        ),
        Err((status, reason)) => (ResultHeader::failure(status), Vec::new(), Some(reason)),
    };
    if let Some(r) = reason {
        // One bounded line; never fail on stderr.
        let line: String = r.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect();
        let _ = writeln!(std::io::stderr(), "bathys-media: {line}");
    }
    let mut out = std::io::stdout().lock();
    let ok = out.write_all(&header.to_bytes()).and_then(|()| out.write_all(&body)).and_then(|()| out.flush());
    if ok.is_err() {
        std::process::exit(1);
    }
}

/// Read the one frame: `(request, image bytes)`.
fn read_frame() -> Result<(frame::Request, Vec<u8>), (Status, String)> {
    let bad = |m: String| (Status::Error, m);
    let mut stdin = std::io::stdin().lock();
    let mut h = [0u8; FRAME_HEADER_LEN];
    stdin.read_exact(&mut h).map_err(|e| bad(format!("frame header: {e}")))?;
    let (request, len) = frame::parse_frame_header(&h).map_err(|e| bad(e.to_string()))?;
    let mut image = Vec::new();
    image.try_reserve_exact(len).map_err(|_| bad(format!("cannot allocate {len} bytes")))?;
    image.resize(len, 0);
    stdin.read_exact(&mut image).map_err(|e| bad(format!("frame body: {e}")))?;
    Ok((request, image))
}
