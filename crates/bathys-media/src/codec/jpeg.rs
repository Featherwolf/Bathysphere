// SPDX-License-Identifier: GPL-2.0-or-later
//! JPEG with zune-jpeg (baseline, extended and progressive Huffman; 8-bit). Arithmetic-coded and
//! lossless JPEGs are refused.
//!
//! The headers (SOF) are decoded and the size checked before any pixel buffer exists. The
//! number of progressive scans is capped (a scan bomb cannot spin the decoder), and the
//! estimated decoder memory (coefficient planes of a progressive image) is checked against the
//! sandbox budget before decoding. Gray JPEGs stay gray; YCbCr, RGB, CMYK and YCCK become RGB.

use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::{ImageInfo, JpegDecoder};

use super::color::Source;
use super::orient::Orientation;
use super::{check_size, exif, Decoded, Failure, Layout, Pixels};

/// Most scans a progressive JPEG may have (libjpeg-turbo's warning threshold is 1000; real
/// encoders write about 10).
pub const MAX_SCANS: usize = 100;

/// Estimated decoder memory a JPEG may need (coefficients and component planes), on top of the
/// input and the output buffer.
pub const DECODER_BUDGET_BYTES: usize = 112 << 20;

/// Decode a JPEG.
pub fn decode(input: Vec<u8>) -> Result<Decoded, Failure> {
    let err = |e: zune_jpeg::errors::DecodeErrors| Failure::error(format!("JPEG: {e}"));
    let base = DecoderOptions::default()
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX))
        .set_strict_mode(false)
        .jpeg_set_max_scans(MAX_SCANS);
    let mut d = JpegDecoder::new_with_options(ZCursor::new(&input[..]), base);
    d.decode_headers().map_err(err)?;
    let info: ImageInfo = d.info().ok_or_else(|| Failure::error("JPEG headers missing"))?;
    check_size(u32::from(info.width), u32::from(info.height))?;
    // zune-jpeg does not export its SOF marker type, only its predicates and Debug text.
    let sof = info.sof;
    let sof_name = format!("{sof:?}");
    if sof.is_lossless() || sof_name.contains("arithmetic") {
        return Err(Failure::refused(format!("JPEG coding \"{sof_name}\" is not supported")));
    }
    let progressive = sof.is_progressive();
    let comps = usize::from(info.components).max(1);
    // Progressive decoding keeps i16 coefficients for every component at full resolution in the
    // worst case (4:4:4); sequential decoding keeps component planes of a few MCU rows plus
    // the upsampled planes. Both are bounded by this estimate.
    let px = usize::from(info.width) * usize::from(info.height);
    let estimate = if progressive { px * comps * 2 } else { px * comps };
    if estimate > DECODER_BUDGET_BYTES {
        return Err(Failure::refused(format!(
            "JPEG of {}x{} with {comps} components needs about {} MiB to decode",
            info.width,
            info.height,
            estimate >> 20
        )));
    }
    let input_cs = d.input_colorspace().unwrap_or(ColorSpace::YCbCr);
    let (out_cs, layout) = match input_cs {
        ColorSpace::Luma => (ColorSpace::Luma, Layout::Gray),
        _ => (ColorSpace::RGB, Layout::Rgb),
    };
    d.set_options(base.jpeg_set_out_colorspace(out_cs));
    let color = match d.icc_profile() {
        // An RGB profile on a CMYK image cannot apply to our RGB output (to_srgb checks).
        Some(icc) if !matches!(input_cs, ColorSpace::CMYK | ColorSpace::YCCK) => Source::Icc(icc),
        _ => Source::Srgb,
    };
    let orientation = d.exif().map(|e| exif::orientation(e)).unwrap_or(Orientation::Normal);
    let size = d.output_buffer_size().ok_or_else(|| Failure::error("JPEG output size unknown"))?;
    let mut pixels = Pixels::new(u32::from(info.width), u32::from(info.height), layout)?;
    if size != pixels.data.len() {
        return Err(Failure::error(format!(
            "JPEG output of {size} bytes for {}x{} {layout:?}",
            info.width, info.height
        )));
    }
    d.decode_into(&mut pixels.data).map_err(err)?;
    drop(d);
    drop(input);
    Ok(Decoded { pixels, color, orientation })
}
