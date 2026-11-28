// SPDX-License-Identifier: GPL-2.0-or-later
//! The one EXIF field the pipeline uses: IFD0 `Orientation` (tag 0x0112). Everything else in the
//! EXIF block (GPS position, camera serial, thumbnails, maker notes) is never parsed and never
//! written out.

use super::orient::Orientation;

/// Read the orientation from an EXIF block (a TIFF structure, optionally after the
/// `Exif\0\0` prefix JPEG APP1 segments and some WebP files carry). Malformed data reads as
/// [`Orientation::Normal`].
pub fn orientation(exif: &[u8]) -> Orientation {
    read(exif).and_then(Orientation::from_exif).unwrap_or(Orientation::Normal)
}

fn read(b: &[u8]) -> Option<u16> {
    let b = b.strip_prefix(b"Exif\0\0").unwrap_or(b);
    let le = match b.get(0..4)? {
        [b'I', b'I', 42, 0] => true,
        [b'M', b'M', 0, 42] => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let x = b.get(o..o.checked_add(2)?)?;
        Some(if le { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let x = b.get(o..o.checked_add(4)?)?;
        Some(if le {
            u32::from_le_bytes([x[0], x[1], x[2], x[3]])
        } else {
            u32::from_be_bytes([x[0], x[1], x[2], x[3]])
        })
    };
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    for i in 0..count.min(512) {
        let e = ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        if u16_at(e)? != 0x0112 {
            continue;
        }
        // Type SHORT (3), count 1: the value sits in the first two bytes of the value field.
        if u16_at(e + 2)? != 3 || u32_at(e + 4)? != 1 {
            return None;
        }
        return u16_at(e + 8);
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal EXIF block with the given orientation and a GPS IFD (for strip tests).
    pub fn exif_block(little_endian: bool, orientation: u16) -> Vec<u8> {
        let mut v = Vec::new();
        let p16 = |v: &mut Vec<u8>, x: u16| {
            v.extend_from_slice(&if little_endian { x.to_le_bytes() } else { x.to_be_bytes() })
        };
        let p32 = |v: &mut Vec<u8>, x: u32| {
            v.extend_from_slice(&if little_endian { x.to_le_bytes() } else { x.to_be_bytes() })
        };
        v.extend_from_slice(if little_endian { b"II" } else { b"MM" });
        p16(&mut v, 42);
        p32(&mut v, 8);
        p16(&mut v, 2); // two entries
        p16(&mut v, 0x0112);
        p16(&mut v, 3);
        p32(&mut v, 1);
        p16(&mut v, orientation);
        p16(&mut v, 0);
        p16(&mut v, 0x8825); // GPSInfo IFD pointer
        p16(&mut v, 4);
        p32(&mut v, 1);
        p32(&mut v, 38);
        p32(&mut v, 0); // next IFD
        p16(&mut v, 1);
        p16(&mut v, 2); // GPSLatitude
        p16(&mut v, 5);
        p32(&mut v, 3);
        p32(&mut v, 56);
        p32(&mut v, 0);
        for x in [52u32, 1, 31, 1, 0, 1] {
            p32(&mut v, x);
        }
        v
    }

    #[test]
    fn reads_orientation() {
        for le in [true, false] {
            for o in 1..=8u16 {
                let b = exif_block(le, o);
                assert_eq!(orientation(&b), Orientation::from_exif(o).unwrap());
                let mut prefixed = b"Exif\0\0".to_vec();
                prefixed.extend_from_slice(&b);
                assert_eq!(orientation(&prefixed), Orientation::from_exif(o).unwrap());
            }
            assert_eq!(orientation(&exif_block(le, 0)), Orientation::Normal);
            assert_eq!(orientation(&exif_block(le, 9)), Orientation::Normal);
        }
    }

    #[test]
    fn malformed_is_normal() {
        let good = exif_block(true, 6);
        for cut in 0..good.len() {
            let o = orientation(&good[..cut]);
            assert!(o == Orientation::Normal || o == Orientation::Rotate90, "cut {cut}");
        }
        assert_eq!(orientation(b"II*\0\xff\xff\xff\xff"), Orientation::Normal);
        assert_eq!(orientation(b"MM\0*\0\0\0\x08\xff\xff"), Orientation::Normal);
        assert_eq!(orientation(b""), Orientation::Normal);
    }
}
