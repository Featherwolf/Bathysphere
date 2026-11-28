// SPDX-License-Identifier: GPL-2.0-or-later
//! Halving for the §5.1 size rule ("the worker halves both dimensions and encodes again").
//!
//! A 2×2 box filter: each output pixel is the rounded mean of the source pixels it covers (one,
//! two or four at odd edges). With alpha the colour is weighted by alpha, so transparent pixels
//! do not darken or tint their neighbours.

use super::{Failure, Pixels};

/// Half the size, rounding up (a side of 1 stays 1).
pub fn halve(p: &Pixels) -> Result<Pixels, Failure> {
    let (w, h) = (p.width as usize, p.height as usize);
    let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
    let c = p.layout.channels();
    let mut out = Pixels::new(nw as u32, nh as u32, p.layout)?;
    let stride = w * c;
    let alpha = p.layout.has_alpha();
    for oy in 0..nh {
        let y0 = oy * 2;
        let rows: &[usize] = if y0 + 1 < h { &[y0, y0 + 1] } else { &[y0] };
        for ox in 0..nw {
            let x0 = ox * 2;
            let cols: &[usize] = if x0 + 1 < w { &[x0, x0 + 1] } else { &[x0] };
            let n = (rows.len() * cols.len()) as u32;
            let mut sum = [0u32; 4];
            let mut asum = 0u32;
            for &y in rows {
                for &x in cols {
                    let px = &p.data[y * stride + x * c..y * stride + x * c + c];
                    if alpha {
                        let a = u32::from(px[c - 1]);
                        asum += a;
                        for (s, &v) in sum.iter_mut().zip(&px[..c - 1]) {
                            *s += u32::from(v) * a;
                        }
                    } else {
                        for (s, &v) in sum.iter_mut().zip(px) {
                            *s += u32::from(v);
                        }
                    }
                }
            }
            let o = (oy * nw + ox) * c;
            let dst = &mut out.data[o..o + c];
            if alpha {
                for (d, s) in dst[..c - 1].iter_mut().zip(sum) {
                    *d = (s + asum / 2).checked_div(asum).unwrap_or(0) as u8;
                }
                dst[c - 1] = ((asum + n / 2) / n) as u8;
            } else {
                for (d, s) in dst.iter_mut().zip(sum) {
                    *d = ((s + n / 2) / n) as u8;
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Layout;

    #[test]
    fn averages_and_rounds_up_sizes() {
        let p = Pixels::from_vec(3, 3, Layout::Gray, vec![0, 10, 200, 20, 30, 100, 255, 255, 1]).unwrap();
        let h = halve(&p).unwrap();
        assert_eq!((h.width, h.height), (2, 2));
        assert_eq!(h.data, vec![15, 150, 255, 1]);
        let one = Pixels::from_vec(1, 1, Layout::Rgb, vec![1, 2, 3]).unwrap();
        assert_eq!(halve(&one).unwrap(), one);
    }

    #[test]
    fn alpha_weighting() {
        // A red opaque pixel next to transparent black ones: the colour stays red.
        let p = Pixels::from_vec(2, 2, Layout::Rgba, vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        let h = halve(&p).unwrap();
        assert_eq!(h.data, vec![255, 0, 0, 64]);
        let clear = Pixels::new(2, 2, Layout::GrayAlpha).unwrap();
        assert_eq!(halve(&clear).unwrap().data, vec![0, 0]);
    }
}
