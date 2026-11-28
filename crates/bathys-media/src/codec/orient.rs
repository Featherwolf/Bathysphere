// SPDX-License-Identifier: GPL-2.0-or-later
//! Stored-orientation transforms (EXIF numbering). The output is the image as it should be
//! displayed, so the orientation tag can be dropped with the rest of the metadata.

use super::{Failure, Pixels};

/// The eight EXIF orientations: how to turn the stored image to display it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// 1: as stored.
    Normal,
    /// 2: mirror left-right.
    FlipH,
    /// 3: rotate 180°.
    Rotate180,
    /// 4: mirror top-bottom.
    FlipV,
    /// 5: mirror across the main diagonal (x, y) → (y, x).
    Transpose,
    /// 6: rotate 90° clockwise.
    Rotate90,
    /// 7: mirror across the anti-diagonal.
    Transverse,
    /// 8: rotate 270° clockwise (90° counter-clockwise).
    Rotate270,
}

impl Orientation {
    /// From the EXIF value 1..=8.
    pub fn from_exif(v: u16) -> Option<Orientation> {
        Some(match v {
            1 => Orientation::Normal,
            2 => Orientation::FlipH,
            3 => Orientation::Rotate180,
            4 => Orientation::FlipV,
            5 => Orientation::Transpose,
            6 => Orientation::Rotate90,
            7 => Orientation::Transverse,
            8 => Orientation::Rotate270,
            _ => return None,
        })
    }

    /// The EXIF value.
    pub fn exif(self) -> u16 {
        match self {
            Orientation::Normal => 1,
            Orientation::FlipH => 2,
            Orientation::Rotate180 => 3,
            Orientation::FlipV => 4,
            Orientation::Transpose => 5,
            Orientation::Rotate90 => 6,
            Orientation::Transverse => 7,
            Orientation::Rotate270 => 8,
        }
    }

    /// Does it swap width and height?
    pub fn swaps_sides(self) -> bool {
        matches!(
            self,
            Orientation::Transpose | Orientation::Rotate90 | Orientation::Transverse | Orientation::Rotate270
        )
    }

    /// `self` followed by `next`, as one orientation (used for AVIF `irot` then `imir`).
    pub fn then(self, next: Orientation) -> Orientation {
        compose(self, next)
    }
}

/// Composition, found by transforming a tiny image whose pixels are all distinct (exact: the
/// eight orientations form a group, and a 2x3 image with distinct pixels tells them apart).
fn compose(a: Orientation, b: Orientation) -> Orientation {
    let src = Pixels { width: 2, height: 3, layout: super::Layout::Gray, data: vec![0, 1, 2, 3, 4, 5] };
    let target = apply(apply(src.clone(), a).expect("tiny"), b).expect("tiny");
    for o in ALL {
        if apply(src.clone(), o).expect("tiny") == target {
            return o;
        }
    }
    unreachable!("the eight orientations are closed under composition")
}

/// Every orientation.
pub const ALL: [Orientation; 8] = [
    Orientation::Normal,
    Orientation::FlipH,
    Orientation::Rotate180,
    Orientation::FlipV,
    Orientation::Transpose,
    Orientation::Rotate90,
    Orientation::Transverse,
    Orientation::Rotate270,
];

/// Turn the stored image into its display orientation.
pub fn apply(mut p: Pixels, o: Orientation) -> Result<Pixels, Failure> {
    let c = p.layout.channels();
    let (w, h) = (p.width as usize, p.height as usize);
    match o {
        Orientation::Normal => Ok(p),
        Orientation::FlipH => {
            for row in p.data.chunks_exact_mut(w * c) {
                flip_row(row, c);
            }
            Ok(p)
        }
        Orientation::FlipV => {
            let stride = w * c;
            for y in 0..h / 2 {
                let (top, bottom) = p.data.split_at_mut((h - 1 - y) * stride);
                top[y * stride..(y + 1) * stride].swap_with_slice(&mut bottom[..stride]);
            }
            Ok(p)
        }
        Orientation::Rotate180 => {
            flip_row(&mut p.data, c);
            Ok(p)
        }
        _ => {
            // Swapped sides: a new buffer. dst(x', y') for display size (h, w).
            let mut out = Pixels::new(p.height, p.width, p.layout)?;
            let (dw, dh) = (h, w);
            for sy in 0..h {
                let srow = &p.data[sy * w * c..(sy + 1) * w * c];
                for sx in 0..w {
                    let (dx, dy) = match o {
                        Orientation::Transpose => (sy, sx),
                        Orientation::Rotate90 => (dw - 1 - sy, sx),
                        Orientation::Transverse => (dw - 1 - sy, dh - 1 - sx),
                        _ => (sy, dh - 1 - sx), // Rotate270
                    };
                    let d = (dy * dw + dx) * c;
                    out.data[d..d + c].copy_from_slice(&srow[sx * c..sx * c + c]);
                }
            }
            drop(std::mem::take(&mut p.data));
            Ok(out)
        }
    }
}

/// Reverse the order of the `c`-byte pixels in `row`.
fn flip_row(row: &mut [u8], c: usize) {
    let n = row.len() / c;
    for i in 0..n / 2 {
        let j = n - 1 - i;
        for k in 0..c {
            row.swap(i * c + k, j * c + k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Layout;

    /// A 3x2 RGB image whose pixel at (x, y) is [x, y, 7].
    fn grid(w: u32, h: u32) -> Pixels {
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                data.extend_from_slice(&[x as u8, y as u8, 7]);
            }
        }
        Pixels::from_vec(w, h, Layout::Rgb, data).unwrap()
    }

    fn at(p: &Pixels, x: usize, y: usize) -> (u8, u8) {
        let i = (y * p.width as usize + x) * 3;
        (p.data[i], p.data[i + 1])
    }

    #[test]
    fn exif_orientations_map_corners() {
        // The stored top-left corner (0, 0) is shown at these display positions.
        let (w, h) = (3u32, 2u32);
        let cases = [
            (Orientation::Normal, (0, 0), (3, 2)),
            (Orientation::FlipH, (2, 0), (3, 2)),
            (Orientation::Rotate180, (2, 1), (3, 2)),
            (Orientation::FlipV, (0, 1), (3, 2)),
            (Orientation::Transpose, (0, 0), (2, 3)),
            (Orientation::Rotate90, (1, 0), (2, 3)),
            (Orientation::Transverse, (1, 2), (2, 3)),
            (Orientation::Rotate270, (0, 2), (2, 3)),
        ];
        for (o, (x, y), size) in cases {
            let out = apply(grid(w, h), o).unwrap();
            assert_eq!((out.width, out.height), size, "{o:?}");
            assert_eq!(at(&out, x, y), (0, 0), "{o:?}");
            assert_eq!(out.data.chunks(3).filter(|p| p[2] == 7).count(), 6, "{o:?}: all pixels kept");
            assert_eq!(o.swaps_sides(), size == (2, 3));
            assert_eq!(Orientation::from_exif(o.exif()), Some(o));
        }
        // Rotate90: the stored top row becomes the right column, read top to bottom.
        let r = apply(grid(3, 2), Orientation::Rotate90).unwrap();
        assert_eq!([at(&r, 1, 0), at(&r, 1, 1), at(&r, 1, 2)], [(0, 0), (1, 0), (2, 0)]);
    }

    #[test]
    fn composition_is_closed_and_inverts() {
        for a in ALL {
            for b in ALL {
                let direct = apply(apply(grid(4, 3), a).unwrap(), b).unwrap();
                assert_eq!(apply(grid(4, 3), a.then(b)).unwrap(), direct, "{a:?} then {b:?}");
            }
        }
        assert_eq!(Orientation::Rotate90.then(Orientation::Rotate270), Orientation::Normal);
        assert_eq!(Orientation::Rotate90.then(Orientation::Rotate90), Orientation::Rotate180);
        assert_eq!(Orientation::FlipH.then(Orientation::FlipH), Orientation::Normal);
    }

    #[test]
    fn odd_sizes_and_alpha() {
        let p = Pixels::from_vec(3, 3, Layout::GrayAlpha, (0..18).collect()).unwrap();
        let back = apply(apply(p.clone(), Orientation::Rotate90).unwrap(), Orientation::Rotate270).unwrap();
        assert_eq!(back, p);
        let v = apply(p.clone(), Orientation::FlipV).unwrap();
        assert_eq!(&v.data[0..2], &[12, 13]);
        assert_eq!(apply(v, Orientation::FlipV).unwrap(), p);
    }
}
