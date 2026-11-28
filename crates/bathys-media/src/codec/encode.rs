// SPDX-License-Identifier: GPL-2.0-or-later
//! Encoders. Both write pixels and nothing else, and both stop as soon as the output would pass
//! the size cap, so an image that needs halving costs no memory beyond the cap.
//!
//! - PNG: written here: signature, IHDR (8-bit gray, gray+alpha, RGB or RGBA, no interlace),
//!   IDAT chunks of zlib data from fdeflate, IEND. Rows are filtered with a per-row choice of
//!   Sub, Up or Paeth (smallest sum of absolute differences).
//! - WebP: libwebp's lossy encoder at quality 90 on RGB samples (alpha images go to PNG), which
//!   writes a simple-format file (`RIFF`/`WEBP`/`VP8 `): no `VP8X`, ICCP, EXIF or XMP chunk.

use std::io::Write;

use super::{Layout, Pixels};

/// Lossy WebP quality (§5.1).
pub const WEBP_QUALITY: f32 = 90.0;
/// libwebp effort (0 fastest … 6 smallest) for images up to [`WEBP_FAST_ABOVE_PIXELS`].
pub const WEBP_METHOD: i32 = 2;
/// Larger images use method 0 (about 30 % faster, similar size at quality 90): without SIMD in
/// wasm, encoding dominates and a 4096×4096 photo must still fit the 2 s budget.
pub const WEBP_FAST_ABOVE_PIXELS: u64 = 4 << 20;
/// Method used above [`WEBP_FAST_ABOVE_PIXELS`].
pub const WEBP_FAST_METHOD: i32 = 0;
/// Size of the IDAT chunks.
const IDAT_CHUNK: usize = 64 << 10;

/// Why an encoding produced nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    /// The output would exceed the cap (halve and try again).
    TooLarge,
    /// The encoder failed.
    Failed(String),
}

/// A `Vec` that refuses to grow past `cap`.
struct Capped {
    buf: Vec<u8>,
    cap: usize,
    over: bool,
}

impl Capped {
    fn new(cap: usize) -> Capped {
        Capped { buf: Vec::new(), cap, over: false }
    }

    fn push(&mut self, data: &[u8]) -> bool {
        if self.over || self.buf.len() + data.len() > self.cap {
            self.over = true;
            return false;
        }
        if self.buf.try_reserve(data.len()).is_err() {
            self.over = true;
            return false;
        }
        self.buf.extend_from_slice(data);
        true
    }
}

impl Write for Capped {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.push(data) {
            Ok(data.len())
        } else {
            Err(std::io::Error::other("output cap reached"))
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn chunk(out: &mut Capped, kind: &[u8; 4], data: &[u8]) -> bool {
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    out.push(&(data.len() as u32).to_be_bytes())
        && out.push(kind)
        && out.push(data)
        && out.push(&crc.finalize().to_be_bytes())
}

/// Collects zlib output into IDAT chunks.
struct Idat<'a> {
    out: &'a mut Capped,
    pending: Vec<u8>,
}

impl Write for Idat<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.pending.extend_from_slice(data);
        while self.pending.len() >= IDAT_CHUNK {
            if !chunk(self.out, b"IDAT", &self.pending[..IDAT_CHUNK]) {
                return Err(std::io::Error::other("output cap reached"));
            }
            self.pending.drain(..IDAT_CHUNK);
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if !self.pending.is_empty() {
            if !chunk(self.out, b"IDAT", &self.pending) {
                return Err(std::io::Error::other("output cap reached"));
            }
            self.pending.clear();
        }
        Ok(())
    }
}

/// Encode as PNG, at most `cap` bytes.
pub fn png(p: &Pixels, cap: usize) -> Result<Vec<u8>, EncodeError> {
    let color_type = match p.layout {
        Layout::Gray => 0u8,
        Layout::Rgb => 2,
        Layout::GrayAlpha => 4,
        Layout::Rgba => 6,
    };
    let mut out = Capped::new(cap);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&p.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&p.height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = color_type;
    if !(out.push(b"\x89PNG\r\n\x1a\n") && chunk(&mut out, b"IHDR", &ihdr)) {
        return Err(EncodeError::TooLarge);
    }
    let bpp = p.layout.channels();
    let stride = p.stride();
    let result = (|| -> std::io::Result<()> {
        let idat = Idat { out: &mut out, pending: Vec::with_capacity(IDAT_CHUNK * 2) };
        let mut z = fdeflate::Compressor::new(idat)?;
        let zero = vec![0u8; stride];
        let mut cand = [vec![0u8; stride + 1], vec![0u8; stride + 1], vec![0u8; stride + 1]];
        for (y, row) in p.data.chunks_exact(stride).enumerate() {
            let prev = if y == 0 { &zero[..] } else { &p.data[(y - 1) * stride..y * stride] };
            let best = filter_row(row, prev, bpp, &mut cand);
            z.write_data(&cand[best])?;
        }
        let mut idat = z.finish()?;
        idat.flush()
    })();
    match result {
        Ok(()) if chunk(&mut out, b"IEND", &[]) => Ok(out.buf),
        _ if out.over => Err(EncodeError::TooLarge),
        Ok(()) => Err(EncodeError::TooLarge),
        Err(e) => Err(EncodeError::Failed(format!("PNG encoder: {e}"))),
    }
}

/// Filter one row three ways (Sub, Up, Paeth) into `cand` and return the index of the one with
/// the smallest sum of absolute (signed) values. Each candidate starts with its filter byte.
fn filter_row(row: &[u8], prev: &[u8], bpp: usize, cand: &mut [Vec<u8>; 3]) -> usize {
    let [sub, up, paeth] = cand;
    sub[0] = 1;
    up[0] = 2;
    paeth[0] = 4;
    let (mut s_sub, mut s_up, mut s_paeth) = (0u64, 0u64, 0u64);
    let cost = |v: u8| u64::from((v as i8).unsigned_abs());
    for i in 0..row.len() {
        let a = if i >= bpp { row[i - bpp] } else { 0 };
        let b = prev[i];
        let c = if i >= bpp { prev[i - bpp] } else { 0 };
        let x = row[i];
        let vs = x.wrapping_sub(a);
        let vu = x.wrapping_sub(b);
        let vp = x.wrapping_sub(paeth_predictor(a, b, c));
        sub[i + 1] = vs;
        up[i + 1] = vu;
        paeth[i + 1] = vp;
        s_sub += cost(vs);
        s_up += cost(vu);
        s_paeth += cost(vp);
    }
    if s_paeth <= s_sub && s_paeth <= s_up {
        2
    } else if s_up <= s_sub {
        1
    } else {
        0
    }
}

#[inline]
fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let pa = (p - i16::from(a)).abs();
    let pb = (p - i16::from(b)).abs();
    let pc = (p - i16::from(c)).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// libwebp writer: append to the [`Capped`] in `custom_ptr`, failing past the cap.
unsafe extern "C" fn webp_write(data: *const u8, size: usize, pic: *const libwebp_sys::WebPPicture) -> std::ffi::c_int {
    // SAFETY: libwebp passes back the picture we set up in `webp`, whose `custom_ptr` points to
    // a live `Capped` for the duration of `WebPEncode`; `data` is valid for `size` bytes.
    unsafe {
        let out = &mut *((*pic).custom_ptr as *mut Capped);
        if size == 0 {
            return 1;
        }
        let bytes = std::slice::from_raw_parts(data, size);
        i32::from(out.push(bytes))
    }
}

/// Encode as lossy WebP (quality 90), at most `cap` bytes. `p` must not have alpha.
pub fn webp(p: &Pixels, cap: usize) -> Result<Vec<u8>, EncodeError> {
    use libwebp_sys as w;
    // Gray samples are expanded to RGB for the import (and released right after it).
    let mut expanded: Option<Vec<u8>> = None;
    match p.layout {
        Layout::Rgb => {}
        Layout::Gray => {
            let mut v = super::zeroed(p.data.len() * 3).map_err(|f| EncodeError::Failed(f.message().to_owned()))?;
            for (o, g) in v.chunks_exact_mut(3).zip(&p.data) {
                o.fill(*g);
            }
            expanded = Some(v);
        }
        Layout::GrayAlpha | Layout::Rgba => return Err(EncodeError::Failed("WebP output is for opaque images".into())),
    }
    let rgb = expanded.as_deref().unwrap_or(&p.data).as_ptr();
    let mut out = Capped::new(cap);
    // SAFETY: the config and picture are initialised by libwebp's own init functions before use;
    // the RGB buffer outlives the import; the picture is freed on every path after init.
    unsafe {
        let mut config = std::mem::MaybeUninit::<w::WebPConfig>::uninit();
        if w::WebPConfigInitInternal(
            config.as_mut_ptr(),
            w::WebPPreset::WEBP_PRESET_DEFAULT,
            WEBP_QUALITY,
            w::WEBP_ENCODER_ABI_VERSION as i32,
        ) == 0
        {
            return Err(EncodeError::Failed("libwebp config init failed".into()));
        }
        let mut config = config.assume_init();
        config.method = if u64::from(p.width) * u64::from(p.height) > WEBP_FAST_ABOVE_PIXELS {
            WEBP_FAST_METHOD
        } else {
            WEBP_METHOD
        };
        config.thread_level = 0;
        // Allow some quality loss rather than overflowing the 512 KiB first partition (huge,
        // noisy images at method 0); an overflow that still happens is treated as "too large".
        config.partition_limit = 50;
        if w::WebPValidateConfig(&config) == 0 {
            return Err(EncodeError::Failed("libwebp rejected its config".into()));
        }
        let mut pic = std::mem::MaybeUninit::<w::WebPPicture>::uninit();
        if w::WebPPictureInitInternal(pic.as_mut_ptr(), w::WEBP_ENCODER_ABI_VERSION as i32) == 0 {
            return Err(EncodeError::Failed("libwebp picture init failed".into()));
        }
        let mut pic = pic.assume_init();
        pic.use_argb = 0;
        pic.width = p.width as i32;
        pic.height = p.height as i32;
        let imported = w::WebPPictureImportRGB(&mut pic, rgb, (p.width * 3) as i32);
        drop(expanded.take());
        if imported == 0 {
            w::WebPPictureFree(&mut pic);
            return Err(EncodeError::Failed("libwebp could not import the pixels (out of memory?)".into()));
        }
        pic.writer = Some(webp_write);
        pic.custom_ptr = (&mut out as *mut Capped).cast();
        let ok = w::WebPEncode(&config, &mut pic);
        let err = pic.error_code;
        w::WebPPictureFree(&mut pic);
        if ok != 0 && !out.over {
            Ok(out.buf)
        } else if out.over || err == w::WebPEncodingError::VP8_ENC_ERROR_PARTITION0_OVERFLOW {
            Err(EncodeError::TooLarge)
        } else {
            Err(EncodeError::Failed(format!("libwebp encoding failed ({err:?})")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: u32, h: u32, layout: Layout) -> Pixels {
        let mut s = 0x1234_5678u32;
        let n = (w * h) as usize * layout.channels();
        let data = (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s as u8
            })
            .collect();
        Pixels::from_vec(w, h, layout, data).unwrap()
    }

    #[test]
    fn png_chunks_are_minimal_and_capped() {
        for layout in [Layout::Gray, Layout::GrayAlpha, Layout::Rgb, Layout::Rgba] {
            let p = noise(37, 23, layout);
            let out = png(&p, 1 << 20).unwrap();
            assert!(out.starts_with(b"\x89PNG\r\n\x1a\n"));
            let mut kinds = Vec::new();
            let mut i = 8;
            while i < out.len() {
                let len = u32::from_be_bytes(out[i..i + 4].try_into().unwrap()) as usize;
                kinds.push(String::from_utf8_lossy(&out[i + 4..i + 8]).into_owned());
                i += 12 + len;
            }
            assert_eq!(i, out.len());
            assert_eq!(kinds.first().map(String::as_str), Some("IHDR"));
            assert_eq!(kinds.last().map(String::as_str), Some("IEND"));
            assert!(kinds[1..kinds.len() - 1].iter().all(|k| k == "IDAT"), "{kinds:?}");
            assert_eq!(png(&p, out.len()).unwrap(), out, "exactly at the cap");
            assert_eq!(png(&p, out.len() - 1), Err(EncodeError::TooLarge));
            assert_eq!(png(&p, 10), Err(EncodeError::TooLarge));
        }
    }

    #[test]
    fn webp_is_simple_lossy_and_capped() {
        let p = noise(64, 48, Layout::Rgb);
        let out = webp(&p, 1 << 20).unwrap();
        assert_eq!(&out[0..4], b"RIFF");
        assert_eq!(&out[8..16], b"WEBPVP8 ");
        assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()) as usize + 8, out.len());
        assert_eq!(webp(&p, 100), Err(EncodeError::TooLarge));
        let g = noise(16, 16, Layout::Gray);
        assert_eq!(&webp(&g, 1 << 20).unwrap()[8..16], b"WEBPVP8 ");
        assert!(matches!(webp(&noise(4, 4, Layout::Rgba), 1 << 20), Err(EncodeError::Failed(_))));
    }

    #[test]
    fn paeth() {
        assert_eq!(paeth_predictor(10, 20, 10), 20);
        assert_eq!(paeth_predictor(20, 10, 10), 20);
        assert_eq!(paeth_predictor(10, 10, 20), 10);
        assert_eq!(paeth_predictor(0, 0, 0), 0);
    }
}
