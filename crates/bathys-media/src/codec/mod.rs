// SPDX-License-Identifier: GPL-2.0-or-later
//! The decode and re-encode pipeline of media.wasm (SPEC §5.1 "Media worker").
//!
//! [`process`] takes one image and returns the re-encoded result:
//!
//! 1. **Sniff** the type from the bytes ([`sniff`]): PNG, JPEG, GIF, WebP or AVIF. Anything else,
//!    whatever its name or claimed type, is refused.
//! 2. **Check the size before decoding.** Each decoder reads only the headers first and refuses a
//!    side over 4096 (or zero) before it allocates any pixel buffer. Decoders also get their own
//!    allocation limits (PNG chunk and inflate limits, GIF frame limit, WebP memory limit, rav1d's
//!    frame size limit), and every pixel buffer this crate allocates is reserved fallibly, so a
//!    decompression bomb is refused or fails cleanly instead of exhausting the 192 MiB cap.
//! 3. **Decode the first frame only** (APNG default image, first GIF frame, first frame of an
//!    animated WebP, the AVIF primary item) to 8-bit gray, gray+alpha, RGB or RGBA.
//! 4. **Convert to sRGB** ([`color`]): an embedded ICC profile, PNG `cICP`/`gAMA`/`cHRM` or the AVIF
//!    `nclx` colour description is applied with qcms, then dropped.
//! 5. **Apply the stored orientation** ([`orient`]): EXIF orientation (JPEG, PNG `eXIf`, WebP
//!    `EXIF`) and AVIF `irot`/`imir`, then drop it with the rest of the metadata.
//! 6. **Drop an alpha channel that is fully opaque.**
//! 7. **Encode** ([`encode`]): PNG when asked for PNG or when the image has alpha, else lossy WebP at
//!    quality 90. The encoders write pixels only: PNG gets IHDR, IDAT and IEND; WebP is a
//!    simple-format `VP8 ` file. EXIF, XMP, ICC, text chunks, comments, thumbnails and any bytes
//!    after the image never reach the output.
//! 8. **Halve** both sides and encode again while the output is over 6 MiB, at most 3 times, then
//!    refuse.

pub mod avif;
pub mod color;
pub mod encode;
pub mod exif;
pub mod gif;
pub mod jpeg;
pub mod orient;
pub mod png;
pub mod resize;
pub mod webp;

use crate::frame::{Format, Request, MAX_HALVINGS, MAX_INPUT_BYTES, MAX_OUTPUT_BYTES, MAX_SIDE};

/// Channel layout of 8-bit pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layout {
    /// One gray sample per pixel.
    Gray,
    /// Gray and (straight) alpha.
    GrayAlpha,
    /// Red, green, blue.
    Rgb,
    /// Red, green, blue and (straight) alpha.
    Rgba,
}

impl Layout {
    /// Bytes per pixel.
    pub const fn channels(self) -> usize {
        match self {
            Layout::Gray => 1,
            Layout::GrayAlpha => 2,
            Layout::Rgb => 3,
            Layout::Rgba => 4,
        }
    }

    /// Does the layout carry alpha?
    pub const fn has_alpha(self) -> bool {
        matches!(self, Layout::GrayAlpha | Layout::Rgba)
    }

    /// The same layout without alpha.
    pub const fn opaque(self) -> Layout {
        match self {
            Layout::Gray | Layout::GrayAlpha => Layout::Gray,
            Layout::Rgb | Layout::Rgba => Layout::Rgb,
        }
    }
}

/// A decoded image: 8-bit samples, rows top to bottom, no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Pixels {
    /// Width in pixels (1..=4096).
    pub width: u32,
    /// Height in pixels (1..=4096).
    pub height: u32,
    /// Channel layout.
    pub layout: Layout,
    /// `width * height * layout.channels()` bytes.
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pixels({}x{} {:?}, {} bytes)", self.width, self.height, self.layout, self.data.len())
    }
}

impl Pixels {
    /// A zeroed image (fallible allocation).
    pub fn new(width: u32, height: u32, layout: Layout) -> Result<Pixels, Failure> {
        let n = buffer_len(width, height, layout.channels())?;
        Ok(Pixels { width, height, layout, data: zeroed(n)? })
    }

    /// Wrap a buffer, checking its length.
    pub fn from_vec(width: u32, height: u32, layout: Layout, data: Vec<u8>) -> Result<Pixels, Failure> {
        let n = buffer_len(width, height, layout.channels())?;
        if data.len() != n {
            return Err(Failure::error(format!(
                "decoder returned {} bytes for {width}x{height} {layout:?}",
                data.len()
            )));
        }
        Ok(Pixels { width, height, layout, data })
    }

    /// Bytes per row.
    pub fn stride(&self) -> usize {
        self.width as usize * self.layout.channels()
    }

    /// Is any pixel not fully opaque?
    pub fn any_transparent(&self) -> bool {
        let c = self.layout.channels();
        self.layout.has_alpha() && self.data.chunks_exact(c).any(|p| p[c - 1] != 255)
    }

    /// Drop the alpha channel in place (the caller checked it is fully opaque or wants it gone).
    pub fn strip_alpha(&mut self) {
        if !self.layout.has_alpha() {
            return;
        }
        let c = self.layout.channels();
        let n = self.width as usize * self.height as usize;
        for i in 0..n {
            for k in 0..c - 1 {
                self.data[i * (c - 1) + k] = self.data[i * c + k];
            }
        }
        self.data.truncate(n * (c - 1));
        self.data.shrink_to_fit();
        self.layout = self.layout.opaque();
    }
}

/// Why an image was not re-encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Status 1: the image is valid as far as we know, but not accepted (type, size, features).
    Refused(String),
    /// Status 2: the image could not be decoded or encoded.
    Error(String),
}

impl Failure {
    /// A refusal.
    pub fn refused(m: impl Into<String>) -> Failure {
        Failure::Refused(m.into())
    }
    /// An error.
    pub fn error(m: impl Into<String>) -> Failure {
        Failure::Error(m.into())
    }
    /// The message.
    pub fn message(&self) -> &str {
        match self {
            Failure::Refused(m) | Failure::Error(m) => m,
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Refused(m) => write!(f, "refused: {m}"),
            Failure::Error(m) => write!(f, "error: {m}"),
        }
    }
}

/// `width * height * channels`, refusing sizes outside the §5.1 limits.
pub fn buffer_len(width: u32, height: u32, channels: usize) -> Result<usize, Failure> {
    check_size(width, height)?;
    Ok(width as usize * height as usize * channels)
}

/// Refuse a side of zero or over 4096 (§5.1: larger sources are refused).
pub fn check_size(width: u32, height: u32) -> Result<(), Failure> {
    if width == 0 || height == 0 {
        return Err(Failure::error(format!("image has an empty size ({width}x{height})")));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(Failure::refused(format!("image is {width}x{height}, over the {MAX_SIDE}x{MAX_SIDE} limit")));
    }
    Ok(())
}

/// A zeroed buffer of `n` bytes, reserved fallibly.
pub fn zeroed(n: usize) -> Result<Vec<u8>, Failure> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Failure::error(format!("out of memory allocating {n} bytes")))?;
    v.resize(n, 0);
    Ok(v)
}

/// Supported input types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// PNG (and APNG: the default image).
    Png,
    /// JPEG (baseline, extended and progressive Huffman).
    Jpeg,
    /// GIF (the first frame).
    Gif,
    /// WebP (lossy, lossless, alpha; the first frame of an animation).
    Webp,
    /// AVIF (the primary item, with its alpha item).
    Avif,
}

/// Identify the image type from its first bytes. Extensions, data-URL types and HTTP headers
/// are never consulted.
pub fn sniff(b: &[u8]) -> Option<Kind> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Kind::Png);
    }
    if b.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some(Kind::Jpeg);
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        return Some(Kind::Gif);
    }
    if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return Some(Kind::Webp);
    }
    if is_avif(b) {
        return Some(Kind::Avif);
    }
    None
}

/// An ISO BMFF file whose leading `ftyp` box names the `avif` or `avis` brand.
fn is_avif(b: &[u8]) -> bool {
    if b.len() < 16 || &b[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
    if !(16..=4096).contains(&size) || size > b.len() || !size.is_multiple_of(4) {
        return false;
    }
    let brand = |x: &[u8]| x == b"avif" || x == b"avis";
    // Major brand, then the compatible brands after the minor version.
    brand(&b[8..12]) || b[16..size].chunks_exact(4).any(brand)
}

/// A decoded image with what the pipeline needs to finish it.
#[derive(Debug)]
pub struct Decoded {
    /// The first frame.
    pub pixels: Pixels,
    /// Colour description of the samples.
    pub color: color::Source,
    /// Stored orientation to apply (EXIF numbering, 1 = none).
    pub orientation: orient::Orientation,
}

/// What [`decode`] did, for tests and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Input type.
    pub kind: Kind,
    /// Source size before orientation.
    pub source_size: (u32, u32),
    /// The colour conversion applied.
    pub color: color::Applied,
    /// The orientation applied.
    pub orientation: orient::Orientation,
    /// The source carried an alpha channel.
    pub source_alpha: bool,
}

/// Decode `input`, convert it to sRGB, apply its orientation and drop a fully opaque alpha
/// channel. The input buffer is released as soon as the decoder no longer needs it.
pub fn decode(input: Vec<u8>) -> Result<(Pixels, Report), Failure> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(Failure::refused(format!("input of {} bytes is over the 10 MiB limit", input.len())));
    }
    let kind = sniff(&input).ok_or_else(|| Failure::refused("not a PNG, JPEG, GIF, WebP or AVIF image"))?;
    let d = match kind {
        Kind::Png => png::decode(input)?,
        Kind::Jpeg => jpeg::decode(input)?,
        Kind::Gif => gif::decode(input)?,
        Kind::Webp => webp::decode(input)?,
        Kind::Avif => avif::decode(input)?,
    };
    let source_size = (d.pixels.width, d.pixels.height);
    let source_alpha = d.pixels.layout.has_alpha();
    let mut pixels = d.pixels;
    if pixels.layout.has_alpha() && !pixels.any_transparent() {
        pixels.strip_alpha();
    }
    let (mut pixels, applied) = color::to_srgb(pixels, &d.color)?;
    pixels = orient::apply(pixels, d.orientation)?;
    Ok((pixels, Report { kind, source_size, color: applied, orientation: d.orientation, source_alpha }))
}

/// A re-encoded image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    /// PNG or WebP.
    pub format: Format,
    /// Output width.
    pub width: u32,
    /// Output height.
    pub height: u32,
    /// The encoded file (≤ 6 MiB).
    pub bytes: Vec<u8>,
    /// How often the image was halved to fit 6 MiB.
    pub halvings: u32,
}

/// The output format for a request (§5.1): PNG when asked or when the image has alpha.
pub fn choose_format(request: Request, pixels: &Pixels) -> Format {
    match request {
        Request::Png => Format::Png,
        Request::Auto if pixels.layout.has_alpha() => Format::Png,
        Request::Auto => Format::Webp,
    }
}

/// Encode, halving both sides while the result is over 6 MiB (at most 3 times).
pub fn encode_fitting(request: Request, mut pixels: Pixels) -> Result<Encoded, Failure> {
    let format = choose_format(request, &pixels);
    let mut halvings = 0;
    loop {
        let r = match format {
            Format::Png => encode::png(&pixels, MAX_OUTPUT_BYTES),
            Format::Webp => encode::webp(&pixels, MAX_OUTPUT_BYTES),
        };
        match r {
            Ok(bytes) => {
                return Ok(Encoded { format, width: pixels.width, height: pixels.height, bytes, halvings });
            }
            Err(encode::EncodeError::TooLarge) if halvings < MAX_HALVINGS => {
                pixels = resize::halve(&pixels)?;
                halvings += 1;
            }
            Err(encode::EncodeError::TooLarge) => {
                return Err(Failure::refused(format!(
                    "{format:?} output is over 6 MiB even at {}x{} (after {MAX_HALVINGS} halvings)",
                    pixels.width, pixels.height
                )))
            }
            Err(encode::EncodeError::Failed(m)) => return Err(Failure::error(m)),
        }
    }
}

/// Decode and re-encode one image (the whole §5.1 job for one frame).
pub fn process(request: Request, input: Vec<u8>) -> Result<Encoded, Failure> {
    let (pixels, _) = decode(input)?;
    encode_fitting(request, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some(Kind::Png));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Some(Kind::Jpeg));
        assert_eq!(sniff(b"GIF89a.."), Some(Kind::Gif));
        assert_eq!(sniff(b"GIF87a.."), Some(Kind::Gif));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(Kind::Webp));
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt "), None);
        let mut avif = vec![0, 0, 0, 0x1c];
        avif.extend_from_slice(b"ftypmif1\0\0\0\0mif1avifmiaf");
        assert_eq!(sniff(&avif), Some(Kind::Avif));
        let mut heic = vec![0, 0, 0, 0x18];
        heic.extend_from_slice(b"ftypheic\0\0\0\0mif1heic");
        assert_eq!(sniff(&heic), None, "HEIC is not AVIF");
        let mut lying = vec![0, 0, 0x10, 0];
        lying.extend_from_slice(b"ftypavif\0\0\0\0");
        assert_eq!(sniff(&lying), None, "box size beyond the input");
        for junk in [&b""[..], b"\x89PN", b"<svg xmlns", b"BM6\0", b"II*\0", b"<!DOCTYPE html>", b"\0\0\0\0"] {
            assert_eq!(sniff(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn sizes() {
        assert!(check_size(4096, 4096).is_ok());
        assert!(matches!(check_size(4097, 1), Err(Failure::Refused(_))));
        assert!(matches!(check_size(1, 1 << 20), Err(Failure::Refused(_))));
        assert!(matches!(check_size(0, 5), Err(Failure::Error(_))));
        assert_eq!(buffer_len(4096, 4096, 4).unwrap(), 64 << 20);
    }

    #[test]
    fn alpha_strip() {
        let mut p = Pixels::from_vec(2, 1, Layout::Rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        assert!(!p.any_transparent());
        p.strip_alpha();
        assert_eq!((p.layout, p.data.as_slice()), (Layout::Rgb, &[1, 2, 3, 4, 5, 6][..]));
        let g = Pixels::from_vec(2, 1, Layout::GrayAlpha, vec![9, 255, 8, 0]).unwrap();
        assert!(g.any_transparent());
        assert!(Pixels::from_vec(2, 2, Layout::Rgb, vec![0; 11]).is_err());
    }

    #[test]
    fn formats() {
        let opaque = Pixels::new(1, 1, Layout::Rgb).unwrap();
        let alpha = Pixels::new(1, 1, Layout::Rgba).unwrap();
        assert_eq!(choose_format(Request::Auto, &opaque), Format::Webp);
        assert_eq!(choose_format(Request::Auto, &alpha), Format::Png);
        assert_eq!(choose_format(Request::Png, &opaque), Format::Png);
    }
}
