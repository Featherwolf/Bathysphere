// SPDX-License-Identifier: GPL-2.0-or-later
//! The PE `VS_FIXEDFILEINFO` parser of `steam.gamefiles.fileVersion` (§5.3).
//!
//! It reads the DOS and PE headers, maps the resource data directory through the section table,
//! walks the resource tree to `RT_VERSION` (type 16, first name, first language), and reads the
//! `VS_VERSIONINFO` block's fixed part. Every offset and length comes from the file and is
//! bounds-checked; nothing beyond the first [`PE_PARSE_MAX_BYTES`] is read (the source refuses
//! it). Anything that is not a well-formed PE file with a version resource is `None`.

use bathys_proto::rpc::broker::{limits::PE_PARSE_MAX_BYTES, FileVersion};

/// Bytes the parser may read, by offset.
pub trait ReadAt {
    /// `len` bytes at `off`, or `None` when the range is not fully inside the readable part.
    fn read_at(&self, off: u64, len: usize) -> Option<Vec<u8>>;
}

impl ReadAt for [u8] {
    fn read_at(&self, off: u64, len: usize) -> Option<Vec<u8>> {
        let start = usize::try_from(off).ok()?;
        let end = start.checked_add(len)?;
        if end as u64 > PE_PARSE_MAX_BYTES {
            return None;
        }
        self.get(start..end).map(<[u8]>::to_vec)
    }
}

impl ReadAt for std::fs::File {
    fn read_at(&self, off: u64, len: usize) -> Option<Vec<u8>> {
        use std::os::unix::fs::FileExt;
        let end = off.checked_add(len as u64)?;
        if end > PE_PARSE_MAX_BYTES {
            return None;
        }
        let mut buf = vec![0u8; len];
        FileExt::read_exact_at(self, &mut buf, off).ok()?;
        Some(buf)
    }
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// One section header's mapping.
#[derive(Debug, Clone, Copy)]
struct Section {
    va: u32,
    vsize: u32,
    raw_ptr: u32,
    raw_size: u32,
}

/// RT_VERSION.
const RT_VERSION: u32 = 16;
/// `VS_FIXEDFILEINFO.dwSignature`.
const FIXED_SIGNATURE: u32 = 0xFEEF_04BD;
/// At most this many resource directory entries are looked at per level.
const MAX_ENTRIES: usize = 4096;
/// At most this many sections.
const MAX_SECTIONS: usize = 96;

fn rva_to_offset(sections: &[Section], rva: u32, len: u32) -> Option<u64> {
    sections.iter().find_map(|s| {
        let span = s.vsize.max(s.raw_size);
        let inside = rva >= s.va && u64::from(rva) + u64::from(len) <= u64::from(s.va) + u64::from(span);
        if !inside {
            return None;
        }
        let delta = rva - s.va;
        // The bytes must be in the section's raw data (not the zero-filled virtual tail).
        (u64::from(delta) + u64::from(len) <= u64::from(s.raw_size)).then(|| u64::from(s.raw_ptr) + u64::from(delta))
    })
}

/// One `IMAGE_RESOURCE_DIRECTORY_ENTRY`: (name or id, offset to data, is a subdirectory).
fn dir_entries<R: ReadAt + ?Sized>(src: &R, base: u64, dir_off: u32) -> Option<Vec<(u32, u32, bool)>> {
    let hdr = src.read_at(base + u64::from(dir_off), 16)?;
    let named = usize::from(u16_at(&hdr, 12)?);
    let ids = usize::from(u16_at(&hdr, 14)?);
    let n = (named + ids).min(MAX_ENTRIES);
    if n == 0 {
        return Some(Vec::new());
    }
    let raw = src.read_at(base + u64::from(dir_off) + 16, n * 8)?;
    Some(
        raw.chunks_exact(8)
            .map(|c| {
                let name = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                let data = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
                (name, data & 0x7FFF_FFFF, data & 0x8000_0000 != 0)
            })
            .collect(),
    )
}

fn fmt_version(ms: u32, ls: u32) -> String {
    format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF)
}

/// The file and product version of a PE file, or `None` (not a PE file, no version resource,
/// or anything malformed).
pub fn file_version<R: ReadAt + ?Sized>(src: &R) -> Option<FileVersion> {
    let dos = src.read_at(0, 64)?;
    if dos.get(0..2)? != b"MZ" {
        return None;
    }
    let pe = u64::from(u32_at(&dos, 0x3C)?);
    let coff = src.read_at(pe, 24)?;
    if coff.get(0..4)? != b"PE\0\0" {
        return None;
    }
    let nsections = usize::from(u16_at(&coff, 6)?);
    let opt_size = usize::from(u16_at(&coff, 20)?);
    if nsections == 0 || nsections > MAX_SECTIONS || opt_size < 2 {
        return None;
    }
    let opt_off = pe + 24;
    let opt = src.read_at(opt_off, opt_size)?;
    let (count_at, dirs_at) = match u16_at(&opt, 0)? {
        0x10B => (92, 96),
        0x20B => (108, 112),
        _ => return None,
    };
    let ndirs = u32_at(&opt, count_at)?;
    if ndirs < 3 {
        return None;
    }
    let rsrc_rva = u32_at(&opt, dirs_at + 2 * 8)?;
    let rsrc_size = u32_at(&opt, dirs_at + 2 * 8 + 4)?;
    if rsrc_rva == 0 || rsrc_size < 16 {
        return None;
    }
    let sec_raw = src.read_at(opt_off + opt_size as u64, nsections * 40)?;
    let sections: Vec<Section> = sec_raw
        .chunks_exact(40)
        .filter_map(|c| {
            Some(Section {
                vsize: u32_at(c, 8)?,
                va: u32_at(c, 12)?,
                raw_size: u32_at(c, 16)?,
                raw_ptr: u32_at(c, 20)?,
            })
        })
        .collect();
    let base = rva_to_offset(&sections, rsrc_rva, 16)?;

    // Level 1: the RT_VERSION type (an id entry, a subdirectory).
    let (_, l2, sub) = dir_entries(src, base, 0)?.into_iter().find(|(name, _, _)| *name == RT_VERSION)?;
    if !sub {
        return None;
    }
    // Level 2: the first name; level 3: its first language, a data entry.
    let (_, l3, sub) = *dir_entries(src, base, l2)?.first()?;
    if !sub {
        return None;
    }
    let (_, data_entry, sub) = *dir_entries(src, base, l3)?.first()?;
    if sub {
        return None;
    }
    let de = src.read_at(base + u64::from(data_entry), 16)?;
    let data_rva = u32_at(&de, 0)?;
    let data_size = u32_at(&de, 4)?;
    // VS_VERSIONINFO: wLength, wValueLength, wType, "VS_VERSION_INFO\0" (UTF-16), padding to a
    // 32-bit boundary (offset 40), then VS_FIXEDFILEINFO (52 bytes).
    if data_size < 40 + 52 {
        return None;
    }
    let off = rva_to_offset(&sections, data_rva, 40 + 52)?;
    let vi = src.read_at(off, 40 + 52)?;
    let value_len = usize::from(u16_at(&vi, 2)?);
    if value_len < 52 {
        return None;
    }
    let key: Vec<u16> = vi.get(6..36)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    if String::from_utf16(&key).ok()? != "VS_VERSION_INFO" || u16_at(&vi, 36)? != 0 {
        return None;
    }
    let fixed = vi.get(40..)?;
    if u32_at(fixed, 0)? != FIXED_SIGNATURE {
        return None;
    }
    Some(FileVersion {
        file_version: fmt_version(u32_at(fixed, 8)?, u32_at(fixed, 12)?),
        product_version: fmt_version(u32_at(fixed, 16)?, u32_at(fixed, 20)?),
    })
}

/// Build a small PE32+ image with a version resource (tests, here and in other files).
#[cfg(test)]
pub(crate) fn build_test_pe(file: [u16; 4], product: [u16; 4]) -> Vec<u8> {
    let mut img = vec![0u8; 0x400];
    img[0..2].copy_from_slice(b"MZ");
    img[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    img[0x80..0x84].copy_from_slice(b"PE\0\0");
    img[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes()); // machine
    img[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // one section
    let opt_size: u16 = 112 + 16 * 8;
    img[0x94..0x96].copy_from_slice(&opt_size.to_le_bytes());
    let opt = 0x98;
    img[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
    // Resource directory: RVA 0x1000, size 0x200.
    let rd = opt + 112 + 2 * 8;
    img[rd..rd + 4].copy_from_slice(&0x1000u32.to_le_bytes());
    img[rd + 4..rd + 8].copy_from_slice(&0x200u32.to_le_bytes());
    // Section table: .rsrc at VA 0x1000, raw at 0x200, size 0x200.
    let st = opt + usize::from(opt_size);
    img[st..st + 5].copy_from_slice(b".rsrc");
    img[st + 8..st + 12].copy_from_slice(&0x200u32.to_le_bytes());
    img[st + 12..st + 16].copy_from_slice(&0x1000u32.to_le_bytes());
    img[st + 16..st + 20].copy_from_slice(&0x200u32.to_le_bytes());
    img[st + 20..st + 24].copy_from_slice(&0x200u32.to_le_bytes());
    let r = 0x200;
    let put32 = |img: &mut Vec<u8>, at: usize, v: u32| img[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let put16 = |img: &mut Vec<u8>, at: usize, v: u16| img[at..at + 2].copy_from_slice(&v.to_le_bytes());
    // Level 1 at 0x00: one id entry (16) → subdir 0x18.
    put16(&mut img, r + 14, 1);
    put32(&mut img, r + 16, 16);
    put32(&mut img, r + 20, 0x8000_0018);
    // Level 2 at 0x18: one id entry (1) → subdir 0x30.
    put16(&mut img, r + 0x18 + 14, 1);
    put32(&mut img, r + 0x18 + 16, 1);
    put32(&mut img, r + 0x18 + 20, 0x8000_0030);
    // Level 3 at 0x30: one id entry (0x409) → data entry 0x48.
    put16(&mut img, r + 0x30 + 14, 1);
    put32(&mut img, r + 0x30 + 16, 0x409);
    put32(&mut img, r + 0x30 + 20, 0x48);
    // Data entry at 0x48: RVA 0x1060, size 0x60.
    put32(&mut img, r + 0x48, 0x1060);
    put32(&mut img, r + 0x48 + 4, 0x60);
    // VS_VERSIONINFO at 0x60.
    let v = r + 0x60;
    put16(&mut img, v, 0x60);
    put16(&mut img, v + 2, 52);
    for (i, c) in "VS_VERSION_INFO".encode_utf16().enumerate() {
        put16(&mut img, v + 6 + 2 * i, c);
    }
    let f = v + 40;
    put32(&mut img, f, FIXED_SIGNATURE);
    put32(&mut img, f + 4, 0x0001_0000);
    put32(&mut img, f + 8, (u32::from(file[0]) << 16) | u32::from(file[1]));
    put32(&mut img, f + 12, (u32::from(file[2]) << 16) | u32::from(file[3]));
    put32(&mut img, f + 16, (u32::from(product[0]) << 16) | u32::from(product[1]));
    put32(&mut img, f + 20, (u32::from(product[2]) << 16) | u32::from(product[3]));
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_fixed_file_info() {
        let img = build_test_pe([1, 2, 3, 4], [5, 6, 7, 8]);
        let v = file_version(img.as_slice()).expect("version");
        assert_eq!(v.file_version, "1.2.3.4");
        assert_eq!(v.product_version, "5.6.7.8");
    }

    #[test]
    fn not_pe_or_malformed_is_none() {
        assert!(file_version(b"".as_slice()).is_none());
        assert!(file_version(b"#!/bin/sh\necho hi\n".as_slice()).is_none());
        let good = build_test_pe([1, 0, 0, 0], [1, 0, 0, 0]);
        // Every truncation is refused without panicking.
        for n in 0..good.len() {
            let _ = file_version(&good[..n]);
        }
        // Every single-byte corruption either parses or is None; never panics.
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0xFF;
            let _ = file_version(bad.as_slice());
        }
        // A pointer to the PE header beyond the parse limit is refused.
        let mut far = good.clone();
        far[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(file_version(far.as_slice()).is_none());
        // Wrong signature.
        let mut sig = good.clone();
        sig[0x200 + 0x60 + 40] = 0;
        assert!(file_version(sig.as_slice()).is_none());
    }

    #[test]
    fn huge_entry_counts_are_bounded() {
        let mut img = build_test_pe([1, 0, 0, 0], [1, 0, 0, 0]);
        // Claim 65535 named entries at level 1: the read is bounded and fails (no version).
        img[0x200 + 12..0x200 + 14].copy_from_slice(&u16::MAX.to_le_bytes());
        let _ = file_version(img.as_slice());
    }
}
