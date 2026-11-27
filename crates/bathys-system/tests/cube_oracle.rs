// SPDX-License-Identifier: GPL-2.0-or-later
//! Differential test of `validate_cube_bytes` against the real C library.
//!
//! gamescope's `LoadCubeLut` (`src/color_helpers.cpp`) is a `fgets(line, 2048)` /
//! `sscanf` loop. The oracle below is a minimal C program with the same loop, compiled
//! with the system C compiler and run on generated adversarial inputs (long lines, NULs,
//! odd number syntax, bad sizes, non-UTF-8). Whenever the Rust validator gives a definite
//! answer it must match glibc's; inputs it refuses as libc-dependent are skipped (they are
//! refused, which is safe), but must stay a small minority. Skipped when no C compiler is
//! installed.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use bathys_system::gamescope::looks::validate_cube_bytes;

/// The parsing loop of gamescope's LoadCubeLut, reduced to its accept/reject outcome:
/// prints the edge size for a valid LUT and "null" otherwise.
const ORACLE_C: &str = r#"
#include <stdio.h>
int main(int argc, char **argv) {
    FILE *f = fopen(argv[1], "r");
    if (!f) { puts("null"); return 0; }
    char line[2048];
    int edge = 0;
    long count = 0;
    while (fgets(line, sizeof(line), f)) {
        if (edge) {
            float r, g, b;
            if (sscanf(line, "%f %f %f", &r, &g, &b) == 3) count++;
        } else if (sscanf(line, "LUT_3D_SIZE %d", &edge) == 1) {
            if (edge < 2 || edge > 128) { puts("null"); return 0; }
        }
    }
    long expected = (long)edge * edge * edge;
    if (expected > 0 && expected == count) printf("%d\n", edge); else puts("null");
    return 0;
}
"#;

fn build_oracle(dir: &Path) -> Option<PathBuf> {
    let src = dir.join("oracle.c");
    std::fs::write(&src, ORACLE_C).unwrap();
    let exe = dir.join("oracle");
    for cc in ["cc", "gcc", "clang"] {
        if Command::new(cc)
            .args(["-O0", "-o"])
            .arg(&exe)
            .arg(&src)
            .status()
            .is_ok_and(|s| s.success())
        {
            return Some(exe);
        }
    }
    None
}

/// xorshift64*: deterministic, no dependency.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, xs: &[&'a [u8]]) -> &'a [u8] {
        xs[self.below(xs.len())]
    }
}

const NUMBERS: &[&[u8]] = &[
    b"0",
    b"1",
    b"0.5",
    b"-0.25",
    b"+.5",
    b"1.",
    b".5",
    b"1e3",
    b"1E-2",
    b"2e+1",
    b"1e",
    b"1e+",
    b"0x1p3",
    b"0x",
    b"inf",
    b"-nan",
    b"infinity",
    b".",
    b"-",
    b"+",
    b"1.5.3",
    b"0.1-0.2",
    b"12345678901234567890",
    b"1e999",
    b"0.000001",
];
const SEPS: &[&[u8]] = &[b" ", b" ", b"  ", b"\t", b"", b",", b"\x0b", b"\r"];
const WORDS: &[&[u8]] = &[
    b"TITLE \"x\"",
    b"#",
    b"# 0 0 0",
    b"DOMAIN_MIN 0 0 0",
    b"DOMAIN_MAX 1 1 1",
    b"LUT_1D_SIZE 4",
    b"\xef\xbb\xbf",
    b"caf\xe9",
    b"\x00",
    b"x",
];
const SIZES: &[&[u8]] = &[
    b"LUT_3D_SIZE 2",
    b"LUT_3D_SIZE 2",
    b"LUT_3D_SIZE 2",
    b"LUT_3D_SIZE2",
    b"LUT_3D_SIZE\t2",
    b"LUT_3D_SIZE 3",
    b"LUT_3D_SIZE 1",
    b"LUT_3D_SIZE 129",
    b"LUT_3D_SIZE abc",
    b"LUT_3D_SIZE ",
    b" LUT_3D_SIZE 2",
    b"LUT_3D_SIZE 4294967298",
    b"LUT_3D_SIZE -2",
    b"LUT_3D_SIZE 2.5",
    b"LUT_3D_SIZE +2",
    b"LUT_3D_SIZE 0002",
];

fn eol(rng: &mut Rng, out: &mut Vec<u8>) {
    out.extend_from_slice(if rng.below(20) == 0 { b"\r\n" } else { b"\n" });
}

/// An entry line, usually clean, sometimes with odd separators, numbers or a suffix.
fn entry(rng: &mut Rng, out: &mut Vec<u8>) {
    for i in 0..3 {
        if i > 0 {
            out.extend_from_slice(if rng.below(15) == 0 {
                rng.pick(SEPS)
            } else {
                b" "
            });
        }
        out.extend_from_slice(if rng.below(40) == 0 {
            rng.pick(NUMBERS)
        } else {
            [b"0" as &[u8], b"0.5", b"1.000000", b"0.25", b"-.5", b"1e-3"][rng.below(6)]
        });
    }
    if rng.below(20) == 0 {
        out.extend_from_slice(rng.pick(WORDS));
    }
    eol(rng, out);
}

/// A line that is usually not an entry (but may be: that is the point).
fn noise(rng: &mut Rng, out: &mut Vec<u8>) {
    match rng.below(4) {
        0 => out.extend_from_slice(rng.pick(WORDS)),
        1 => out.extend_from_slice(rng.pick(SIZES)),
        // A long line: fgets splits it at 2047 bytes; the tail may or may not be an entry.
        2 => {
            out.extend_from_slice(b"#");
            let pad = 2040 + rng.below(16);
            out.extend(std::iter::repeat_n(b'x', pad));
            out.extend_from_slice(b"0 0 0");
        }
        _ => {
            for _ in 0..1 + rng.below(3) {
                out.extend_from_slice(rng.pick(NUMBERS));
                out.extend_from_slice(rng.pick(SEPS));
            }
        }
    }
    eol(rng, out);
}

fn generate(rng: &mut Rng) -> Vec<u8> {
    let mut out = Vec::new();
    if rng.below(4) != 0 {
        out.extend_from_slice(b"TITLE \"gen\"\n");
    }
    if rng.below(12) != 0 {
        if rng.below(3) == 0 {
            out.extend_from_slice(rng.pick(SIZES));
        } else {
            out.extend_from_slice(b"LUT_3D_SIZE 2");
        }
        out.push(b'\n');
    }
    // About eight entries, with noise lines in between.
    let entries = match rng.below(6) {
        0 => 7,
        1 => 9,
        _ => 8,
    };
    let noise_lines = rng.below(3);
    let mut kinds: Vec<bool> = std::iter::repeat_n(true, entries)
        .chain(std::iter::repeat_n(false, noise_lines))
        .collect();
    for i in (1..kinds.len()).rev() {
        kinds.swap(i, rng.below(i + 1));
    }
    for is_entry in kinds {
        if is_entry {
            entry(rng, &mut out);
        } else {
            noise(rng, &mut out);
        }
    }
    if rng.below(10) == 0 {
        out.pop(); // no trailing newline
    }
    out
}

#[test]
fn validator_agrees_with_glibc() {
    let dir = tempfile::tempdir().unwrap();
    let Some(oracle) = build_oracle(dir.path()) else {
        eprintln!("SKIP: no C compiler for the LoadCubeLut oracle");
        return;
    };
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut agree_ok, mut agree_err, mut refused) = (0, 0, 0);
    let input = dir.path().join("in.cube");
    for case in 0..4000 {
        let data = generate(&mut rng);
        let mut f = std::fs::File::create(&input).unwrap();
        f.write_all(&data).unwrap();
        drop(f);
        let out = Command::new(&oracle).arg(&input).output().unwrap();
        let c = String::from_utf8(out.stdout).unwrap().trim().to_string();
        match validate_cube_bytes(&data) {
            Ok(n) => {
                assert_eq!(
                    c,
                    n.to_string(),
                    "case {case}: Rust accepted edge {n}, glibc says {c}; input {:?}",
                    String::from_utf8_lossy(&data)
                );
                agree_ok += 1;
            }
            Err(e) if e.to_string().contains("libc") => refused += 1,
            Err(e) => {
                assert_eq!(
                    c,
                    "null",
                    "case {case}: Rust rejected ({e}), glibc accepts; input {:?}",
                    String::from_utf8_lossy(&data)
                );
                agree_err += 1;
            }
        }
    }
    eprintln!("agree: {agree_ok} valid, {agree_err} invalid; refused as libc-dependent: {refused}");
    assert!(
        agree_ok > 200,
        "too few valid cases ({agree_ok}) to mean anything"
    );
    assert!(agree_err > 200, "too few invalid cases ({agree_err})");
    assert!(refused < 1000, "too many refusals ({refused})");
}
