// SPDX-License-Identifier: GPL-2.0-or-later
//! AVIF: the container is parsed by mp4parse (Firefox's ISO BMFF/HEIF parser) and the AV1
//! payloads decoded by rav1d (the Rust port of dav1d), both pure Rust.
//!
//! - The primary item's `ispe` size is checked before any AV1 data is decoded, and rav1d's own
//!   frame size limit is set to 4096×4096, so a header that lies about the size is still caught.
//! - Only the primary item is decoded (with its alpha auxiliary item, straight or premultiplied).
//!   Grid (tiled) images and items with essential unsupported properties are refused. An
//!   image sequence (`avis`) yields its primary still item; a file with only a track is refused.
//! - YUV is converted with the matrix and range of the container's `nclx` box, else the AV1
//!   sequence header (BT.601 when unspecified, as libavif does); chroma is upsampled by
//!   replication. 10- and 12-bit samples are scaled to 8 bits.
//! - An ICC profile in `colr` is applied, else the `nclx` (or sequence header) primaries and
//!   transfer. `irot` and `imir` are applied in that order (MIAF).

use std::io::Cursor;
use std::ptr::NonNull;

use mp4parse::{Feature, ImageMirror, ImageRotation, ParseStrictness};
use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{Dav1dContext, Dav1dSettings};
use rav1d::include::dav1d::headers::{
    DAV1D_MC_BT2020_NCL, DAV1D_MC_BT470BG, DAV1D_MC_BT601, DAV1D_MC_BT709, DAV1D_MC_FCC, DAV1D_MC_IDENTITY,
    DAV1D_MC_SMPTE240, DAV1D_MC_UNKNOWN, DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422,
    DAV1D_PIXEL_LAYOUT_I444,
};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib as dav1d;

use super::color::Source;
use super::orient::Orientation;
use super::{check_size, Decoded, Failure, Layout, Pixels};

use crate::frame::MAX_SIDE;

/// Mirror of mp4parse's `#[repr(C)]` `ImageSpatialExtentsProperty` (its fields are private).
#[repr(C)]
struct Ispe {
    width: u32,
    height: u32,
}

/// Mirror of mp4parse's `#[repr(C)]` `NclxColourInformation`.
#[repr(C)]
struct Nclx {
    primaries: u8,
    transfer: u8,
    matrix: u8,
    full_range: bool,
}

/// YUV interpretation.
#[derive(Debug, Clone, Copy)]
struct Yuv {
    matrix: u32,
    full_range: bool,
}

/// Decode an AVIF.
pub fn decode(input: Vec<u8>) -> Result<Decoded, Failure> {
    let ctx = mp4parse::read_avif(&mut Cursor::new(&input[..]), ParseStrictness::Normal)
        .map_err(|e| Failure::error(format!("AVIF: {e:?}")))?;
    drop(input);
    let Some(color_obu) = ctx.primary_item_coded_data() else {
        let why = if ctx.unsupported_features.contains(Feature::Grid) {
            "AVIF grid (tiled) images are not supported"
        } else {
            "AVIF has no supported primary image"
        };
        return Err(Failure::refused(why));
    };
    let ispe = ctx.spatial_extents_ptr().map_err(|e| Failure::error(format!("AVIF ispe: {e:?}")))?;
    if !ispe.is_null() {
        // SAFETY: mp4parse returns a pointer into `ctx` (alive here) to a `#[repr(C)]` struct
        // with exactly the fields of `Ispe`.
        let ispe = unsafe { &*ispe.cast::<Ispe>() };
        check_size(ispe.width, ispe.height)?;
    }
    let nclx = match ctx.nclx_colour_information_ptr() {
        Some(Ok(p)) if !p.is_null() => {
            // SAFETY: as above, a `#[repr(C)]` struct with the fields of `Nclx`.
            let n = unsafe { &*p.cast::<Nclx>() };
            Some((n.primaries, n.transfer, n.matrix, n.full_range))
        }
        _ => None,
    };
    let icc = match ctx.icc_colour_information() {
        Some(Ok(b)) => Some(b.to_vec()),
        _ => None,
    };
    let rotation = ctx.image_rotation().unwrap_or(ImageRotation::D0);
    let mirror = match ctx.image_mirror_ptr() {
        // SAFETY: a pointer into `ctx` (alive here) to the property, or null.
        Ok(p) if !p.is_null() => Some(match unsafe { &*p } {
            ImageMirror::LeftRight => Orientation::FlipH,
            ImageMirror::TopBottom => Orientation::FlipV,
        }),
        _ => None,
    };
    let premultiplied = ctx.premultiplied_alpha;

    let color_pic = decode_av1(color_obu)?;
    let (w, h) = (color_pic.width(), color_pic.height());
    check_size(w, h)?;
    let seq = color_pic.seq();
    let yuv = match nclx {
        Some((_, _, m, full)) => Yuv { matrix: u32::from(m), full_range: full },
        None => Yuv { matrix: seq.0, full_range: seq.1 },
    };
    let mut pixels = color_pic.to_pixels(yuv)?;
    drop(color_pic);

    if let Some(alpha_obu) = ctx.alpha_item_coded_data() {
        let a = decode_av1(alpha_obu)?;
        if (a.width(), a.height()) != (w, h) {
            return Err(Failure::error("AVIF alpha item size differs from the image"));
        }
        let alpha = a.luma_plane()?;
        drop(a);
        pixels = attach_alpha(pixels, &alpha, premultiplied)?;
    }

    let color = match icc {
        Some(icc) => Source::Icc(icc),
        None => {
            let (p, t) = match nclx {
                Some((p, t, _, _)) => (p, t),
                None => (seq.2, seq.3),
            };
            Source::Cicp { primaries: p, transfer: t }
        }
    };
    let rot = match rotation {
        ImageRotation::D0 => Orientation::Normal,
        // irot angles are anti-clockwise.
        ImageRotation::D90 => Orientation::Rotate270,
        ImageRotation::D180 => Orientation::Rotate180,
        ImageRotation::D270 => Orientation::Rotate90,
    };
    let orientation = match mirror {
        None => rot,
        Some(m) => rot.then(m),
    };
    Ok(Decoded { pixels, color, orientation })
}

/// An open rav1d decoder.
struct Context(Option<Dav1dContext>);

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: the context came from `dav1d_open` and is closed once.
        unsafe { dav1d::dav1d_close(NonNull::new(&mut self.0)) };
    }
}

/// A decoded picture (unreferenced on drop).
struct Picture(Dav1dPicture);

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the picture was filled by `dav1d_get_picture` (or is the default, which unref
        // accepts).
        unsafe { dav1d::dav1d_picture_unref(NonNull::new(&mut self.0)) };
    }
}

fn eagain() -> i32 {
    -libc::EAGAIN
}

/// Decode one AV1 image item (an OBU stream with a sequence header and one frame).
fn decode_av1(obu: &[u8]) -> Result<Picture, Failure> {
    let fail = |what: &str, r: i32| Failure::error(format!("AV1 {what} failed ({r})"));
    // SAFETY: every dav1d call below gets pointers to live, initialised values of the types it
    // expects; the context and data are released by their guards or explicitly on every path.
    unsafe {
        let mut s = std::mem::MaybeUninit::<Dav1dSettings>::uninit();
        dav1d::dav1d_default_settings(NonNull::new(s.as_mut_ptr()).expect("non-null"));
        let mut s = s.assume_init();
        s.n_threads = 1;
        s.max_frame_delay = 1;
        s.frame_size_limit = MAX_SIDE * MAX_SIDE;
        s.all_layers = 0;
        s.apply_grain = 1;
        let mut ctx = Context(None);
        let r = dav1d::dav1d_open(NonNull::new(&mut ctx.0), NonNull::new(&mut s)).0;
        if r != 0 || ctx.0.is_none() {
            return Err(fail("decoder open", r));
        }
        let mut data = Dav1dData::default();
        let buf = dav1d::dav1d_data_create(NonNull::new(&mut data), obu.len());
        if buf.is_null() {
            return Err(Failure::error("AV1: out of memory for the bitstream"));
        }
        std::ptr::copy_nonoverlapping(obu.as_ptr(), buf, obu.len());
        let mut pic = Picture(Dav1dPicture::default());
        let mut result = Err(Failure::error("AV1 stream holds no picture"));
        for _ in 0..64 {
            if data.sz > 0 {
                let r = dav1d::dav1d_send_data(ctx.0, NonNull::new(&mut data)).0;
                if r != 0 && r != eagain() {
                    result = Err(fail("decode", r));
                    break;
                }
            }
            let r = dav1d::dav1d_get_picture(ctx.0, NonNull::new(&mut pic.0)).0;
            if r == 0 {
                result = Ok(());
                break;
            }
            if r != eagain() {
                result = Err(fail("decode", r));
                break;
            }
            if data.sz == 0 {
                break;
            }
        }
        if data.sz > 0 {
            dav1d::dav1d_data_unref(NonNull::new(&mut data));
        }
        result?;
        drop(ctx);
        if pic.0.data[0].is_none() || pic.0.seq_hdr.is_none() {
            return Err(Failure::error("AV1 picture without planes"));
        }
        Ok(pic)
    }
}

impl Picture {
    fn width(&self) -> u32 {
        self.0.p.w.max(0) as u32
    }

    fn height(&self) -> u32 {
        self.0.p.h.max(0) as u32
    }

    /// (matrix, full range, primaries, transfer) from the sequence header.
    fn seq(&self) -> (u32, bool, u8, u8) {
        // SAFETY: checked non-null in `decode_av1`; the header lives as long as the picture.
        let s = unsafe { self.0.seq_hdr.expect("sequence header").as_ref() };
        (s.mtrx, s.color_range != 0, s.pri.min(255) as u8, s.trc.min(255) as u8)
    }

    /// Plane `i` as (pointer, stride in bytes).
    fn plane(&self, i: usize) -> Result<(*const u8, isize), Failure> {
        let p = self.0.data[i].ok_or_else(|| Failure::error("AV1 picture plane missing"))?;
        let stride = self.0.stride[if i == 0 { 0 } else { 1 }];
        Ok((p.as_ptr().cast::<u8>().cast_const(), stride))
    }

    /// Sample (x, y) of plane `i`.
    ///
    /// # Safety
    /// `x`, `y` must be inside the plane's dimensions.
    #[inline]
    unsafe fn sample(&self, base: *const u8, stride: isize, x: usize, y: usize) -> i32 {
        // SAFETY: dav1d's planes are `h` rows of `stride` bytes; the caller stays inside.
        unsafe {
            let row = base.offset(stride * y as isize);
            if self.0.p.bpc > 8 {
                i32::from(row.cast::<u16>().add(x).read_unaligned())
            } else {
                i32::from(*row.add(x))
            }
        }
    }

    /// The luma plane scaled to 8 bits (for an alpha item).
    fn luma_plane(&self) -> Result<Vec<u8>, Failure> {
        let (w, h) = (self.width() as usize, self.height() as usize);
        let (base, stride) = self.plane(0)?;
        let (_, full, _, _) = self.seq();
        let scale = Scale::new(self.0.p.bpc, full);
        let mut out = super::zeroed(w * h)?;
        for y in 0..h {
            for x in 0..w {
                // SAFETY: (x, y) is inside the w×h luma plane.
                out[y * w + x] = scale.luma(unsafe { self.sample(base, stride, x, y) });
            }
        }
        Ok(out)
    }

    /// Convert to 8-bit gray (monochrome) or RGB.
    fn to_pixels(&self, yuv: Yuv) -> Result<Pixels, Failure> {
        let (w, h) = (self.width(), self.height());
        let layout_id = self.0.p.layout;
        let bpc = self.0.p.bpc;
        if !matches!(bpc, 8 | 10 | 12) {
            return Err(Failure::error(format!("AV1 bit depth {bpc}")));
        }
        let scale = Scale::new(bpc, yuv.full_range);
        let (ww, hh) = (w as usize, h as usize);
        let (y_base, y_stride) = self.plane(0)?;
        if layout_id == DAV1D_PIXEL_LAYOUT_I400 {
            let mut out = Pixels::new(w, h, Layout::Gray)?;
            for y in 0..hh {
                for x in 0..ww {
                    // SAFETY: inside the luma plane.
                    out.data[y * ww + x] = scale.luma(unsafe { self.sample(y_base, y_stride, x, y) });
                }
            }
            return Ok(out);
        }
        let (sx, sy) = match layout_id {
            DAV1D_PIXEL_LAYOUT_I420 => (1, 1),
            DAV1D_PIXEL_LAYOUT_I422 => (1, 0),
            DAV1D_PIXEL_LAYOUT_I444 => (0, 0),
            other => return Err(Failure::error(format!("AV1 pixel layout {other}"))),
        };
        let (u_base, c_stride) = self.plane(1)?;
        let (v_base, _) = self.plane(2)?;
        let m = Matrix::new(yuv.matrix)?;
        let mut out = Pixels::new(w, h, Layout::Rgb)?;
        for y in 0..hh {
            let cy = y >> sy;
            for x in 0..ww {
                let cx = x >> sx;
                // SAFETY: (x, y) is inside the luma plane and (cx, cy) inside the subsampled
                // chroma planes (dav1d rounds chroma sizes up).
                let (yv, u, v) = unsafe {
                    (
                        self.sample(y_base, y_stride, x, y),
                        self.sample(u_base, c_stride, cx, cy),
                        self.sample(v_base, c_stride, cx, cy),
                    )
                };
                let o = (y * ww + x) * 3;
                out.data[o..o + 3].copy_from_slice(&m.rgb(&scale, yv, u, v));
            }
        }
        Ok(out)
    }
}

/// Sample scaling to 8 bits, full or limited ("studio") range, in 16.16 fixed point.
struct Scale {
    y_off: i32,
    y_mul: i32,
    c_off: i32,
    c_mul: i32,
    max: i32,
}

impl Scale {
    fn new(bpc: i32, full: bool) -> Scale {
        let max = (1 << bpc) - 1;
        let s = 1 << (bpc - 8);
        if full {
            Scale { y_off: 0, y_mul: (255 << 16) / max, c_off: 1 << (bpc - 1), c_mul: (255 << 16) / max, max }
        } else {
            Scale { y_off: 16 * s, y_mul: (255 << 16) / (219 * s), c_off: 128 * s, c_mul: (255 << 16) / (224 * s), max }
        }
    }

    /// Luma (or a single channel) to 0..=255.
    #[inline]
    fn luma(&self, v: i32) -> u8 {
        clamp8(((v.min(self.max) - self.y_off) * self.y_mul + (1 << 15)) >> 16)
    }
}

#[inline]
fn clamp8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// YCbCr → RGB coefficients in 16.16 fixed point (after scaling to 8-bit units).
struct Matrix {
    identity: bool,
    cr_r: i32,
    cb_g: i32,
    cr_g: i32,
    cb_b: i32,
}

impl Matrix {
    fn new(mc: u32) -> Result<Matrix, Failure> {
        let (kr, kb) = match mc {
            DAV1D_MC_IDENTITY => return Ok(Matrix { identity: true, cr_r: 0, cb_g: 0, cr_g: 0, cb_b: 0 }),
            DAV1D_MC_BT709 => (0.2126, 0.0722),
            DAV1D_MC_FCC => (0.30, 0.11),
            DAV1D_MC_BT470BG | DAV1D_MC_BT601 | DAV1D_MC_UNKNOWN => (0.299, 0.114),
            DAV1D_MC_SMPTE240 => (0.212, 0.087),
            DAV1D_MC_BT2020_NCL => (0.2627, 0.0593),
            other => return Err(Failure::refused(format!("AV1 matrix coefficients {other} are not supported"))),
        };
        let kg = 1.0 - kr - kb;
        let f = |x: f64| (x * 65536.0).round() as i32;
        Ok(Matrix {
            identity: false,
            cr_r: f(2.0 * (1.0 - kr)),
            cb_g: f(2.0 * kb * (1.0 - kb) / kg),
            cr_g: f(2.0 * kr * (1.0 - kr) / kg),
            cb_b: f(2.0 * (1.0 - kb)),
        })
    }

    #[inline]
    fn rgb(&self, s: &Scale, y: i32, u: i32, v: i32) -> [u8; 3] {
        if self.identity {
            // AV1 identity: Y = G, U = B, V = R.
            return [s.luma(v), s.luma(y), s.luma(u)];
        }
        // 8-bit units in 16.16 (i64: the products exceed i32 at the chroma extremes).
        let yy = i64::from((y.min(s.max) - s.y_off) * s.y_mul);
        let cb = i64::from((u.min(s.max) - s.c_off) * s.c_mul);
        let cr = i64::from((v.min(s.max) - s.c_off) * s.c_mul);
        let r = yy + ((i64::from(self.cr_r) * cr) >> 16);
        let g = yy - ((i64::from(self.cb_g) * cb) >> 16) - ((i64::from(self.cr_g) * cr) >> 16);
        let b = yy + ((i64::from(self.cb_b) * cb) >> 16);
        let round = |x: i64| clamp8(((x + (1 << 15)) >> 16).clamp(-1, 256) as i32);
        [round(r), round(g), round(b)]
    }
}

/// Add the alpha plane, undoing premultiplication if the file says it is premultiplied.
fn attach_alpha(p: Pixels, alpha: &[u8], premultiplied: bool) -> Result<Pixels, Failure> {
    let c = p.layout.channels();
    let layout = match p.layout {
        Layout::Gray => Layout::GrayAlpha,
        Layout::Rgb => Layout::Rgba,
        l => return Err(Failure::error(format!("AVIF colour item decoded as {l:?}"))),
    };
    let mut out = Pixels::new(p.width, p.height, layout)?;
    for (i, (src, a)) in p.data.chunks_exact(c).zip(alpha).enumerate() {
        let o = i * (c + 1);
        for (k, &v) in src.iter().enumerate() {
            out.data[o + k] = if !premultiplied {
                v
            } else if *a == 0 {
                0
            } else {
                ((u32::from(v) * 255 + u32::from(*a) / 2) / u32::from(*a)).min(255) as u8
            };
        }
        out.data[o + c] = *a;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yuv_conversion() {
        let full = Scale::new(8, true);
        let lim = Scale::new(8, false);
        let m = Matrix::new(DAV1D_MC_BT601).unwrap();
        assert_eq!(m.rgb(&full, 0, 128, 128), [0, 0, 0]);
        assert_eq!(m.rgb(&full, 255, 128, 128), [255, 255, 255]);
        assert_eq!(m.rgb(&lim, 16, 128, 128), [0, 0, 0]);
        assert_eq!(m.rgb(&lim, 235, 128, 128), [255, 255, 255]);
        // BT.601 full-range red is Y 76, Cb 85, Cr 255.
        let [r, g, b] = m.rgb(&full, 76, 85, 255);
        assert!(r >= 253 && g <= 2 && b <= 2, "{r} {g} {b}");
        // 10-bit full-range white and limited black.
        assert_eq!(m.rgb(&Scale::new(10, true), 1023, 512, 512), [255, 255, 255]);
        assert_eq!(m.rgb(&Scale::new(10, false), 64, 512, 512), [0, 0, 0]);
        let id = Matrix::new(DAV1D_MC_IDENTITY).unwrap();
        assert_eq!(id.rgb(&full, 10, 20, 30), [30, 10, 20]);
        assert!(Matrix::new(8).is_err(), "YCgCo is refused");
    }

    #[test]
    fn premultiplied_alpha() {
        let p = Pixels::from_vec(2, 1, Layout::Rgb, vec![64, 0, 128, 10, 10, 10]).unwrap();
        let out = attach_alpha(p, &[128, 0], true).unwrap();
        assert_eq!(out.data, vec![128, 0, 255, 128, 0, 0, 0, 0]);
    }
}
