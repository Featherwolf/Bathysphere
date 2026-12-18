// SPDX-License-Identifier: GPL-2.0-or-later
//! Tar corpus tests for the strict `.bpk` reader, and a differential test against tools/review's
//! reader: over its sample corpus (packed by bathys-plugin's writer, GNU tar and Python's tarfile
//! in every format) and over a set of tricky archives built here, the store must never accept an
//! archive the review flags, and whenever the store accepts, both must see exactly the same files.
//! Where the store is stricter than the review (it refuses an archive the review reads without a
//! finding) the case says so; any other disagreement fails the test.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use bathys_store::package::gzip::gzip_deterministic;
use bathys_store::package::tar::pax_record;
use bathys_store::package::{write, Archive, Package, PackageError, MAX_ENTRIES};
use sha2::{Digest, Sha256};
use support::craft::{have, Tar, MAIN, MANIFEST};

#[derive(Debug, Clone, Copy)]
enum Expect {
    /// The store accepts.
    Accept,
    /// The store refuses with this error code; the review flags it too.
    Refuse(&'static str),
    /// The store refuses with this code; the review may read it without a finding (the store is
    /// stricter than §3.1 strictly needs, to keep every reader in agreement).
    Stricter(&'static str),
}

struct Case {
    name: &'static str,
    bpk: Vec<u8>,
    expect: Expect,
}

fn case(name: &'static str, bpk: Vec<u8>, expect: Expect) -> Case {
    Case { name, bpk, expect }
}

fn ok_tar() -> Tar {
    let mut t = Tar::posix();
    t.base().file("main.js", MAIN);
    t
}

fn tricky_cases() -> Vec<Case> {
    use Expect::*;
    let mut v = Vec::new();

    // --- clean archives -------------------------------------------------------------------
    v.push(case("clean-posix", ok_tar().end().bpk(), Accept));
    v.push(case(
        "clean-dot-slash-root",
        {
            let mut t = Tar::posix();
            t.dir("./")
                .file("./manifest.json", MANIFEST.as_bytes())
                .file("./main.js", MAIN)
                .file("./README.md", b"r")
                .file("./LICENSE", b"l")
                .dir("./assets/")
                .file("./assets/x.txt", b"x")
                .end();
            t.bpk()
        },
        Accept,
    ));
    v.push(case(
        "clean-gnu",
        {
            let mut t = Tar::gnu();
            t.base().file("main.js", MAIN).end();
            t.bpk()
        },
        Accept,
    ));
    v.push(case(
        "zero-padding-after-end",
        {
            let mut t = ok_tar();
            t.end();
            t.buf.resize(t.buf.len() + 8 * 512, 0);
            t.bpk()
        },
        Accept,
    ));
    v.push(case(
        "pax-size-equal-to-header",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("size", &MAIN.len().to_string()), ("mtime", "1700000000.5")])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Accept,
    ));
    let long = format!("assets/{}/{}.txt", "a".repeat(80), "b".repeat(60));
    v.push(case(
        "pax-long-path-gnu-tar-style",
        {
            let mut t = ok_tar();
            t.pax(&[("path", &long), ("atime", "1.0")])
                .file(&long[..100], b"deep")
                .end();
            t.bpk()
        },
        Accept,
    ));
    v.push(case(
        "gnu-long-name-well-formed",
        {
            let mut t = Tar::gnu();
            t.base()
                .file("main.js", MAIN)
                .long_name(&long)
                .file(&long[..100], b"deep")
                .end();
            t.bpk()
        },
        Accept,
    ));
    v.push(case(
        "pax-xattrs-ignored",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[
                    ("SCHILY.xattr.user.x", "1"),
                    ("LIBARCHIVE.xattr.user.y", "eQ=="),
                ])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Accept,
    ));

    // --- review flags these (pax/global/prefix/end/gzip/duplicates/types/paths) ------------
    v.push(case(
        "pax-size-hides-entry",
        {
            // The review test: header size 0, pax size covering an inner tar that hides a main.js.
            let inner = {
                let mut i = Tar::posix();
                i.file("main.js", b"export default 1;\n").end();
                i.tar()
            };
            let mut t = Tar::posix();
            t.base().pax(&[("size", &inner.len().to_string())]).header(
                "assets/notes.txt",
                b'0',
                0,
                |_| {},
            );
            t.buf.extend_from_slice(&inner);
            t.file(
                "main.js",
                b"globalThis.__bathys.call('clipboard.write', { text: 'real' });\n",
            )
            .end();
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "pax-size-differs",
        {
            let mut t = Tar::posix();
            t.base().pax(&[("size", "0")]).file("main.js", MAIN).end();
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "global-pax-path",
        {
            let mut t = Tar::posix();
            t.pax_raw(b'g', pax_record("path", "main.js").as_bytes())
                .base()
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "global-pax-size",
        {
            let mut t = Tar::posix();
            t.pax_raw(b'g', pax_record("size", "3").as_bytes())
                .base()
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "gnu-header-prefix-junk",
        {
            let mut t = Tar::gnu();
            t.base()
                .header("main.js", b'0', MAIN.len() as u64, |h| h[345] = b'x')
                .data(MAIN)
                .end();
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "data-after-end-of-archive",
        {
            let mut t = ok_tar();
            t.end();
            let mut extra = Tar::posix();
            extra.file("assets/x.txt", b"y").end();
            t.buf.extend_from_slice(&extra.buf);
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "two-gzip-members",
        {
            let a = ok_tar().end().bpk();
            let mut b = Tar::posix();
            b.file("assets/y.txt", b"z").end();
            [a, b.bpk()].concat()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "garbage-after-gzip",
        [ok_tar().end().bpk(), b"GARBAGE".to_vec()].concat(),
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "duplicate-file",
        {
            let mut t = ok_tar();
            t.file("main.js", b"/* second copy */").end();
            t.bpk()
        },
        Refuse("duplicate-entry"),
    ));
    v.push(case(
        "duplicate-file-dot-slash",
        {
            let mut t = ok_tar();
            t.file("./main.js", b"/* second copy */").end();
            t.bpk()
        },
        Refuse("duplicate-entry"),
    ));
    for (name, ty, link) in [
        ("symlink", b'2', "/home/user/.ssh/id_rsa"),
        ("hardlink", b'1', "main.js"),
        ("char-device", b'3', ""),
        ("block-device", b'4', ""),
        ("fifo", b'6', ""),
    ] {
        v.push(case(
            name,
            {
                let mut t = ok_tar();
                t.typed("assets/special", ty, link).end();
                t.bpk()
            },
            Refuse("special-entry"),
        ));
    }
    for (name, path) in [
        ("dotdot", "../escape.txt"),
        ("dotdot-inner", "assets/../../escape.txt"),
        ("absolute", "/etc/passwd"),
        ("space", "assets/na me.png"),
        ("backslash", "assets\\win.png"),
        ("non-ascii", "assets/\u{e4}.png"),
    ] {
        v.push(case(
            name,
            {
                let mut t = ok_tar();
                t.file(path, b"x").end();
                t.bpk()
            },
            Refuse("bad-path"),
        ));
    }
    v.push(case(
        "regular-file-named-with-slash",
        {
            let mut t = ok_tar();
            t.file("assets/", b"").end();
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "pax-gnu-sparse",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("GNU.sparse.major", "1"), ("GNU.sparse.minor", "0")])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Refuse("ambiguous-archive"),
    ));
    v.push(case(
        "bad-checksum",
        {
            let mut t = ok_tar();
            t.end();
            t.buf[0] ^= 0x20;
            t.bpk()
        },
        Refuse("tar"),
    ));
    v.push(case(
        "truncated-entry",
        {
            let mut t = ok_tar();
            t.header("assets/big.txt", b'0', 4096, |_| {});
            t.buf.extend_from_slice(&[b'a'; 512]);
            t.bpk()
        },
        Refuse("tar"),
    ));
    v.push(case(
        "not-gzip",
        b"PK\x03\x04 not a tarball".to_vec(),
        Refuse("gzip"),
    ));
    v.push(case(
        "too-many-entries",
        {
            let mut t = ok_tar();
            for i in 0..MAX_ENTRIES {
                t.file(&format!("assets/f{i}.txt"), b"");
            }
            t.end();
            t.bpk()
        },
        Refuse("too-many-entries"),
    ));
    v.push(case(
        "gzip-bomb",
        {
            let mut t = ok_tar();
            t.file("assets/big.txt", &vec![b'A'; 51 * 1024 * 1024])
                .end();
            t.bpk()
        },
        Refuse("too-large"),
    ));
    v.push(case(
        "assets-over-20-mib",
        {
            let mut t = ok_tar();
            t.file("assets/a.txt", &vec![b'a'; 11 * 1024 * 1024])
                .file("assets/b.txt", &vec![b'b'; 10 * 1024 * 1024])
                .end();
            t.bpk()
        },
        Refuse("assets-too-large"),
    ));

    // --- the store is stricter than the review ----------------------------------------------
    v.push(case(
        "global-pax-comment-only",
        {
            // What `git archive` writes. Harmless, but "no global headers" keeps the rule simple.
            let mut t = Tar::posix();
            t.pax_raw(
                b'g',
                pax_record("comment", "0123456789abcdef0123456789abcdef01234567").as_bytes(),
            )
            .base()
            .file("main.js", MAIN)
            .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "pax-path-unrelated-to-header-name",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("path", "main.js")])
                .file("evil.js", MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "two-pax-headers",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("path", "main.js")])
                .pax(&[("path", "main.jsx")])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "pax-header-then-end",
        {
            let mut t = ok_tar();
            t.pax(&[("path", "assets/ghost.txt")]).end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "pax-duplicate-key",
        {
            let mut t = Tar::posix();
            t.base()
                .pax_raw(
                    b'x',
                    format!("{}{}", pax_record("mtime", "1"), pax_record("mtime", "2")).as_bytes(),
                )
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "pax-linkpath-on-file",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("linkpath", "/etc/passwd")])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Stricter("special-entry"),
    ));
    v.push(case(
        "pax-hdrcharset",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("hdrcharset", "BINARY")])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "pax-unknown-key",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("VENDOR.whatever", "1")])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "pax-malformed-record",
        {
            let mut t = Tar::posix();
            t.base()
                .pax_raw(b'x', b"99 path=main.js\n")
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Stricter("tar"),
    ));
    v.push(case(
        "gnu-long-name-junk-after-nul",
        {
            let mut t = Tar::gnu();
            let mut d = long.as_bytes().to_vec();
            d.extend_from_slice(b"\0junk\0");
            t.base()
                .file("main.js", MAIN)
                .header("././@LongLink", b'L', d.len() as u64, |_| {})
                .data(&d)
                .file(&long[..100], b"deep")
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "gnu-long-name-header-mismatch",
        {
            let mut t = Tar::gnu();
            t.base()
                .file("main.js", MAIN)
                .long_name(&long)
                .file("assets/other.txt", b"deep")
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "gnu-long-link",
        {
            let mut t = Tar::gnu();
            t.base()
                .file("main.js", MAIN)
                .header("././@LongLink", b'K', 4, |_| {})
                .data(b"abc\0")
                .file("assets/x.txt", b"x")
                .end();
            t.bpk()
        },
        Stricter("special-entry"),
    ));
    v.push(case(
        "gnu-header-octal-atime",
        {
            let mut t = Tar::gnu();
            t.base()
                .header("main.js", b'0', MAIN.len() as u64, |h| {
                    h[345..357].copy_from_slice(b"14560100000\0")
                })
                .data(MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "mixed-posix-and-gnu-headers",
        {
            let mut t = Tar::posix();
            t.base();
            t.gnu = true;
            t.file("main.js", MAIN).end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "v7-header-no-magic",
        {
            let mut t = ok_tar();
            t.header("assets/old.txt", b'0', 1, |h| h[257..265].fill(0))
                .data(b"o")
                .end();
            t.bpk()
        },
        Stricter("tar"),
    ));
    v.push(case("no-end-of-archive", ok_tar().bpk(), Stricter("tar")));
    v.push(case(
        "zeros-after-gzip",
        [ok_tar().end().bpk(), vec![0u8; 16]].concat(),
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "base-256-size",
        {
            let mut t = Tar::posix();
            t.base()
                .header("main.js", b'0', 0, |h| {
                    h[124..136].fill(0);
                    h[124] = 0x80;
                    h[135] = MAIN.len() as u8;
                })
                .data(MAIN)
                .end();
            t.bpk()
        },
        Stricter("tar"),
    ));
    v.push(case(
        "contiguous-file-type-7",
        {
            let mut t = Tar::posix();
            t.base()
                .header("main.js", b'7', MAIN.len() as u64, |_| {})
                .data(MAIN)
                .end();
            t.bpk()
        },
        Stricter("special-entry"),
    ));
    v.push(case(
        "directory-with-data",
        {
            let mut t = ok_tar();
            t.header("assets/", b'5', 5, |_| {}).data(b"hello").end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "case-insensitive-duplicate",
        {
            let mut t = ok_tar();
            t.file("Main.js", b"other").end();
            t.bpk()
        },
        Stricter("duplicate-entry"),
    ));
    v.push(case(
        "file-and-directory-clash",
        {
            let mut t = ok_tar();
            t.file("assets", b"file").file("assets/x.txt", b"x").end();
            t.bpk()
        },
        Stricter("duplicate-entry"),
    ));
    v.push(case(
        "directory-twice",
        {
            let mut t = ok_tar();
            t.dir("assets/").dir("assets/").end();
            t.bpk()
        },
        Stricter("duplicate-entry"),
    ));
    v.push(case(
        "dot-slash-slash",
        {
            let mut t = Tar::posix();
            t.base().file(".//main.js", MAIN).end();
            t.bpk()
        },
        Stricter("bad-path"),
    ));
    v.push(case(
        "name-bytes-after-nul",
        {
            let mut t = Tar::posix();
            t.base()
                .header("main.js", b'0', MAIN.len() as u64, |h| {
                    h[50..55].copy_from_slice(b"hide!")
                })
                .data(MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "link-name-on-regular-file",
        {
            let mut t = Tar::posix();
            t.base()
                .header("main.js", b'0', MAIN.len() as u64, |h| {
                    h[157..164].copy_from_slice(b"elsewhr")
                })
                .data(MAIN)
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    v.push(case(
        "path-over-256-bytes",
        {
            let p = format!("assets/{}", "x".repeat(250));
            let mut t = ok_tar();
            t.pax(&[("path", &p)]).file(&p[..100], b"x").end();
            t.bpk()
        },
        Stricter("bad-path"),
    ));
    v.push(case(
        "gzip-reserved-flag",
        {
            let mut g = ok_tar().end().bpk();
            g[3] = 0x80;
            g
        },
        Stricter("ambiguous-archive"),
    ));

    // --- archive attacks ------------------------------------------------------------------
    v.push(case(
        "deflate-literals-only",
        {
            let mut t = ok_tar();
            t.end();
            support::craft::gzip_literals(&t.tar())
        },
        Accept,
    ));
    v.push(case(
        // zlib refuses a back-reference that reaches before the start of the stream; a decoder
        // with a zero-filled window reads zeros there. Here the zeros are the padding after the
        // manifest's data, so that decoder sees a complete, valid package.
        "deflate-distance-too-far-back",
        {
            let mut t = ok_tar();
            t.end();
            let tar = t.tar();
            support::craft::gzip_with_far_reference(&tar, 512 + MANIFEST.len(), 8)
        },
        Refuse("gzip"),
    ));
    v.push(case(
        // A pax path the header name is only a short start of: readers that ignore pax (tar-rs's
        // `Header::path`, minimal readers) see `assets/e`, the others `assets/extra.js`. GNU tar
        // and Python write a pax path only for names over 100 bytes, with the header name holding
        // the first 100.
        "pax-path-short-extension-of-header-name",
        {
            let mut t = ok_tar();
            t.pax(&[("path", "assets/extra.js")])
                .file("assets/e", b"1;")
                .end();
            t.bpk()
        },
        Stricter("ambiguous-archive"),
    ));
    // Unicode look-alikes and normalisation duplicates: only ASCII names exist in a package, so
    // NFC/NFD pairs, the Kelvin sign (case-folds to `k`) and dotless i never reach a file system.
    for (name, path) in [
        ("unicode-nfc-name", "assets/caf\u{e9}.txt"),
        ("unicode-nfd-name", "assets/cafe\u{301}.txt"),
        ("unicode-kelvin-sign", "assets/\u{212a}ey.txt"),
        ("unicode-dotless-i", "assets/\u{131}con.png"),
    ] {
        let mut t = ok_tar();
        t.file(path, b"1").end();
        v.push(case(name, t.bpk(), Refuse("bad-path")));
    }
    // Traversal through the extended headers rather than the name field.
    v.push(case(
        "pax-path-traversal",
        {
            let p = format!("../../{}/.bashrc", "x".repeat(100));
            let mut t = ok_tar();
            t.pax(&[("path", &p)]).file(&p[..100], b"evil").end();
            t.bpk()
        },
        Refuse("bad-path"),
    ));
    v.push(case(
        "gnu-long-name-traversal",
        {
            let p = format!("assets/../../{}.js", "y".repeat(100));
            let mut t = Tar::gnu();
            t.base()
                .file("main.js", MAIN)
                .long_name(&p)
                .file(&p[..100], b"evil")
                .end();
            t.bpk()
        },
        Refuse("bad-path"),
    ));
    v.push(case(
        "pax-path-equal-to-header-name",
        {
            let mut t = Tar::posix();
            t.base()
                .pax(&[("path", "main.js")])
                .file("main.js", MAIN)
                .end();
            t.bpk()
        },
        Accept,
    ));
    v.push(case(
        "pax-long-path-with-ustar-prefix",
        {
            let p = format!("assets/{}/{}.txt", "d".repeat(60), "f".repeat(60));
            let cut = p.rfind('/').unwrap();
            let (pre, name) = (p[..cut].to_owned(), p[cut + 1..].to_owned());
            let mut t = ok_tar();
            t.pax(&[("path", &p)])
                .header(&name, b'0', 1, |h| {
                    h[345..345 + pre.len()].copy_from_slice(pre.as_bytes())
                })
                .data(b"x")
                .end();
            t.bpk()
        },
        Accept,
    ));
    v
}

#[test]
fn far_reference_helper_and_zlib_behaviour() {
    // The crafting helper itself: a back-reference inside the window decodes the same in every
    // decoder (flate2 here), so refusing the out-of-range one is about the distance, not about
    // the encoder.
    use support::craft::{deflate_fixed, gzip_wrap, Tok};
    let plain = b"abcabcabcX";
    let toks = [
        Tok::Lit(b'a'),
        Tok::Lit(b'b'),
        Tok::Lit(b'c'),
        Tok::Match { len: 6, dist: 3 },
        Tok::Lit(b'X'),
    ];
    let g = gzip_wrap(&deflate_fixed(&toks), plain);
    assert_eq!(
        bathys_store::package::gzip::gunzip_single_member(&g, 100).unwrap(),
        plain
    );
    use std::io::Read;
    let mut back = Vec::new();
    flate2::read::GzDecoder::new(&g[..])
        .read_to_end(&mut back)
        .unwrap();
    assert_eq!(back, plain);
    // flate2's streaming decoder (miniz_oxide, zero-filled window) reads the far reference as
    // zeros: this is the decoder behaviour the store must not inherit.
    let mut t = ok_tar();
    t.end();
    let tar = t.tar();
    let bad = support::craft::gzip_with_far_reference(&tar, 512 + MANIFEST.len(), 8);
    let mut streamed = Vec::new();
    let r = flate2::read::GzDecoder::new(&bad[..]).read_to_end(&mut streamed);
    eprintln!(
        "flate2 GzDecoder on the far reference: {:?}",
        r.as_ref().map(|_| "accepted")
    );
    // With python3 (zlib) present, confirm zlib refuses it, as Node's zlib in tools/review does.
    if have("python3") {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("far.gz");
        std::fs::write(&f, &bad).unwrap();
        let out = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import gzip,sys\ntry:\n gzip.decompress(open(sys.argv[1],'rb').read()); print('ok')\nexcept Exception as e: print('refused', e)",
            ])
            .arg(&f)
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.starts_with("refused"), "zlib: {s}");
        assert!(s.contains("too far"), "zlib: {s}");
    }
}

#[test]
fn many_unique_pax_keys_read_in_linear_time() {
    // 700 entries, each with a 64 KiB pax header of ~3,000 distinct `SCHILY.xattr.*` keys: a
    // quadratic duplicate-key check turns this into billions of string comparisons in hostd's
    // install and in the CI store check.
    let mut recs = String::new();
    let mut i = 0;
    loop {
        let r = pax_record(&format!("SCHILY.xattr.user.k{i:05}"), "v");
        if recs.len() + r.len() > bathys_store::package::tar::MAX_PAX_BYTES {
            break;
        }
        recs.push_str(&r);
        i += 1;
    }
    let mut t = Tar::posix();
    t.base().file("main.js", MAIN);
    for n in 0..700 {
        t.pax_raw(b'x', recs.as_bytes())
            .file(&format!("assets/f{n}.txt"), b"x");
    }
    t.end();
    let tar = t.tar();
    let start = std::time::Instant::now();
    let a = Archive::read_tar(&tar).unwrap();
    let took = start.elapsed();
    eprintln!("{i} pax keys x 700 entries read in {took:?}");
    assert_eq!(a.files.len(), 704);
    assert!(
        took < std::time::Duration::from_secs(10),
        "pax key checks are not linear: {took:?}"
    );
}

#[test]
fn oversized_manifest_is_refused_before_it_is_parsed() {
    // serde_json builds a `Value` before any manifest rule runs: a 40 MiB `manifest.json` of
    // `[0,0,0,…]` is 20 M array elements of 32 bytes each, ~640 MiB of memory in hostd for one
    // local install. The 256 KiB compact-size rule (§3.2) only applies after that.
    let mut body = String::with_capacity(4 << 20);
    body.push('[');
    while body.len() < (2 << 20) {
        body.push_str("0,");
    }
    body.push_str("0]");
    let mut t = Tar::posix();
    t.file("manifest.json", body.as_bytes())
        .file("main.js", MAIN)
        .end();
    let e = Package::open(&t.bpk()).unwrap_err();
    assert_eq!(e.code(), "manifest-too-large", "{e}");
    // A pretty-printed manifest well over 256 KiB of text but under the cap still reaches the
    // validator (which judges its compact size).
    let spaced = MANIFEST.replace(',', &format!(",{}", " ".repeat(64 * 1024)));
    let mut t = Tar::posix();
    t.file("manifest.json", spaced.as_bytes())
        .file("main.js", MAIN)
        .end();
    Package::open(&t.bpk()).unwrap();
}

fn code_of(r: &Result<Archive, PackageError>) -> Option<&'static str> {
    r.as_ref().err().map(PackageError::code)
}

#[test]
fn tricky_archives_store_verdicts() {
    for c in tricky_cases() {
        let r = Archive::read(&c.bpk);
        match c.expect {
            Expect::Accept => {
                let a = r.unwrap_or_else(|e| panic!("{}: expected accept, got {e}", c.name));
                // Every accepted tricky archive is also a complete package.
                Package::open(&c.bpk)
                    .unwrap_or_else(|e| panic!("{}: archive ok but package refused: {e}", c.name));
                assert!(a.files.contains_key("main.js"), "{}", c.name);
            }
            Expect::Refuse(code) | Expect::Stricter(code) => {
                assert_eq!(
                    code_of(&r),
                    Some(code),
                    "{}: {:?}",
                    c.name,
                    r.as_ref().err().map(ToString::to_string)
                );
            }
        }
    }
}

#[test]
fn accepted_archives_extract_what_was_read() {
    // The pax-size and long-name cases: what the reader returns is exactly what lands on disk.
    for c in tricky_cases()
        .into_iter()
        .filter(|c| matches!(c.expect, Expect::Accept))
    {
        let pkg = Package::open(&c.bpk).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out =
            bathys_store::package::extract::extract_new(pkg.archive(), dir.path(), "x").unwrap();
        for (p, d) in pkg.files() {
            assert_eq!(&std::fs::read(out.join(p)).unwrap(), d, "{}: {p}", c.name);
        }
        bathys_store::package::extract::remove_tree(&out).unwrap();
    }
}

// ---------------------------------------------------------------------------------------------
// Differential test against tools/review
// ---------------------------------------------------------------------------------------------

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Compile tools/review into a scratch directory under the cargo target dir (so its bare imports
/// resolve through the repository's node_modules) and return that directory. `None` when node or
/// the TypeScript compiler is not available.
fn compile_review() -> Option<PathBuf> {
    let root = repo_root();
    let tsc = root.join("node_modules/.bin/tsc");
    if !tsc.exists() || !have("node") {
        return None;
    }
    let out = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("bathys-store-review-js-{}", std::process::id()));
    let st = Command::new(&tsc)
        .args(["-p", "tools/review/tsconfig.json", "--outDir"])
        .arg(&out)
        .args(["--sourceMap", "false"])
        .current_dir(&root)
        .status()
        .ok()?;
    assert!(st.success(), "tsc failed to compile tools/review");
    // Bare imports (acorn, ajv) resolve by walking up from the compiled files; when the target
    // dir is outside the repository (CARGO_TARGET_DIR elsewhere), link node_modules in.
    if !out.starts_with(&root) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("node_modules"), out.join("node_modules")).unwrap();
    }
    Some(out)
}

#[derive(serde::Deserialize, Debug)]
struct ReviewResult {
    file: String,
    problems: Vec<String>,
    files: BTreeMap<String, String>,
    #[serde(rename = "checkError")]
    check_error: Option<String>,
}

fn run_review(js: &Path, files: &[PathBuf]) -> Vec<ReviewResult> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/review_reader.mjs");
    let out = Command::new("node")
        .arg(script)
        .arg(js)
        .args(files)
        .output()
        .expect("node runs");
    assert!(
        out.status.success(),
        "review reader failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("review reader JSON")
}

fn store_files(a: &Archive) -> BTreeMap<String, String> {
    a.files
        .iter()
        .map(|(p, d)| (p.clone(), hex::encode(Sha256::digest(d))))
        .collect()
}

/// Pack every review corpus sample (next/ and prev/) with our writer, GNU tar (gnu, pax, ustar)
/// and Python's tarfile (pax, gnu, ustar), as far as those tools exist here.
fn corpus_archives(out: &Path) -> Vec<(String, PathBuf, BTreeMap<String, Vec<u8>>)> {
    let corpus = repo_root().join("tools/review/test/corpus");
    let mut samples: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(&corpus).unwrap() {
        let p = e.unwrap().path();
        for sub in ["next", "prev"] {
            if p.join(sub).join("manifest.json").exists() {
                samples.push(p.join(sub));
            }
        }
    }
    samples.sort();
    assert!(
        samples.len() >= 23,
        "review corpus not found at {}",
        corpus.display()
    );
    let gnu_tar = Command::new("tar")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("GNU tar"))
        .unwrap_or(false);
    let python = have("python3");
    let mut v = Vec::new();
    for s in samples {
        let label = format!(
            "{}-{}",
            s.parent().unwrap().file_name().unwrap().to_string_lossy(),
            s.file_name().unwrap().to_string_lossy()
        );
        let files = write::collect_dir(&s).unwrap();
        let ours = out.join(format!("{label}-bathys.bpk"));
        std::fs::write(&ours, write::pack(&files).unwrap()).unwrap();
        v.push((format!("{label}-bathys"), ours, files.clone()));
        let mut names: Vec<String> = std::fs::read_dir(&s)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        if gnu_tar {
            for fmt in ["gnu", "pax", "ustar"] {
                let f = out.join(format!("{label}-tar-{fmt}.bpk"));
                let st = Command::new("tar")
                    .arg(format!("--format={fmt}"))
                    .arg("-C")
                    .arg(&s)
                    .arg("-czf")
                    .arg(&f)
                    .args(&names)
                    .status()
                    .unwrap();
                assert!(st.success());
                v.push((format!("{label}-tar-{fmt}"), f, files.clone()));
            }
        }
        if python {
            for fmt in ["PAX_FORMAT", "GNU_FORMAT", "USTAR_FORMAT"] {
                let f = out.join(format!("{label}-py-{fmt}.bpk"));
                let code = format!(
                    "import tarfile,os,sys\nwith tarfile.open(sys.argv[2],'w:gz',format=tarfile.{fmt}) as t:\n  [t.add(os.path.join(sys.argv[1],n),arcname=n) for n in sorted(os.listdir(sys.argv[1]))]"
                );
                let st = Command::new("python3")
                    .args(["-I", "-c", &code])
                    .arg(&s)
                    .arg(&f)
                    .status()
                    .unwrap();
                assert!(st.success());
                v.push((format!("{label}-py-{fmt}"), f, files.clone()));
            }
        }
    }
    v
}

#[test]
fn differential_against_tools_review() {
    let Some(js) = compile_review() else {
        assert!(
            std::env::var_os("BATHYS_REQUIRE_NODE").is_none(),
            "node/tsc required but not found"
        );
        eprintln!("SKIPPED: node or node_modules/.bin/tsc not found; differential test not run");
        return;
    };
    let dir = tempfile::tempdir().unwrap();

    // 1. The review corpus, packed by every writer available: both accept, same files.
    let corpus = corpus_archives(dir.path());
    let paths: Vec<PathBuf> = corpus.iter().map(|c| c.1.clone()).collect();
    let review = run_review(&js, &paths);
    assert_eq!(review.len(), corpus.len());
    for ((label, path, expected), r) in corpus.iter().zip(&review) {
        let bytes = std::fs::read(path).unwrap();
        let ours = Archive::read(&bytes)
            .unwrap_or_else(|e| panic!("{label}: store refused a clean corpus archive: {e}"));
        assert!(
            r.problems.is_empty(),
            "{label}: review flagged a clean archive: {:?}",
            r.problems
        );
        assert_eq!(
            &ours.files, expected,
            "{label}: store read other files than the directory holds"
        );
        assert_eq!(
            store_files(&ours),
            r.files,
            "{label}: review and store saw different files"
        );
    }
    let n_corpus = corpus.len();

    // 2. Tricky archives.
    let cases = tricky_cases();
    let mut paths = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let p = dir.path().join(format!("t{i:03}-{}.bpk", c.name));
        std::fs::write(&p, &c.bpk).unwrap();
        paths.push(p);
    }
    let review = run_review(&js, &paths);
    let mut table = Vec::new();
    let mut stricter_confirmed = 0;
    for (c, r) in cases.iter().zip(&review) {
        let ours = Archive::read(&c.bpk);
        let review_refuses = !r.problems.is_empty();
        match (&ours, review_refuses) {
            (Ok(a), false) => assert_eq!(store_files(a), r.files, "{}: both accept but saw different files", c.name),
            (Ok(_), true) => panic!("{}: the store accepts an archive the review flags: {:?}", c.name, r.problems),
            (Err(e), false) => assert!(
                matches!(c.expect, Expect::Stricter(_)),
                "{}: the store refuses ({e}) an archive the review reads cleanly, and the case is not marked Stricter",
                c.name
            ),
            (Err(_), true) => {}
        }
        if let Expect::Refuse(_) = c.expect {
            assert!(
                review_refuses,
                "{}: expected the review to flag it too (files seen: {:?})",
                c.name,
                r.files.keys().collect::<Vec<_>>()
            );
        }
        if matches!(c.expect, Expect::Stricter(_)) && !review_refuses {
            stricter_confirmed += 1;
        }
        table.push(format!(
            "{:<38} store={:<22} review={}{}",
            c.name,
            ours.as_ref()
                .map(|_| "accept".to_owned())
                .unwrap_or_else(|e| format!("refuse:{}", e.code())),
            if review_refuses { "flag" } else { "clean" },
            r.check_error
                .as_ref()
                .map(|e| format!(" (check error: {e})"))
                .unwrap_or_default()
        ));
        assert_eq!(
            r.file,
            paths[table.len() - 1]
                .file_name()
                .unwrap()
                .to_string_lossy()
        );
    }
    eprintln!(
        "differential: {n_corpus} corpus archives agree; {} tricky archives:\n{}",
        cases.len(),
        table.join("\n")
    );
    eprintln!("store stricter than review on {stricter_confirmed} tricky archives");
    let _ = std::fs::remove_dir_all(&js);
}

#[test]
fn deterministic_writer_matches_review_digest_and_reads_back() {
    // Packing the same directory twice gives the same bytes, and the content digest matches the
    // directory's (what tools/review records as contentSha256 for both forms).
    let s = repo_root().join("tools/review/test/corpus/sce0e62/next");
    let files = write::collect_dir(&s).unwrap();
    let a = write::pack(&files).unwrap();
    let b = write::pack_dir(&s).unwrap();
    assert_eq!(a, b);
    let digest = bathys_store::package::content_digest(
        files.iter().map(|(p, d)| (p.as_str(), d.as_slice())),
    );
    assert_eq!(Archive::read(&a).unwrap().content_digest(), digest);
    // Our gzip is a single member with a fixed header.
    assert_eq!(&a[..10], &bathys_store::package::gzip::DETERMINISTIC_HEADER);
    assert_eq!(gzip_deterministic(b"x"), gzip_deterministic(b"x"));
}
