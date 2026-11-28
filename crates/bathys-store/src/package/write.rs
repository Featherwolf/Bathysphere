// SPDX-License-Identifier: GPL-2.0-or-later
//! Deterministic `.bpk` writer (what `bathys-plugin pack` produces).
//!
//! The same files always give the same bytes: entries sorted by path (a directory's `name/`
//! sorts before its children), every directory listed explicitly, POSIX ustar headers with mode
//! 0644 (files) or 0755 (directories), uid/gid 0, empty owner names and mtime 0. Paths longer
//! than 100 bytes use the ustar prefix field when they split at a `/`, otherwise a pax `path`
//! record (with the header name holding the first 100 bytes, as GNU tar writes it). Two zero
//! blocks end the archive; the gzip member has a fixed header ([`super::gzip::DETERMINISTIC_HEADER`]).
//! Whatever it writes, [`super::Archive::read`] reads back unchanged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::tar::{header_block, pax_record, push_data, HeaderSpec, BLOCK};
use super::{normalize_entry_name, PackageError, MAX_ENTRIES};

/// File mode written for regular files.
pub const FILE_MODE: u32 = 0o644;
/// File mode written for directories.
pub const DIR_MODE: u32 = 0o755;

/// Split a path into (prefix, name) for a ustar header, or `None` when it cannot be split.
fn ustar_split(path: &str) -> Option<(&str, &str)> {
    if path.len() <= 100 {
        return Some(("", path));
    }
    // The prefix is everything before some '/', at most 155 bytes; the rest at most 100 bytes.
    path.char_indices()
        .filter(|&(i, c)| {
            c == '/' && i > 0 && i <= 155 && path.len() - i - 1 <= 100 && path.len() - i - 1 > 0
        })
        .map(|(i, _)| (&path[..i], &path[i + 1..]))
        .next()
}

fn push_entry(out: &mut Vec<u8>, path: &str, is_dir: bool, data: &[u8]) {
    let full = if is_dir {
        format!("{path}/")
    } else {
        path.to_owned()
    };
    let (typeflag, mode, size) = if is_dir {
        (b'5', DIR_MODE, 0)
    } else {
        (b'0', FILE_MODE, data.len() as u64)
    };
    match ustar_split(&full) {
        Some((prefix, name)) => {
            out.extend_from_slice(&header_block(&HeaderSpec {
                name: name.as_bytes(),
                prefix: prefix.as_bytes(),
                typeflag,
                size,
                mode,
                mtime: 0,
                gnu: false,
            }));
        }
        None => {
            let rec = pax_record("path", &full);
            out.extend_from_slice(&header_block(&HeaderSpec {
                name: b"././@PaxHeader",
                prefix: b"",
                typeflag: b'x',
                size: rec.len() as u64,
                mode: FILE_MODE,
                mtime: 0,
                gnu: false,
            }));
            push_data(out, rec.as_bytes());
            out.extend_from_slice(&header_block(&HeaderSpec {
                name: &full.as_bytes()[..100],
                prefix: b"",
                typeflag,
                size,
                mode,
                mtime: 0,
                gnu: false,
            }));
        }
    }
    if !is_dir {
        push_data(out, data);
    }
}

/// The uncompressed tar of `files` (normalized package paths → content).
pub fn pack_tar(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, PackageError> {
    let mut dirs: BTreeSet<String> = BTreeSet::new();
    for p in files.keys() {
        let norm = normalize_entry_name(p, false)?;
        if norm.as_deref() != Some(p.as_str()) {
            return Err(PackageError::BadPath {
                path: p.escape_default().to_string(),
                reason: "not a normalized package path",
            });
        }
        let mut cut = 0;
        while let Some(i) = p[cut..].find('/') {
            dirs.insert(p[..cut + i].to_owned());
            cut += i + 1;
        }
    }
    if let Some(clash) = dirs.iter().find(|d| files.contains_key(d.as_str())) {
        return Err(PackageError::Duplicate {
            path: clash.clone(),
            detail: " (as a file and as a directory)".into(),
        });
    }
    if files.len() + dirs.len() > MAX_ENTRIES {
        return Err(PackageError::TooManyEntries { limit: MAX_ENTRIES });
    }
    // Sort keys: directories as "name/" so they precede their children.
    let mut order: Vec<(String, Option<&Vec<u8>>)> =
        dirs.iter().map(|d| (format!("{d}/"), None)).collect();
    order.extend(files.iter().map(|(p, d)| (p.clone(), Some(d))));
    order.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut out = Vec::new();
    for (key, data) in order {
        match data {
            None => push_entry(&mut out, key.trim_end_matches('/'), true, &[]),
            Some(d) => push_entry(&mut out, &key, false, d),
        }
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    Ok(out)
}

/// A deterministic `.bpk` of `files`. The result is checked with [`super::Archive::read`], so a
/// package this writes always opens (as far as the archive rules go).
pub fn pack(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, PackageError> {
    let tar = pack_tar(files)?;
    let bpk = super::gzip::gzip_deterministic(&tar);
    let back = super::Archive::read(&bpk)?;
    if &back.files != files {
        return Err(PackageError::Io(
            "internal error: packed archive does not read back identically".into(),
        ));
    }
    Ok(bpk)
}

/// Collect the regular files below `dir` (paths relative to it, `/`-separated). Symlinks,
/// devices, fifos and sockets are refused, as are names the package rules refuse.
pub fn collect_dir(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, PackageError> {
    fn walk(
        root: &Path,
        rel: &str,
        out: &mut BTreeMap<String, Vec<u8>>,
        total: &mut usize,
    ) -> Result<(), PackageError> {
        let here = if rel.is_empty() {
            root.to_path_buf()
        } else {
            root.join(rel)
        };
        let rd = std::fs::read_dir(&here)
            .map_err(|e| PackageError::Io(format!("{}: {e}", here.display())))?;
        let mut names = Vec::new();
        for ent in rd {
            let ent = ent.map_err(|e| PackageError::Io(format!("{}: {e}", here.display())))?;
            let name = ent
                .file_name()
                .into_string()
                .map_err(|n| PackageError::BadPath {
                    path: n.to_string_lossy().escape_default().to_string(),
                    reason: "not UTF-8",
                })?;
            names.push(name);
        }
        names.sort();
        for name in names {
            let child = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let abs = root.join(&child);
            let md = std::fs::symlink_metadata(&abs)
                .map_err(|e| PackageError::Io(format!("{}: {e}", abs.display())))?;
            let ft = md.file_type();
            if ft.is_dir() {
                normalize_entry_name(&child, true)?;
                walk(root, &child, out, total)?;
            } else if ft.is_file() {
                normalize_entry_name(&child, false)?;
                *total += md.len() as usize;
                if *total > super::MAX_UNCOMPRESSED_BYTES {
                    return Err(PackageError::TooLarge {
                        limit: super::MAX_UNCOMPRESSED_BYTES as u64,
                    });
                }
                let data = std::fs::read(&abs)
                    .map_err(|e| PackageError::Io(format!("{}: {e}", abs.display())))?;
                out.insert(child, data);
            } else {
                let kind = if ft.is_symlink() {
                    "symlink"
                } else {
                    "special file"
                };
                return Err(PackageError::SpecialEntry {
                    path: child,
                    kind: kind.into(),
                });
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    let mut total = 0usize;
    walk(dir, "", &mut out, &mut total)?;
    Ok(out)
}

/// [`pack`] the files below `dir` ([`collect_dir`]).
pub fn pack_dir(dir: &Path) -> Result<Vec<u8>, PackageError> {
    pack(&collect_dir(dir)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
        list.iter()
            .map(|(p, d)| ((*p).to_owned(), d.to_vec()))
            .collect()
    }

    #[test]
    fn deterministic_and_reads_back() {
        let f = files(&[
            ("main.js", b"export default 1;\n"),
            ("assets/icon.png", &[0x89, b'P', b'N', b'G']),
            ("a-b/c.txt", b"x"),
        ]);
        let a = pack(&f).unwrap();
        let b = pack(&f).unwrap();
        assert_eq!(a, b);
        let back = super::super::Archive::read(&a).unwrap();
        assert_eq!(back.files, f);
        assert_eq!(
            back.dirs,
            ["a-b", "assets"].iter().map(|s| s.to_string()).collect()
        );
        // dirs + files counted as entries
        assert_eq!(back.entries, 5);
    }

    #[test]
    fn long_paths_use_prefix_or_pax() {
        let split = format!("assets/{}/{}.txt", "a".repeat(120), "b".repeat(90));
        let unsplittable = format!("assets/{}.txt", "c".repeat(150));
        let f = files(&[(split.as_str(), b"1"), (unsplittable.as_str(), b"2")]);
        let bpk = pack(&f).unwrap();
        let back = super::super::Archive::read(&bpk).unwrap();
        assert_eq!(back.files, f);
    }

    #[test]
    fn ustar_split_rules() {
        assert_eq!(ustar_split("a/b"), Some(("", "a/b")));
        let p = format!("{}/{}", "a".repeat(150), "b".repeat(100));
        assert_eq!(ustar_split(&p), Some((&p[..150], &p[151..])));
        assert_eq!(ustar_split(&format!("{}/x", "a".repeat(200))), None);
        assert_eq!(ustar_split(&"z".repeat(101)), None);
    }

    #[test]
    fn refuses_bad_input() {
        assert!(pack(&files(&[("../x", b"")])).is_err());
        assert!(pack(&files(&[("./x", b"")])).is_err(), "not normalized");
        assert!(pack(&files(&[("a", b""), ("a/b", b"")])).is_err());
    }
}
