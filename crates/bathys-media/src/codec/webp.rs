// SPDX-License-Identifier: GPL-2.0-or-later
//! WebP with image-webp (pure Rust; lossy, lossless, alpha, animation). The canvas size comes
//! from the RIFF headers and is checked before decoding; the decoder's own allocations are
//! limited. An animation yields its first frame composited on the canvas.

use std::io::Cursor;

use image_webp::{DecodingError, WebPDecoder};

use super::color::Source;
use super::orient::Orientation;
use super::{check_size, exif, Decoded, Failure, Layout, Pixels};

/// Cap on image-webp's own allocations (lossless transforms, alpha plane, frame buffers).
pub const DECODER_LIMIT_BYTES: usize = 96 << 20;

/// Decode a WebP.
pub fn decode(input: Vec<u8>) -> Result<Decoded, Failure> {
    let err = |e: DecodingError| match e {
        DecodingError::MemoryLimitExceeded => Failure::refused("WebP needs more memory than allowed"),
        DecodingError::ImageTooLarge => Failure::refused("WebP image is too large"),
        e => Failure::error(format!("WebP: {e}")),
    };
    let mut d = WebPDecoder::new(Cursor::new(&input[..])).map_err(err)?;
    let (w, h) = d.dimensions();
    check_size(w, h)?;
    d.set_memory_limit(DECODER_LIMIT_BYTES);
    let layout = if d.has_alpha() { Layout::Rgba } else { Layout::Rgb };
    let color = match d.icc_profile() {
        Ok(Some(icc)) => Source::Icc(icc),
        _ => Source::Srgb,
    };
    let orientation = match d.exif_metadata() {
        Ok(Some(e)) => exif::orientation(&e),
        _ => Orientation::Normal,
    };
    let mut pixels = Pixels::new(w, h, layout)?;
    match d.output_buffer_size() {
        Some(n) if n == pixels.data.len() => {}
        other => return Err(Failure::error(format!("WebP output size {other:?} for {w}x{h} {layout:?}"))),
    }
    if d.is_animated() {
        d.read_frame(&mut pixels.data).map_err(err)?;
    } else {
        d.read_image(&mut pixels.data).map_err(err)?;
    }
    drop(d);
    drop(input);
    Ok(Decoded { pixels, color, orientation })
}
