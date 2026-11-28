// SPDX-License-Identifier: GPL-2.0-or-later
//! Shared test helpers: fixtures, synthetic attack files, and checks on re-encoded output.
//!
//! Fixtures are made by `tests/fixtures/generate.py` (Pillow + ffmpeg). Most are 64x48 copies of
//! one pattern whose top-left 8x8 block is pure red; images with metadata carry the marker
//! `BATHYS-SECRET` in every metadata field (EXIF strings, GPS, XMP, text chunks, comments,
//! trailing data), which must never reach an output.

#![allow(dead_code)]

use std::path::PathBuf;

use bathys_media::codec::{self, Layout, Pixels};
use bathys_media::frame::Format;

/// Marker placed in every metadata field of the fixtures.
pub const SECRET: &[u8] = b"BATHYS-SECRET";

/// A fixture's bytes.
pub fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// What a valid fixture must turn into.
pub struct Expect {
    pub name: &'static str,
    /// Displayed size.
    pub size: (u32, u32),
    /// Has (non-opaque) alpha: the auto request gives PNG.
    pub alpha: bool,
    /// Where the red marker block is shown: `Some((x, y))` of a pixel inside it.
    pub red_at: Option<(u32, u32)>,
}

const fn e(name: &'static str, size: (u32, u32), alpha: bool, red_at: Option<(u32, u32)>) -> Expect {
    Expect { name, size, alpha, red_at }
}

/// Every valid fixture.
pub const VALID: &[Expect] = &[
    e("png_rgb.png", (64, 48), false, Some((3, 3))),
    e("png_rgba.png", (64, 48), true, Some((3, 3))),
    e("png_gray.png", (64, 48), false, None),
    e("png_palette_trns.png", (64, 48), true, None),
    e("png_16bit.png", (64, 48), false, Some((3, 3))),
    e("png_interlaced.png", (64, 48), false, Some((3, 3))),
    e("apng.png", (32, 24), false, Some((16, 12))),
    // eXIf orientation 6: the stored top-left block is shown top-right.
    e("png_metadata.png", (48, 64), false, Some((44, 3))),
    e("png_p3.png", (16, 16), false, None),
    e("png_bad_icc.png", (16, 16), false, None),
    e("png_gamma1.png", (4, 4), false, None),
    e("png_gray_icc.png", (16, 16), false, None),
    e("jpeg_baseline.jpg", (64, 48), false, Some((3, 3))),
    e("jpeg_progressive.jpg", (64, 48), false, Some((3, 3))),
    e("jpeg_gray.jpg", (64, 48), false, None),
    e("jpeg_cmyk.jpg", (64, 48), false, Some((3, 3))),
    e("jpeg_444.jpg", (64, 48), false, Some((3, 3))),
    e("jpeg_exif_gps.jpg", (48, 64), false, Some((44, 3))),
    e("jpeg_p3.jpg", (16, 16), false, None),
    e("webp_lossy.webp", (64, 48), false, Some((3, 3))),
    e("webp_lossless_alpha.webp", (64, 48), true, Some((3, 3))),
    e("webp_lossy_alpha.webp", (64, 48), true, Some((3, 3))),
    e("webp_animated.webp", (32, 24), false, Some((16, 12))),
    e("webp_exif.webp", (48, 64), false, Some((44, 3))),
    e("webp_p3.webp", (16, 16), false, None),
    e("gif_static.gif", (64, 48), false, Some((3, 3))),
    e("gif_animated.gif", (32, 24), false, Some((16, 12))),
    e("gif_transparent.gif", (16, 16), true, None),
    e("avif_rgb.avif", (64, 48), false, Some((3, 3))),
    e("avif_alpha.avif", (64, 48), true, Some((3, 3))),
    e("avif_10bit.avif", (64, 48), false, Some((3, 3))),
    e("avif_444.avif", (64, 48), false, Some((3, 3))),
    e("avif_gray.avif", (64, 48), false, None),
    e("avif_exif.avif", (48, 64), false, Some((44, 3))),
    // Polyglots decode as the image they start with; the rest is dropped.
    e("polyglot_gifar.gif", (64, 48), false, Some((3, 3))),
    e("polyglot_jpeg_html.jpg", (64, 48), false, Some((3, 3))),
    e("polyglot_png_zip.png", (64, 48), false, Some((3, 3))),
];

/// Files that are not images of a supported type: refused by sniffing.
pub const IMPOSTORS: &[&str] = &["impostor_html.png", "impostor_svg.png", "impostor_bmp.jpg"];

/// Byte strings that must not appear in any output.
pub fn forbidden() -> Vec<&'static [u8]> {
    vec![
        SECRET,
        b"Exif",
        b"<script",
        b"<?php",
        b"<html",
        b"PK\x03\x04",
        b"xmpmeta",
        b"ICC_PROFILE",
        b"iCCP",
        b"eXIf",
        b"tEXt",
    ]
}

/// Check an encoded output's structure: PNG with only IHDR/IDAT/IEND (CRCs valid), or a
/// simple-format lossy WebP with exactly one `VP8 ` chunk. Returns the size from its header.
pub fn check_structure(format: Format, b: &[u8]) -> (u32, u32) {
    for f in forbidden() {
        assert!(!b.windows(f.len()).any(|w| w == f), "output contains {:?}", String::from_utf8_lossy(f));
    }
    match format {
        Format::Png => {
            assert!(b.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG signature");
            let mut i = 8;
            let mut kinds = Vec::new();
            while i < b.len() {
                let len = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
                let kind = &b[i + 4..i + 8];
                let crc = u32::from_be_bytes(b[i + 8 + len..i + 12 + len].try_into().unwrap());
                let mut h = crc32fast::Hasher::new();
                h.update(&b[i + 4..i + 8 + len]);
                assert_eq!(h.finalize(), crc, "chunk CRC");
                kinds.push(kind.to_vec());
                i += 12 + len;
            }
            assert_eq!(i, b.len(), "nothing after IEND");
            assert_eq!(kinds.first().unwrap(), b"IHDR");
            assert_eq!(kinds.last().unwrap(), b"IEND");
            for k in &kinds[1..kinds.len() - 1] {
                assert_eq!(k, b"IDAT", "only IDAT between IHDR and IEND");
            }
            (u32::from_be_bytes(b[16..20].try_into().unwrap()), u32::from_be_bytes(b[20..24].try_into().unwrap()))
        }
        Format::Webp => {
            assert_eq!(&b[0..4], b"RIFF");
            assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize + 8, b.len(), "RIFF size");
            assert_eq!(&b[8..16], b"WEBPVP8 ", "simple lossy WebP");
            let chunk = u32::from_le_bytes(b[16..20].try_into().unwrap()) as usize;
            assert!(20 + chunk + (chunk & 1) == b.len(), "exactly one chunk");
            // VP8 key frame header: start code then 14-bit sizes.
            assert_eq!(&b[23..26], &[0x9d, 0x01, 0x2a]);
            let w = u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3fff);
            let h = u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3fff);
            (w, h)
        }
    }
}

/// Decode an output again (with this crate's decoders) for pixel checks.
pub fn redecode(b: &[u8]) -> Pixels {
    codec::decode(b.to_vec()).expect("output decodes").0
}

/// RGB of pixel (x, y).
pub fn rgb_at(p: &Pixels, x: u32, y: u32) -> [u8; 3] {
    let c = p.layout.channels();
    let i = ((y * p.width + x) as usize) * c;
    match p.layout {
        Layout::Gray | Layout::GrayAlpha => [p.data[i]; 3],
        Layout::Rgb | Layout::Rgba => [p.data[i], p.data[i + 1], p.data[i + 2]],
    }
}

/// Is the pixel close to pure red?
pub fn is_red(px: [u8; 3]) -> bool {
    px[0] > 200 && px[1] < 60 && px[2] < 60
}

/// A PNG chunk.
pub fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(data);
    let mut h = crc32fast::Hasher::new();
    h.update(kind);
    h.update(data);
    v.extend_from_slice(&h.finalize().to_be_bytes());
    v
}

/// zlib (stored blocks only) of `data`: lets the tests build PNGs without a compressor.
pub fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut v = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = if data.is_empty() { vec![&[][..]] } else { data.chunks(65535).collect() };
    for (i, c) in chunks.iter().enumerate() {
        v.push(u8::from(i + 1 == chunks.len()));
        v.extend_from_slice(&(c.len() as u16).to_le_bytes());
        v.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        v.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    v.extend_from_slice(&((b << 16) | a).to_be_bytes());
    v
}

/// zlib of `n` zero bytes, compressed (a deflate bomb: about 1 KiB per MiB).
pub fn zlib_zeros(n: usize) -> Vec<u8> {
    let mut c = fdeflate::Compressor::new(Vec::new()).unwrap();
    let block = vec![0u8; 1 << 20];
    let mut left = n;
    while left > 0 {
        let k = left.min(block.len());
        c.write_data(&block[..k]).unwrap();
        left -= k;
    }
    c.finish().unwrap()
}

/// A PNG with the given IHDR fields and IDAT payload (already zlib).
pub fn png_file(w: u32, h: u32, depth: u8, color: u8, chunks: &[(&[u8; 4], Vec<u8>)], idat: &[u8]) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color, 0, 0, 0]);
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(png_chunk(b"IHDR", &ihdr));
    for (k, d) in chunks {
        v.extend(png_chunk(k, d));
    }
    v.extend(png_chunk(b"IDAT", idat));
    v.extend(png_chunk(b"IEND", &[]));
    v
}

/// The classic PNG bomb: a huge IHDR and a few bytes of IDAT.
pub fn png_bomb_huge() -> Vec<u8> {
    png_file(100_000, 100_000, 8, 6, &[], &zlib_stored(&[0; 64]))
}

/// A 4096x4096 RGBA PNG of zeros in about 70 KiB: within the limits, decodes to 64 MiB.
pub fn png_bomb_4096() -> Vec<u8> {
    let row = 1 + 4096 * 4;
    png_file(4096, 4096, 8, 6, &[], &zlib_zeros(row * 4096))
}

/// A tiny valid PNG whose iCCP inflates to 64 MiB (an ICC zlib bomb).
pub fn png_iccp_bomb() -> Vec<u8> {
    let mut iccp = b"bomb\0\0".to_vec();
    iccp.extend(zlib_zeros(64 << 20));
    png_file(1, 1, 8, 0, &[(b"iCCP", iccp)], &zlib_stored(&[0, 7]))
}

/// A JPEG whose SOF announces `w`x`h` (patched from a real fixture).
pub fn jpeg_with_size(w: u16, h: u16) -> Vec<u8> {
    let mut j = fixture("jpeg_baseline.jpg");
    let pos = j.windows(2).position(|x| x == [0xff, 0xc0]).expect("SOF0");
    j[pos + 5..pos + 7].copy_from_slice(&h.to_be_bytes());
    j[pos + 7..pos + 9].copy_from_slice(&w.to_be_bytes());
    j
}

/// A GIF whose logical screen and first frame are `w`x`h` with a few bytes of LZW data.
pub fn gif_with_size(w: u16, h: u16) -> Vec<u8> {
    let mut g = b"GIF89a".to_vec();
    g.extend_from_slice(&w.to_le_bytes());
    g.extend_from_slice(&h.to_le_bytes());
    g.extend_from_slice(&[0x80, 0, 0]); // global table of 2 colours
    g.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
    g.push(0x2c);
    g.extend_from_slice(&[0, 0, 0, 0]);
    g.extend_from_slice(&w.to_le_bytes());
    g.extend_from_slice(&h.to_le_bytes());
    g.push(0);
    g.extend_from_slice(&[2, 2, 0x4c, 0x01, 0]); // min code size 2, one tiny sub-block
    g.push(0x3b);
    g
}

/// A lossless WebP whose VP8L header announces `w`x`h` (1..=16383), followed by a few bytes
/// of (meaningless) image data.
pub fn webp_with_size(w: u32, h: u32) -> Vec<u8> {
    let bits = (w - 1) | ((h - 1) << 14);
    let mut vp8l = vec![0x2f];
    vp8l.extend_from_slice(&bits.to_le_bytes());
    vp8l.extend_from_slice(&[0; 11]);
    let mut body = b"WEBPVP8L".to_vec();
    body.extend_from_slice(&(vp8l.len() as u32).to_le_bytes());
    body.extend(vp8l);
    let mut v = b"RIFF".to_vec();
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend(body);
    v
}

/// An AVIF fixture with its `ispe` patched to `w`x`h`.
pub fn avif_with_ispe(w: u32, h: u32) -> Vec<u8> {
    let mut a = fixture("avif_rgb.avif");
    let pos = a.windows(4).position(|x| x == b"ispe").expect("ispe box");
    // type(4) version+flags(4) width(4) height(4)
    a[pos + 8..pos + 12].copy_from_slice(&w.to_be_bytes());
    a[pos + 12..pos + 16].copy_from_slice(&h.to_be_bytes());
    a
}

/// Deterministic photo-like RGB pixels (smooth gradients, texture and mild noise).
pub fn photo(w: u32, h: u32) -> Pixels {
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    let mut s = 0x9e37_79b9u32;
    for y in 0..h {
        for x in 0..w {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let n = (s & 15) as i32 - 8;
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            let wave = ((fx * 37.0).sin() * (fy * 23.0).cos() * 40.0) as i32;
            let r = (fx * 200.0) as i32 + wave + n;
            let g = (fy * 180.0) as i32 + 30 - wave / 2 + n;
            let b = ((fx + fy) * 90.0) as i32 + 40 + n;
            data.extend_from_slice(&[r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8]);
        }
    }
    Pixels::from_vec(w, h, Layout::Rgb, data).unwrap()
}

/// Noise (incompressible) pixels.
pub fn noise(w: u32, h: u32, layout: Layout) -> Pixels {
    let mut s = 0x1234_5678u32;
    let n = (w * h) as usize * layout.channels();
    let data = (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s >> 7) as u8
        })
        .collect();
    Pixels::from_vec(w, h, layout, data).unwrap()
}

/// Encode RGB pixels as JPEG (test-only encoder; 4:2:0).
pub fn jpeg(p: &Pixels, quality: u8, progressive: bool) -> Vec<u8> {
    jpeg_sampled(p, quality, progressive, jpeg_encoder::SamplingFactor::R_4_2_0)
}

/// Encode RGB pixels as JPEG with the given chroma sampling.
pub fn jpeg_sampled(p: &Pixels, quality: u8, progressive: bool, sampling: jpeg_encoder::SamplingFactor) -> Vec<u8> {
    assert_eq!(p.layout, Layout::Rgb);
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, quality);
    enc.set_progressive(progressive);
    enc.set_sampling_factor(sampling);
    enc.encode(&p.data, p.width as u16, p.height as u16, jpeg_encoder::ColorType::Rgb).unwrap();
    out
}

/// Damaged variants of `input`: prefixes and random bit flips.
pub fn damaged(input: &[u8], flips: usize) -> Vec<Vec<u8>> {
    let mut cases: Vec<Vec<u8>> = Vec::new();
    for frac in [1, 5, 10, 25, 50, 75, 90, 99] {
        cases.push(input[..input.len() * frac / 100].to_vec());
    }
    cases.push(input[..input.len() - 1].to_vec());
    let mut s = 0x2545_f491u32 ^ input.len() as u32;
    for _ in 0..flips {
        let mut c = input.to_vec();
        for _ in 0..4 {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let i = (s as usize) % c.len();
            c[i] ^= 1 << (s >> 29);
        }
        cases.push(c);
    }
    cases
}

/// A `w`x`h` GIF of horizontal colour bands (palette of 4).
pub fn gif_bands(w: u16, h: u16) -> Vec<u8> {
    let palette = [255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, w, h, &palette).unwrap();
        let px: Vec<u8> = (0..usize::from(w) * usize::from(h)).map(|i| ((i / usize::from(w) / 64) % 4) as u8).collect();
        let frame = gif::Frame::from_indexed_pixels(w, h, px, None);
        enc.write_frame(&frame).unwrap();
    }
    out
}
