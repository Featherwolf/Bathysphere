// SPDX-License-Identifier: GPL-2.0-or-later
//! Conversion to sRGB before the colour description is dropped (§5.1: "ICC after conversion to
//! sRGB"). Uses qcms, the colour management library Firefox runs on every web image.
//!
//! Sources, in the order a decoder reports them: an ICC profile (JPEG APP2, PNG `iCCP`, WebP
//! `ICCP`, AVIF `colr`/`prof`), H.273 code points (PNG `cICP`, AVIF `colr`/`nclx`), or a PNG
//! `gAMA` with optional `cHRM`. A profile that cannot be used (unreadable, wrong colour space,
//! a device link, an HDR transfer qcms does not model) is ignored: the samples are shown as
//! sRGB, as browsers do. A profile that maps every probe colour to within one step of itself is
//! treated as sRGB and costs no pass over the pixels.

use qcms::{DataType, Intent, Profile, Transform};

use super::{Failure, Layout, Pixels};

/// Largest ICC profile considered (bigger ones are ignored).
pub const MAX_ICC_BYTES: usize = 4 << 20;

/// CIE xy chromaticities of a PNG `cHRM` chunk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chromaticities {
    /// White point.
    pub white: (f32, f32),
    /// Red primary.
    pub red: (f32, f32),
    /// Green primary.
    pub green: (f32, f32),
    /// Blue primary.
    pub blue: (f32, f32),
}

/// Colour description of decoded samples.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Source {
    /// sRGB, or nothing said (treated as sRGB).
    #[default]
    Srgb,
    /// An embedded ICC profile.
    Icc(Vec<u8>),
    /// ITU-T H.273 colour primaries and transfer characteristics.
    Cicp {
        /// `colour_primaries`.
        primaries: u8,
        /// `transfer_characteristics`.
        transfer: u8,
    },
    /// PNG `gAMA` (the file's encoding gamma, e.g. 0.45455) with optional `cHRM`.
    Gamma {
        /// Encoding gamma.
        gamma: f32,
        /// Primaries and white point (`None`: BT.709/sRGB).
        chrm: Option<Chromaticities>,
    },
}

/// What [`to_srgb`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// Nothing to do: the source is sRGB or unspecified.
    None,
    /// The description is equivalent to sRGB (no pass over the pixels).
    Identity(&'static str),
    /// Converted to sRGB using this kind of description.
    Converted(&'static str),
    /// The description was ignored for this reason.
    Ignored(String),
}

/// Convert `p` to sRGB according to `src`. Gray images with a non-trivial profile become RGB.
pub fn to_srgb(p: Pixels, src: &Source) -> Result<(Pixels, Applied), Failure> {
    let (profile, what) = match input_profile(src, p.layout) {
        Ok(Some(x)) => x,
        Ok(None) => return Ok((p, Applied::None)),
        Err(why) => return Ok((p, Applied::Ignored(why))),
    };
    let mut srgb = Profile::new_sRGB();
    srgb.precache_output_transform();
    let (in_ty, out_ty, out_layout) = match p.layout {
        Layout::Rgb => (DataType::RGB8, DataType::RGB8, Layout::Rgb),
        Layout::Rgba => (DataType::RGBA8, DataType::RGBA8, Layout::Rgba),
        Layout::Gray => (DataType::Gray8, DataType::RGB8, Layout::Rgb),
        Layout::GrayAlpha => (DataType::GrayA8, DataType::RGBA8, Layout::Rgba),
    };
    let Some(xf) = Transform::new_to(&profile, &srgb, in_ty, out_ty, Intent::Perceptual) else {
        return Ok((p, Applied::Ignored(format!("{what} cannot be converted to sRGB"))));
    };
    if is_identity(&xf, p.layout) {
        return Ok((p, Applied::Identity(what)));
    }
    if in_ty == out_ty {
        let mut p = p;
        xf.apply(&mut p.data);
        Ok((p, Applied::Converted(what)))
    } else {
        let mut out = Pixels::new(p.width, p.height, out_layout)?;
        xf.convert(&p.data, &mut out.data);
        Ok((out, Applied::Converted(what)))
    }
}

/// Build the input profile, `Ok(None)` when the source is sRGB already.
fn input_profile(src: &Source, layout: Layout) -> Result<Option<(Box<Profile>, &'static str)>, String> {
    let gray = matches!(layout, Layout::Gray | Layout::GrayAlpha);
    match src {
        Source::Srgb => Ok(None),
        Source::Icc(icc) => {
            if icc.len() < 132 || icc.len() > MAX_ICC_BYTES {
                return Err(format!("ICC profile of {} bytes", icc.len()));
            }
            let class = &icc[12..16];
            let space = &icc[16..20];
            if !matches!(class, b"mntr" | b"scnr" | b"spac" | b"prtr") {
                return Err(format!("ICC profile class {:?}", String::from_utf8_lossy(class)));
            }
            let fits = match space {
                b"RGB " => !gray,
                b"GRAY" => gray,
                _ => false,
            };
            if !fits {
                return Err(format!(
                    "ICC colour space {:?} does not match {layout:?} samples",
                    String::from_utf8_lossy(space)
                ));
            }
            let p = Profile::new_from_slice(icc, false).ok_or("unreadable ICC profile")?;
            Ok(Some((p, "icc")))
        }
        Source::Cicp { primaries, transfer } => {
            // 2 = unspecified; BT.709 primaries with the sRGB transfer is sRGB.
            if *primaries == 2 || *transfer == 2 || (*primaries == 1 && *transfer == 13) {
                return Ok(None);
            }
            if gray {
                return Err("H.273 description of a gray image".into());
            }
            // qcms panics on reserved and unspecified code points; only pass defined ones.
            let known_primaries = matches!(primaries, 1 | 4..=12 | 22);
            let known_transfer = matches!(transfer, 1 | 4..=18);
            if !known_primaries || !known_transfer {
                return Err(format!("H.273 primaries {primaries} / transfer {transfer} are reserved"));
            }
            let p = Profile::new_cicp((*primaries).into(), (*transfer).into())
                .ok_or_else(|| format!("H.273 primaries {primaries} / transfer {transfer} not supported"))?;
            Ok(Some((p, "cicp")))
        }
        Source::Gamma { gamma, chrm } => {
            if !(0.01..=10.0).contains(gamma) || !gamma.is_finite() {
                return Err(format!("gamma {gamma}"));
            }
            let decode = 1.0 / gamma;
            if chrm.is_none() && (decode - 2.2).abs() < 0.03 {
                return Ok(None);
            }
            if gray {
                return Ok(Some((Profile::new_gray_with_gamma(decode), "gamma")));
            }
            let c = chrm.unwrap_or(Chromaticities {
                white: (0.3127, 0.3290),
                red: (0.64, 0.33),
                green: (0.30, 0.60),
                blue: (0.15, 0.06),
            });
            let xy = |(x, y): (f32, f32)| qcms::CIE_xyY { x: f64::from(x), y: f64::from(y), Y: 1.0 };
            let ok = |(x, y): (f32, f32)| x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 && x + y <= 1.0;
            if ![c.white, c.red, c.green, c.blue].into_iter().all(ok) {
                return Err("invalid cHRM chromaticities".into());
            }
            let prim = qcms::CIE_xyYTRIPLE { red: xy(c.red), green: xy(c.green), blue: xy(c.blue) };
            let p = Profile::new_rgb_with_gamma_set(xy(c.white), prim, decode, decode, decode)
                .ok_or("cHRM primaries do not form a valid matrix")?;
            Ok(Some((p, "gamma")))
        }
    }
}

/// Does the transform leave every probe colour within one step of itself?
fn is_identity(xf: &Transform, layout: Layout) -> bool {
    const STEPS: [u8; 9] = [0, 32, 64, 96, 128, 160, 192, 224, 255];
    match layout {
        Layout::Rgb | Layout::Rgba => {
            let c = layout.channels();
            let mut probe = Vec::with_capacity(STEPS.len().pow(3) * c);
            for r in STEPS {
                for g in STEPS {
                    for b in STEPS {
                        probe.extend_from_slice(&[r, g, b, 255][..c]);
                    }
                }
            }
            let before = probe.clone();
            xf.apply(&mut probe);
            probe.iter().zip(&before).all(|(a, b)| a.abs_diff(*b) <= 1)
        }
        Layout::Gray | Layout::GrayAlpha => {
            let (c_in, c_out) = if layout == Layout::Gray { (1, 3) } else { (2, 4) };
            let mut src = Vec::with_capacity(256 * c_in);
            for v in 0..=255u8 {
                src.extend_from_slice(&[v, 255][..c_in]);
            }
            let mut out = vec![0u8; 256 * c_out];
            xf.convert(&src, &mut out);
            out.chunks_exact(c_out).enumerate().all(|(v, px)| px[..3].iter().all(|s| s.abs_diff(v as u8) <= 1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(data: &[u8]) -> Pixels {
        Pixels::from_vec((data.len() / 3) as u32, 1, Layout::Rgb, data.to_vec()).unwrap()
    }

    #[test]
    fn srgb_sources_do_nothing() {
        let p = rgb(&[10, 200, 30]);
        for s in [
            Source::Srgb,
            Source::Cicp { primaries: 1, transfer: 13 },
            Source::Cicp { primaries: 2, transfer: 2 },
            Source::Gamma { gamma: 0.45455, chrm: None },
        ] {
            let (out, a) = to_srgb(p.clone(), &s).unwrap();
            assert_eq!((out, a), (p.clone(), Applied::None), "{s:?}");
        }
    }

    #[test]
    fn wide_gamut_is_converted() {
        // Display P3 primaries with the sRGB transfer: pure P3 red is outside sRGB and clips to
        // (255, x, y) with a small green/blue; mid gray stays gray.
        let p = rgb(&[255, 0, 0, 128, 128, 128]);
        let (out, a) = to_srgb(p, &Source::Cicp { primaries: 12, transfer: 13 }).unwrap();
        assert_eq!(a, Applied::Converted("cicp"));
        assert_eq!(out.data[0], 255);
        for v in &out.data[3..6] {
            assert!(v.abs_diff(128) <= 2, "{:?}", out.data);
        }
    }

    #[test]
    fn gamma_without_srgb_is_converted() {
        // Linear data (gamma 1.0) is brighter once encoded as sRGB.
        let p = rgb(&[64, 64, 64]);
        let (out, a) = to_srgb(p, &Source::Gamma { gamma: 1.0, chrm: None }).unwrap();
        assert_eq!(a, Applied::Converted("gamma"));
        assert!(out.data[0] > 120, "{:?}", out.data);
        let g = Pixels::from_vec(1, 1, Layout::Gray, vec![64]).unwrap();
        let (out, _) = to_srgb(g, &Source::Gamma { gamma: 1.0, chrm: None }).unwrap();
        assert_eq!(out.layout, Layout::Rgb);
        assert!(out.data[0] > 120 && out.data[0] == out.data[1] && out.data[1] == out.data[2]);
    }

    #[test]
    fn bad_profiles_are_ignored() {
        let p = rgb(&[1, 2, 3]);
        for icc in [
            vec![],
            vec![0u8; 200],
            {
                let mut v = vec![0u8; 200];
                v[12..16].copy_from_slice(b"link");
                v
            },
            {
                let mut v = vec![0u8; 200];
                v[12..16].copy_from_slice(b"mntr");
                v[16..20].copy_from_slice(b"CMYK");
                v
            },
            {
                let mut v = vec![0u8; 200];
                v[0..4].copy_from_slice(&200u32.to_be_bytes());
                v[12..16].copy_from_slice(b"mntr");
                v[16..20].copy_from_slice(b"RGB ");
                v
            },
        ] {
            let (out, a) = to_srgb(p.clone(), &Source::Icc(icc)).unwrap();
            assert_eq!(out, p);
            assert!(matches!(a, Applied::Ignored(_)), "{a:?}");
        }
        for (primaries, transfer) in [(0, 13), (1, 0), (3, 3), (13, 13), (1, 19), (200, 200), (1, 7), (1, 17)] {
            let (out, a) = to_srgb(p.clone(), &Source::Cicp { primaries, transfer }).unwrap();
            assert!(matches!(a, Applied::Ignored(_)), "{primaries}/{transfer}: {a:?}");
            assert_eq!(out, p);
        }
        // HDR transfers are modelled by qcms (no tone mapping); they must not fail.
        for transfer in [16, 18] {
            let (_, a) = to_srgb(p.clone(), &Source::Cicp { primaries: 9, transfer }).unwrap();
            assert_eq!(a, Applied::Converted("cicp"));
        }
        let (_, a) = to_srgb(p, &Source::Gamma { gamma: f32::NAN, chrm: None }).unwrap();
        assert!(matches!(a, Applied::Ignored(_)));
    }
}
