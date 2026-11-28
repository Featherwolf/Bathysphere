// SPDX-License-Identifier: GPL-2.0-or-later
//! PNG and APNG (the default image) with the `png` crate.
//!
//! The IHDR is read and checked against 4096×4096 before any other chunk is parsed, so a tiny
//! file announcing a huge image is refused without allocating. Text chunks are skipped unparsed
//! (no zTXt/iTXt inflation), the decoder's own allocations (iCCP, eXIf, inflate state, rows) are
//! capped, and 16-bit, palette, low-bit and tRNS images are normalised to 8-bit gray, gray+alpha,
//! RGB or RGBA while decoding (no 16-bit intermediate buffer).

use std::io::Cursor;

use png::{BitDepth, ColorType, Decoder, Limits, Transformations};

use super::color::{Chromaticities, Source};
use super::orient::Orientation;
use super::{check_size, exif, Decoded, Failure, Layout, Pixels};

/// Cap on the png decoder's own allocations (metadata chunks and row buffers).
pub const DECODER_LIMIT_BYTES: usize = 24 << 20;

/// Decode the first frame of a PNG.
pub fn decode(input: Vec<u8>) -> Result<Decoded, Failure> {
    let err = |e: png::DecodingError| match e {
        png::DecodingError::LimitsExceeded => Failure::refused("PNG needs more memory than allowed"),
        e => Failure::error(format!("PNG: {e}")),
    };
    let mut dec = Decoder::new_with_limits(Cursor::new(&input[..]), Limits { bytes: DECODER_LIMIT_BYTES });
    dec.set_transformations(Transformations::normalize_to_color8());
    dec.set_ignore_text_chunk(true);
    {
        let hdr = dec.read_header_info().map_err(err)?;
        check_size(hdr.width, hdr.height)?;
    }
    let mut reader = dec.read_info().map_err(err)?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    let color = colour_source(info);
    let orientation = info.exif_metadata.as_deref().map(exif::orientation).unwrap_or(Orientation::Normal);
    let (ct, depth) = reader.output_color_type();
    let layout = match (ct, depth) {
        (ColorType::Grayscale, BitDepth::Eight) => Layout::Gray,
        (ColorType::GrayscaleAlpha, BitDepth::Eight) => Layout::GrayAlpha,
        (ColorType::Rgb, BitDepth::Eight) => Layout::Rgb,
        (ColorType::Rgba, BitDepth::Eight) => Layout::Rgba,
        other => return Err(Failure::error(format!("PNG decoder produced {other:?}"))),
    };
    let size = reader.output_buffer_size().ok_or_else(|| Failure::error("PNG output size overflows"))?;
    let mut pixels = Pixels::new(w, h, layout)?;
    if size != pixels.data.len() {
        return Err(Failure::error(format!("PNG output of {size} bytes for {w}x{h} {layout:?}")));
    }
    let frame = reader.next_frame(&mut pixels.data).map_err(err)?;
    if (frame.width, frame.height) != (w, h) {
        return Err(Failure::error("PNG default image size differs from IHDR"));
    }
    drop(reader);
    drop(input);
    Ok(Decoded { pixels, color, orientation })
}

/// PNG colour chunks in precedence order: cICP, iCCP, sRGB, gAMA (+ cHRM).
fn colour_source(info: &png::Info<'_>) -> Source {
    if let Some(c) = &info.coding_independent_code_points {
        // Only full-range RGB (matrix 0) is defined for PNG.
        if c.matrix_coefficients == 0 && c.is_video_full_range_image {
            return Source::Cicp { primaries: c.color_primaries, transfer: c.transfer_function };
        }
    }
    if let Some(icc) = &info.icc_profile {
        return Source::Icc(icc.to_vec());
    }
    if info.srgb.is_some() {
        return Source::Srgb;
    }
    if let Some(g) = info.gama_chunk.or(info.source_gamma) {
        let chrm = info.chrm_chunk.or(info.source_chromaticities).map(|c| Chromaticities {
            white: (c.white.0.into_value(), c.white.1.into_value()),
            red: (c.red.0.into_value(), c.red.1.into_value()),
            green: (c.green.0.into_value(), c.green.1.into_value()),
            blue: (c.blue.0.into_value(), c.blue.1.into_value()),
        });
        return Source::Gamma { gamma: g.into_value(), chrm };
    }
    Source::Srgb
}
