// SPDX-License-Identifier: GPL-2.0-or-later
//! Builders for hand-made (and deliberately broken) tar/gzip archives used by the tests.

#![allow(dead_code)]

use bathys_store::package::gzip::gzip_deterministic;
use bathys_store::package::tar::{
    fix_checksum, header_block, pax_record, push_data, HeaderSpec, BLOCK,
};

pub const MANIFEST: &str = r#"{"manifestVersion":1,"id":"io.github.test.hello","name":"Hello","version":"1.0.0","description":"Says hello.","api":"^1.1"}"#;
pub const MAIN: &[u8] = b"export default function main() { return 1; }\n";

/// A tar under construction.
pub struct Tar {
    pub buf: Vec<u8>,
    pub gnu: bool,
}

impl Tar {
    pub fn posix() -> Tar {
        Tar {
            buf: Vec::new(),
            gnu: false,
        }
    }

    pub fn gnu() -> Tar {
        Tar {
            buf: Vec::new(),
            gnu: true,
        }
    }

    /// A header; `edit` may change any byte before the checksum is computed.
    pub fn header(
        &mut self,
        name: &str,
        typeflag: u8,
        size: u64,
        edit: impl FnOnce(&mut [u8; BLOCK]),
    ) -> &mut Self {
        let mut h = header_block(&HeaderSpec {
            name: name.as_bytes(),
            prefix: b"",
            typeflag,
            size,
            mode: if typeflag == b'5' { 0o755 } else { 0o644 },
            mtime: 1_700_000_000,
            gnu: self.gnu,
        });
        edit(&mut h);
        fix_checksum(&mut h);
        self.buf.extend_from_slice(&h);
        self
    }

    pub fn data(&mut self, d: &[u8]) -> &mut Self {
        push_data(&mut self.buf, d);
        self
    }

    pub fn file(&mut self, name: &str, d: &[u8]) -> &mut Self {
        self.header(name, b'0', d.len() as u64, |_| {}).data(d)
    }

    pub fn dir(&mut self, name: &str) -> &mut Self {
        self.header(name, b'5', 0, |_| {})
    }

    pub fn typed(&mut self, name: &str, typeflag: u8, link: &str) -> &mut Self {
        let link = link.to_owned();
        self.header(name, typeflag, 0, move |h| {
            h[157..157 + link.len()].copy_from_slice(link.as_bytes())
        })
    }

    /// A POSIX `x` (or `g`) header holding `records`.
    pub fn pax_raw(&mut self, typeflag: u8, records: &[u8]) -> &mut Self {
        let gnu = self.gnu;
        self.gnu = false;
        self.header("././@PaxHeader", typeflag, records.len() as u64, |_| {});
        self.gnu = gnu;
        self.data(records)
    }

    pub fn pax(&mut self, kv: &[(&str, &str)]) -> &mut Self {
        let recs: String = kv.iter().map(|(k, v)| pax_record(k, v)).collect();
        self.pax_raw(b'x', recs.as_bytes())
    }

    /// A GNU `L` long-name header for `name`.
    pub fn long_name(&mut self, name: &str) -> &mut Self {
        let mut d = name.as_bytes().to_vec();
        d.push(0);
        let gnu = self.gnu;
        self.gnu = true;
        self.header("././@LongLink", b'L', d.len() as u64, |_| {});
        self.gnu = gnu;
        self.data(&d)
    }

    /// The base files of a valid package.
    pub fn base(&mut self) -> &mut Self {
        self.file("manifest.json", MANIFEST.as_bytes())
            .file("README.md", b"# Hello\n")
            .file("LICENSE", b"MIT\n")
    }

    pub fn end(&mut self) -> &mut Self {
        self.buf.resize(self.buf.len() + 2 * BLOCK, 0);
        self
    }

    pub fn tar(&self) -> Vec<u8> {
        self.buf.clone()
    }

    pub fn bpk(&self) -> Vec<u8> {
        gzip_deterministic(&self.buf)
    }
}

/// One DEFLATE symbol for [`deflate_fixed`].
#[derive(Debug, Clone, Copy)]
pub enum Tok {
    /// A literal byte.
    Lit(u8),
    /// A back-reference: `len` 3–10 bytes from `dist` 1–32768 bytes back.
    Match { len: u16, dist: u16 },
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    /// `count` low bits of `v`, least significant first (DEFLATE's order for everything but
    /// Huffman codes).
    fn bits(&mut self, v: u32, count: u32) {
        if count == 0 {
            return;
        }
        self.acc |= u64::from(v & ((1u32 << count) - 1)) << self.n;
        self.n += count;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    /// A Huffman code (most significant bit first).
    fn huff(&mut self, code: u32, len: u32) {
        let mut r = 0;
        for i in 0..len {
            r |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.bits(r, len);
    }

    fn lit_len(&mut self, sym: u32) {
        match sym {
            0..=143 => self.huff(0x30 + sym, 8),
            144..=255 => self.huff(0x190 + sym - 144, 9),
            256..=279 => self.huff(sym - 256, 7),
            _ => self.huff(0xc0 + sym - 280, 8),
        }
    }
}

/// DEFLATE distance codes: (base, extra bits).
const DIST: [(u32, u32); 30] = [
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 1),
    (7, 1),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 4),
    (49, 4),
    (65, 5),
    (97, 5),
    (129, 6),
    (193, 6),
    (257, 7),
    (385, 7),
    (513, 8),
    (769, 8),
    (1025, 9),
    (1537, 9),
    (2049, 10),
    (3073, 10),
    (4097, 11),
    (6145, 11),
    (8193, 12),
    (12289, 12),
    (16385, 13),
    (24577, 13),
];

/// A raw DEFLATE stream: one final block with the fixed Huffman codes, holding `tokens` exactly
/// as given (no validation, so a test can write a distance that reaches before the start).
pub fn deflate_fixed(tokens: &[Tok]) -> Vec<u8> {
    let mut b = Bits {
        out: Vec::new(),
        acc: 0,
        n: 0,
    };
    b.bits(1, 1); // BFINAL
    b.bits(1, 2); // BTYPE = 01, fixed codes
    for t in tokens {
        match *t {
            Tok::Lit(v) => b.lit_len(u32::from(v)),
            Tok::Match { len, dist } => {
                assert!((3..=10).contains(&len));
                b.lit_len(257 + u32::from(len) - 3);
                let d = u32::from(dist);
                let code = DIST.iter().rposition(|&(base, _)| base <= d).unwrap();
                let (base, extra) = DIST[code];
                b.huff(code as u32, 5);
                b.bits(d - base, extra);
            }
        }
    }
    b.lit_len(256);
    if b.n > 0 {
        b.out.push(b.acc as u8);
    }
    b.out
}

/// Wrap a raw DEFLATE stream in a gzip member whose trailer describes `plain`.
pub fn gzip_wrap(deflate: &[u8], plain: &[u8]) -> Vec<u8> {
    let mut g = bathys_store::package::gzip::DETERMINISTIC_HEADER.to_vec();
    g.extend_from_slice(deflate);
    g.extend_from_slice(&crc32(plain).to_le_bytes());
    g.extend_from_slice(&(plain.len() as u32).to_le_bytes());
    g
}

/// CRC-32 (IEEE), bitwise (tests only).
pub fn crc32(d: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in d {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A gzip member of `tar` whose DEFLATE stream writes the zero run `tar[at..at + len]` as a
/// back-reference reaching before the start of the stream (distance 32768 > `at`). zlib (Node,
/// Python, GNU gzip) refuses such a stream ("invalid distance too far back"); a decoder that
/// keeps a zero-filled 32 KiB window reads zeros there and accepts it.
pub fn gzip_with_far_reference(tar: &[u8], at: usize, len: u16) -> Vec<u8> {
    assert!(at < 32768 && tar[at..at + usize::from(len)].iter().all(|&b| b == 0));
    let mut toks: Vec<Tok> = tar[..at].iter().map(|&b| Tok::Lit(b)).collect();
    toks.push(Tok::Match { len, dist: 32768 });
    toks.extend(tar[at + usize::from(len)..].iter().map(|&b| Tok::Lit(b)));
    gzip_wrap(&deflate_fixed(&toks), tar)
}

/// A gzip member of `tar` written with literals only, through [`deflate_fixed`] (checks the
/// encoder itself: every decoder must read it back).
pub fn gzip_literals(tar: &[u8]) -> Vec<u8> {
    let toks: Vec<Tok> = tar.iter().map(|&b| Tok::Lit(b)).collect();
    gzip_wrap(&deflate_fixed(&toks), tar)
}

/// `std::process::Command` helper: does `prog --version` run?
pub fn have(prog: &str) -> bool {
    std::process::Command::new(prog)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
