// SPDX-License-Identifier: GPL-2.0-or-later
//! Unit tests of the §3.1 rules and [`Package::open`]. The tricky-archive corpus and the
//! differential test against tools/review are in `tests/archive.rs`.

use super::tar::{header_block, push_data, HeaderSpec};
use super::*;

const MANIFEST: &str = r#"{"manifestVersion":1,"id":"io.github.test.hello","name":"Hello","version":"1.0.0","description":"Says hello.","api":"^1.1"}"#;

fn files(list: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
    list.iter()
        .map(|(p, d)| ((*p).to_owned(), d.to_vec()))
        .collect()
}

fn entry(out: &mut Vec<u8>, name: &str, typeflag: u8, data: &[u8]) {
    out.extend_from_slice(&header_block(&HeaderSpec {
        name: name.as_bytes(),
        prefix: b"",
        typeflag,
        size: data.len() as u64,
        mode: 0o644,
        mtime: 0,
        gnu: false,
    }));
    push_data(out, data);
}

fn tar_of(list: &[(&str, u8, &[u8])]) -> Vec<u8> {
    let mut t = Vec::new();
    for (n, ty, d) in list {
        entry(&mut t, n, *ty, d);
    }
    t.extend_from_slice(&[0u8; 1024]);
    t
}

#[test]
fn names() {
    let ok = |s: &str, dir: bool| normalize_entry_name(s, dir).unwrap();
    assert_eq!(ok("main.js", false).as_deref(), Some("main.js"));
    assert_eq!(ok("./main.js", false).as_deref(), Some("main.js"));
    assert_eq!(ok("assets/", true).as_deref(), Some("assets"));
    assert_eq!(ok("./assets/", true).as_deref(), Some("assets"));
    assert_eq!(ok("./", true), None);
    assert_eq!(ok(".", true), None);
    assert_eq!(
        ok(".hidden/x-y_z.1", false).as_deref(),
        Some(".hidden/x-y_z.1")
    );
    for bad in [
        "/etc/passwd",
        "../x",
        "a/../b",
        "a//b",
        "././x",
        ".//x",
        "a/./b",
        "a b",
        "a\\b",
        "ä",
        "x\n",
        "",
        "assets//",
    ] {
        assert!(
            normalize_entry_name(bad, bad.ends_with('/')).is_err(),
            "{bad:?}"
        );
    }
    assert!(
        matches!(
            normalize_entry_name("x/", false),
            Err(PackageError::Ambiguous(_))
        ),
        "file named x/"
    );
    assert!(normalize_entry_name(".", false).is_err());
    assert!(normalize_entry_name(&"a".repeat(256), false).is_ok());
    assert!(normalize_entry_name(&"a".repeat(257), false).is_err());
}

#[test]
fn duplicates_and_clashes() {
    let dup = tar_of(&[("a", b'0', b"1"), ("./a", b'0', b"2")]);
    assert!(matches!(
        Archive::read_tar(&dup),
        Err(PackageError::Duplicate { .. })
    ));
    let case = tar_of(&[("Main.js", b'0', b"1"), ("main.js", b'0', b"2")]);
    assert!(
        matches!(Archive::read_tar(&case), Err(PackageError::Duplicate { detail, .. }) if detail.contains("case"))
    );
    let case_dir = tar_of(&[("Assets/a", b'0', b"1"), ("assets/b", b'0', b"2")]);
    assert!(Archive::read_tar(&case_dir).is_err());
    let file_dir = tar_of(&[("a", b'0', b"1"), ("a/b", b'0', b"2")]);
    assert!(matches!(
        Archive::read_tar(&file_dir),
        Err(PackageError::Duplicate { .. })
    ));
    let dir_file = tar_of(&[("a/", b'5', b""), ("a", b'0', b"x")]);
    assert!(Archive::read_tar(&dir_file).is_err());
    let dir_twice = tar_of(&[("a/", b'5', b""), ("a/", b'5', b"")]);
    assert!(Archive::read_tar(&dir_twice).is_err());
    // A directory implied by a file and listed afterwards is fine (and parents listed first too).
    let late_dir = tar_of(&[("a/b", b'0', b"x"), ("a/", b'5', b""), ("a/c", b'0', b"y")]);
    let a = Archive::read_tar(&late_dir).unwrap();
    assert_eq!(a.files.len(), 2);
    assert!(a.dirs.contains("a"));
}

#[test]
fn special_entries() {
    for (ty, kind) in [
        (b'1', "hardlink"),
        (b'2', "symlink"),
        (b'3', "character device"),
        (b'4', "block device"),
        (b'6', "fifo"),
        (b'7', "contiguous file"),
        (b'S', "tar type 'S'"),
    ] {
        let t = tar_of(&[("x", ty, b"")]);
        match Archive::read_tar(&t) {
            Err(PackageError::SpecialEntry { kind: k, path }) => {
                assert_eq!(k, kind);
                assert_eq!(path, "x");
            }
            other => panic!("{ty}: {other:?}"),
        }
    }
}

#[test]
fn root_entry_counts_and_is_skipped() {
    let t = tar_of(&[("./", b'5', b""), ("./a", b'0', b"1")]);
    let a = Archive::read_tar(&t).unwrap();
    assert_eq!(a.entries, 2);
    assert_eq!(a.files.keys().collect::<Vec<_>>(), vec!["a"]);
    assert!(
        Archive::read_tar(&tar_of(&[("./", b'0', b"")])).is_err(),
        "root as a regular file"
    );
}

#[test]
fn limits() {
    let names: Vec<String> = (0..MAX_ENTRIES).map(|i| format!("f{i}")).collect();
    let list: Vec<(&str, u8, &[u8])> = names.iter().map(|n| (n.as_str(), b'0', &b""[..])).collect();
    assert!(Archive::read_tar(&tar_of(&list)).is_ok());
    let mut more = list.clone();
    more.push(("one-more", b'0', b""));
    assert!(matches!(
        Archive::read_tar(&tar_of(&more)),
        Err(PackageError::TooManyEntries { .. })
    ));

    let big = vec![b'a'; (MAX_ASSETS_BYTES / 2) as usize + 1];
    let t = tar_of(&[("assets/a", b'0', &big), ("assets/b", b'0', &big)]);
    assert!(matches!(
        Archive::read_tar(&t),
        Err(PackageError::AssetsTooLarge { .. })
    ));
    let t = tar_of(&[("assets/a", b'0', &big), ("other/b", b'0', &big)]);
    assert!(
        Archive::read_tar(&t).is_ok(),
        "only assets/ counts toward 20 MiB"
    );
}

#[test]
fn package_open_checks_manifest_and_paths() {
    let good = write::pack(&files(&[
        ("manifest.json", MANIFEST.as_bytes()),
        ("main.js", b"export default 1;\n"),
        ("README.md", b"# Hi\n"),
        ("LICENSE", b"MIT\n"),
    ]))
    .unwrap();
    let p = Package::open(&good).unwrap();
    assert_eq!(p.manifest().id.as_str(), "io.github.test.hello");
    assert_eq!(p.sha256(), hex::encode(Sha256::digest(&good)));
    p.check_catalog_files().unwrap();

    let no_main = write::pack(&files(&[("manifest.json", MANIFEST.as_bytes())])).unwrap();
    assert!(
        matches!(Package::open(&no_main), Err(PackageError::Manifest(_))),
        "main.js must exist (package path check)"
    );

    let no_manifest = write::pack(&files(&[("main.js", b"1;")])).unwrap();
    assert!(
        matches!(Package::open(&no_manifest), Err(PackageError::Missing(m)) if m == "manifest.json")
    );

    let nul_main = write::pack(&files(&[
        ("manifest.json", MANIFEST.as_bytes()),
        ("main.js", b"a\0b"),
    ]))
    .unwrap();
    assert!(matches!(
        Package::open(&nul_main),
        Err(PackageError::NotText(_))
    ));
    let bad_utf8 = write::pack(&files(&[
        ("manifest.json", MANIFEST.as_bytes()),
        ("main.js", &[0xff, 0xfe]),
    ]))
    .unwrap();
    assert!(matches!(
        Package::open(&bad_utf8),
        Err(PackageError::NotText(_))
    ));

    let with_icon = MANIFEST.replace(
        r#""api":"^1.1""#,
        r#""api":"^1.1","icon":"assets/icon.png""#,
    );
    let missing_icon = write::pack(&files(&[
        ("manifest.json", with_icon.as_bytes()),
        ("main.js", b"1;"),
    ]))
    .unwrap();
    assert!(matches!(
        Package::open(&missing_icon),
        Err(PackageError::Manifest(_))
    ));

    let bad_manifest = write::pack(&files(&[
        ("manifest.json", br#"{"manifestVersion":1}"#),
        ("main.js", b"1;"),
    ]))
    .unwrap();
    assert!(matches!(
        Package::open(&bad_manifest),
        Err(PackageError::Manifest(_))
    ));

    let minimal = write::pack(&files(&[
        ("manifest.json", MANIFEST.as_bytes()),
        ("main.js", b"1;"),
    ]))
    .unwrap();
    assert!(
        Package::open(&minimal)
            .unwrap()
            .check_catalog_files()
            .is_err(),
        "README and LICENSE are catalog-only requirements"
    );
}

#[test]
fn content_digest_matches_review_algorithm() {
    // tools/review: sha256 over `${p}\0${sha256hex(content)}\n` for sorted paths.
    let f = files(&[("b", b"2"), ("a", b"1")]);
    let mut h = Sha256::new();
    for (p, d) in [("a", b"1"), ("b", b"2")] {
        h.update(format!("{p}\0{}\n", hex::encode(Sha256::digest(d))));
    }
    let want = hex::encode(h.finalize());
    let bpk = write::pack(&f).unwrap();
    assert_eq!(Archive::read(&bpk).unwrap().content_digest(), want);
}

#[test]
fn oversized_input_refused_early() {
    let huge = vec![0u8; MAX_COMPRESSED_BYTES + 1];
    assert!(matches!(
        Archive::read(&huge),
        Err(PackageError::TooLarge { .. })
    ));
}

#[test]
fn manifest_with_a_repeated_key_is_refused() {
    let pkg = |m: &str| {
        write::pack(&files(&[
            ("manifest.json", m.as_bytes()),
            ("main.js", b"export default 1;\n"),
        ]))
        .unwrap()
    };
    // Every JSON parser here keeps the last `permissions`; the text an approver or the LLM reads
    // shows the harmless one first.
    let top = MANIFEST.replace(
        r#""api":"^1.1""#,
        r#""api":"^1.1","permissions":[],"permissions":["network"]"#,
    );
    let e = Package::open(&pkg(&top)).unwrap_err();
    assert_eq!(e.code(), "manifest-duplicate-key", "{e}");
    assert!(e.to_string().contains("permissions"), "{e}");
    let nested = MANIFEST.replace(
        r#""api":"^1.1""#,
        r#""api":"^1.1","contributes":{"panels":[{"id":"a","title":"A","title":"B"}]}"#,
    );
    assert_eq!(
        Package::open(&pkg(&nested)).unwrap_err().code(),
        "manifest-duplicate-key"
    );
    // The same key in different objects is fine.
    let ok = MANIFEST.replace(
        r#""api":"^1.1""#,
        r#""api":"^1.1","contributes":{"panels":[{"id":"a","title":"A"},{"id":"b","title":"B"}]}"#,
    );
    Package::open(&pkg(&ok)).unwrap();
    // Not JSON at all: the validator's error, not this one.
    assert_eq!(
        Package::open(&pkg("{\"id\":")).unwrap_err().code(),
        "manifest"
    );
}
