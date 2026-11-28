// SPDX-License-Identifier: GPL-2.0-or-later
//! The `.bpk` package format (§3.1): a strict reader, a deterministic writer and extraction.
//!
//! [`Package::open`] is the only way bytes become a package. It decompresses exactly one gzip
//! member ([`gzip`]), reads the tar with a reader that refuses every construct tar
//! implementations read differently ([`tar`]), applies the §3.1 extraction rules (regular files
//! and directories only, names `[A-Za-z0-9._/-]` without absolute paths, `.` or `..` segments, at
//! most 2,000 entries, 50 MiB uncompressed, `assets/` at most 20 MiB) plus a few that keep the
//! review and the install identical (no duplicate paths, also not ASCII-case-insensitively; no
//! file that is also a directory; `main` is UTF-8 text without NUL), then validates
//! `manifest.json` (at most [`MAX_MANIFEST_FILE_BYTES`], no key repeated within an object) with
//! bathys-proto and checks every package path it names (§3.2).
//!
//! [`Archive::read`] is the archive-level half (no manifest), used by `tools/review` differential
//! tests and by [`Package::open`].
//!
//! [`write::pack`] / [`write::pack_dir`] write the canonical form `bathys-plugin pack` produces:
//! sorted entries, explicit directories, POSIX ustar headers with mtime 0, uid/gid 0, modes
//! 0644/0755, one deterministic gzip member.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bathys_proto::manifest::{Manifest, ManifestError};
use sha2::{Digest, Sha256};

#[cfg(unix)]
pub mod extract;
pub mod gzip;
pub mod tar;
pub mod write;

/// At most 2,000 entries (files and directories, the archive's root entry included).
pub const MAX_ENTRIES: usize = 2000;
/// At most 50 MiB uncompressed (the decompressed tar stream).
pub const MAX_UNCOMPRESSED_BYTES: usize = 50 * 1024 * 1024;
/// `assets/` holds at most 20 MiB in total.
pub const MAX_ASSETS_BYTES: u64 = 20 * 1024 * 1024;
/// A `.bpk` file larger than this is refused before decompression (a gzip member is never much
/// larger than its content).
pub const MAX_COMPRESSED_BYTES: usize = MAX_UNCOMPRESSED_BYTES + 1024 * 1024;
/// Longest entry path, in bytes (the §3.2 package-path limit, applied to every entry).
pub const MAX_PATH_BYTES: usize = 256;
/// Largest `manifest.json` file accepted for parsing. §3.2 bounds the manifest at 256 KiB as
/// compact JSON, which the validator checks after parsing; this bounds the parse itself (a
/// `serde_json::Value` takes up to 16 times its text: 40 MiB of `[0,0,…]` is ~640 MiB) while
/// leaving room for pretty-printed whitespace.
pub const MAX_MANIFEST_FILE_BYTES: usize = 1024 * 1024;

/// Why a package was refused. Every variant is a refusal: nothing is extracted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackageError {
    /// Not a single well-formed gzip member.
    #[error("not a valid .bpk (gzip): {0}")]
    Gzip(String),
    /// Malformed tar data.
    #[error("not a valid .bpk (tar, offset {offset}): {reason}")]
    Tar {
        /// Offset in the decompressed archive.
        offset: usize,
        /// What is wrong.
        reason: String,
    },
    /// A construct tar or gzip implementations read differently, so the review may not see what
    /// would be installed.
    #[error("ambiguous archive: {0}; rebuild the package with bathys-plugin pack")]
    Ambiguous(String),
    /// Decompressed size over the limit.
    #[error("package is larger than {limit} bytes uncompressed")]
    TooLarge {
        /// The limit.
        limit: u64,
    },
    /// More entries than allowed.
    #[error("package has more than {limit} entries")]
    TooManyEntries {
        /// The limit.
        limit: usize,
    },
    /// A symlink, hardlink, device, fifo or other non-regular entry.
    #[error("package entry `{path}` is a {kind}; only regular files and directories are allowed")]
    SpecialEntry {
        /// Entry path (raw).
        path: String,
        /// What it is.
        kind: String,
    },
    /// An entry name that breaks the §3.1 name rules.
    #[error("package entry name `{path}` is not allowed: {reason}")]
    BadPath {
        /// The raw name (escaped for display).
        path: String,
        /// Why.
        reason: &'static str,
    },
    /// The same path twice (or a file and a directory at one path).
    #[error("package contains `{path}` more than once{detail}")]
    Duplicate {
        /// The path.
        path: String,
        /// Extra detail (case-insensitive clash, file vs directory).
        detail: String,
    },
    /// `assets/` over 20 MiB.
    #[error("assets/ holds {bytes} bytes (limit {limit})")]
    AssetsTooLarge {
        /// Total asset bytes.
        bytes: u64,
        /// The limit.
        limit: u64,
    },
    /// A required file is missing.
    #[error("package has no `{0}`")]
    Missing(String),
    /// `main` is not UTF-8 text, or holds a NUL byte.
    #[error("`{0}` is not UTF-8 text without NUL bytes")]
    NotText(String),
    /// `manifest.json` is invalid.
    #[error("manifest.json is invalid: {0}")]
    Manifest(ManifestError),
    /// `manifest.json` has an object with the same key twice. Parsers keep the last value (serde,
    /// `JSON.parse`) or the first, and a person or the LLM reading the text may see either.
    #[error("manifest.json is ambiguous: {0}")]
    ManifestDuplicateKey(String),
    /// `manifest.json` is too large to be parsed at all.
    #[error("manifest.json is {bytes} bytes; at most {limit} are read")]
    ManifestTooLarge {
        /// Its size.
        bytes: usize,
        /// [`MAX_MANIFEST_FILE_BYTES`].
        limit: usize,
    },
    /// I/O while reading a directory to pack or extracting.
    #[error("{0}")]
    Io(String),
}

impl PackageError {
    /// A stable short code for logs and API errors.
    pub fn code(&self) -> &'static str {
        match self {
            PackageError::Gzip(_) => "gzip",
            PackageError::Tar { .. } => "tar",
            PackageError::Ambiguous(_) => "ambiguous-archive",
            PackageError::TooLarge { .. } => "too-large",
            PackageError::TooManyEntries { .. } => "too-many-entries",
            PackageError::SpecialEntry { .. } => "special-entry",
            PackageError::BadPath { .. } => "bad-path",
            PackageError::Duplicate { .. } => "duplicate-entry",
            PackageError::AssetsTooLarge { .. } => "assets-too-large",
            PackageError::Missing(_) => "missing-file",
            PackageError::NotText(_) => "not-text",
            PackageError::Manifest(_) => "manifest",
            PackageError::ManifestTooLarge { .. } => "manifest-too-large",
            PackageError::ManifestDuplicateKey(_) => "manifest-duplicate-key",
            PackageError::Io(_) => "io",
        }
    }
}

fn bad_path(raw: &str, reason: &'static str) -> PackageError {
    PackageError::BadPath {
        path: raw.escape_default().to_string(),
        reason,
    }
}

/// §3.1 name rules: `[A-Za-z0-9._/-]`, no absolute path, no empty, `.` or `..` segment, at most
/// [`MAX_PATH_BYTES`]. One leading `./` is accepted (both forms are, §3.1); a directory may end in
/// one `/`. Returns `None` for the archive's root entry (`.` or `./` as a directory).
pub fn normalize_entry_name(raw: &str, is_dir: bool) -> Result<Option<String>, PackageError> {
    if raw == "." || raw == "./" {
        return if is_dir {
            Ok(None)
        } else {
            Err(bad_path(raw, "the archive root is not a regular file"))
        };
    }
    if raw.starts_with('/') {
        return Err(bad_path(raw, "absolute path"));
    }
    let mut p = raw.strip_prefix("./").unwrap_or(raw);
    if let Some(stripped) = p.strip_suffix('/') {
        if !is_dir {
            return Err(PackageError::Ambiguous(format!(
                "regular file `{}` has a name ending in '/' (old readers treat it as a directory)",
                raw.escape_default()
            )));
        }
        p = stripped;
    }
    if p.is_empty() {
        return Err(bad_path(raw, "empty name"));
    }
    if !p
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
    {
        return Err(bad_path(raw, "characters outside [A-Za-z0-9._/-]"));
    }
    if p.split('/').any(|s| s.is_empty() || s == "." || s == "..") {
        return Err(bad_path(raw, "empty, `.` or `..` path segment"));
    }
    if p.len() > MAX_PATH_BYTES {
        return Err(bad_path(raw, "longer than 256 bytes"));
    }
    Ok(Some(p.to_owned()))
}

/// The archive-level content of a `.bpk`: its files and directories after every §3.1 rule, before
/// the manifest is looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    /// Normalized path → content.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Every directory, explicit or implied by a file path (normalized, no trailing `/`).
    pub dirs: BTreeSet<String>,
    /// Number of tar entries (the root entry included), as counted for [`MAX_ENTRIES`].
    pub entries: usize,
    /// Decompressed tar size.
    pub uncompressed_bytes: usize,
}

impl Archive {
    /// Read and check a `.bpk` (gzip + tar + §3.1 extraction rules).
    pub fn read(bpk: &[u8]) -> Result<Archive, PackageError> {
        if bpk.len() > MAX_COMPRESSED_BYTES {
            return Err(PackageError::TooLarge {
                limit: MAX_UNCOMPRESSED_BYTES as u64,
            });
        }
        let tar_bytes = gzip::gunzip_single_member(bpk, MAX_UNCOMPRESSED_BYTES)?;
        Archive::read_tar(&tar_bytes)
    }

    /// [`Archive::read`] for an already decompressed tar.
    pub fn read_tar(tar_bytes: &[u8]) -> Result<Archive, PackageError> {
        if tar_bytes.len() > MAX_UNCOMPRESSED_BYTES {
            return Err(PackageError::TooLarge {
                limit: MAX_UNCOMPRESSED_BYTES as u64,
            });
        }
        let raw = tar::read_entries(tar_bytes, MAX_ENTRIES)?;
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut dirs: BTreeSet<String> = BTreeSet::new();
        // Lowercased path → (exact path, is_dir, explicit). Catches exact and case-insensitive
        // duplicates and file/directory clashes (case-insensitive file systems would merge them).
        let mut seen: HashMap<String, (String, bool, bool)> = HashMap::new();
        let mut note = |path: &str, is_dir: bool, explicit: bool| -> Result<(), PackageError> {
            let key = path.to_ascii_lowercase();
            match seen.get(&key) {
                None => {
                    seen.insert(key, (path.to_owned(), is_dir, explicit));
                    Ok(())
                }
                Some((exact, was_dir, was_explicit)) => {
                    let detail = if exact != path {
                        format!(
                            " (as `{exact}`; paths may differ only in case on some file systems)"
                        )
                    } else if *was_dir != is_dir {
                        " (as a file and as a directory)".to_owned()
                    } else {
                        String::new()
                    };
                    // A directory implied by an earlier file path and then listed explicitly once
                    // (or implied again) is the same directory, not a duplicate.
                    let same_dir =
                        is_dir && *was_dir && exact == path && !(explicit && *was_explicit);
                    if same_dir {
                        if explicit {
                            seen.insert(key, (path.to_owned(), true, true));
                        }
                        Ok(())
                    } else {
                        Err(PackageError::Duplicate {
                            path: path.to_owned(),
                            detail,
                        })
                    }
                }
            }
        };
        for e in &raw {
            let is_dir = e.kind == tar::EntryKind::Dir;
            let Some(path) = normalize_entry_name(&e.name, is_dir)? else {
                continue;
            };
            // Parents are directories (implied).
            let mut cut = 0;
            while let Some(i) = path[cut..].find('/') {
                let parent = &path[..cut + i];
                note(parent, true, false)?;
                dirs.insert(parent.to_owned());
                cut += i + 1;
            }
            note(&path, is_dir, true)?;
            if is_dir {
                dirs.insert(path);
            } else {
                files.insert(path, tar_bytes[e.data.clone()].to_vec());
            }
        }
        let assets: u64 = files
            .iter()
            .filter(|(p, _)| p.starts_with("assets/"))
            .map(|(_, d)| d.len() as u64)
            .sum();
        if assets > MAX_ASSETS_BYTES {
            return Err(PackageError::AssetsTooLarge {
                bytes: assets,
                limit: MAX_ASSETS_BYTES,
            });
        }
        Ok(Archive {
            files,
            dirs,
            entries: raw.len(),
            uncompressed_bytes: tar_bytes.len(),
        })
    }

    /// Digest of the files: sha256 over the sorted `path NUL sha256hex(content) LF` lines, the
    /// same `contentSha256` tools/review records for a package (a directory and its `.bpk` agree).
    pub fn content_digest(&self) -> String {
        content_digest(self.files.iter().map(|(p, d)| (p.as_str(), d.as_slice())))
    }
}

/// tools/review's `contentDigest`: sha256 over `"{path}\0{sha256hex(content)}\n"` for every file,
/// sorted by path.
pub fn content_digest<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> String {
    let mut v: Vec<(&str, &[u8])> = files.into_iter().collect();
    v.sort_by(|a, b| a.0.cmp(b.0));
    let mut h = Sha256::new();
    for (p, d) in v {
        h.update(p.as_bytes());
        h.update([0u8]);
        h.update(hex::encode(Sha256::digest(d)).as_bytes());
        h.update(b"\n");
    }
    hex::encode(h.finalize())
}

/// A checked package: archive rules, a valid manifest and every path it names present.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    archive: Archive,
    manifest: Manifest,
    sha256: String,
}

/// Walks a JSON document and fails on the first object that repeats a key (serde_json's own
/// parser keeps the last value silently).
struct NoDuplicateKeys;

impl<'de> serde::Deserialize<'de> for NoDuplicateKeys {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(NoDuplicateKeysVisitor)
    }
}

struct NoDuplicateKeysVisitor;

impl<'de> serde::de::Visitor<'de> for NoDuplicateKeysVisitor {
    type Value = NoDuplicateKeys;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E>(self, _: bool) -> Result<NoDuplicateKeys, E> {
        Ok(NoDuplicateKeys)
    }
    fn visit_i64<E>(self, _: i64) -> Result<NoDuplicateKeys, E> {
        Ok(NoDuplicateKeys)
    }
    fn visit_u64<E>(self, _: u64) -> Result<NoDuplicateKeys, E> {
        Ok(NoDuplicateKeys)
    }
    fn visit_f64<E>(self, _: f64) -> Result<NoDuplicateKeys, E> {
        Ok(NoDuplicateKeys)
    }
    fn visit_str<E>(self, _: &str) -> Result<NoDuplicateKeys, E> {
        Ok(NoDuplicateKeys)
    }
    fn visit_unit<E>(self) -> Result<NoDuplicateKeys, E> {
        Ok(NoDuplicateKeys)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut a: A,
    ) -> Result<NoDuplicateKeys, A::Error> {
        while a.next_element::<NoDuplicateKeys>()?.is_some() {}
        Ok(NoDuplicateKeys)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut a: A,
    ) -> Result<NoDuplicateKeys, A::Error> {
        let mut seen = std::collections::HashSet::new();
        while let Some(k) = a.next_key::<String>()? {
            a.next_value::<NoDuplicateKeys>()?;
            if !seen.insert(k.clone()) {
                return Err(serde::de::Error::custom(format!(
                    "the key `{}` appears twice in one object",
                    k.escape_default()
                )));
            }
        }
        Ok(NoDuplicateKeys)
    }
}

fn is_text(d: &[u8]) -> bool {
    !d.contains(&0) && std::str::from_utf8(d).is_ok()
}

impl Package {
    /// Read and check a `.bpk` (everything in the module docs).
    pub fn open(bpk: &[u8]) -> Result<Package, PackageError> {
        let archive = Archive::read(bpk)?;
        let sha256 = hex::encode(Sha256::digest(bpk));
        Package::from_archive(archive, sha256)
    }

    /// Check an archive's manifest and package paths. `sha256` is the `.bpk`'s digest.
    pub fn from_archive(archive: Archive, sha256: String) -> Result<Package, PackageError> {
        let raw = archive
            .files
            .get("manifest.json")
            .ok_or_else(|| PackageError::Missing("manifest.json".into()))?;
        if raw.len() > MAX_MANIFEST_FILE_BYTES {
            return Err(PackageError::ManifestTooLarge {
                bytes: raw.len(),
                limit: MAX_MANIFEST_FILE_BYTES,
            });
        }
        let text =
            std::str::from_utf8(raw).map_err(|_| PackageError::NotText("manifest.json".into()))?;
        // Syntax errors are left to the validator (its message is better); only a repeated key
        // stops here.
        if let Err(e) = serde_json::from_str::<NoDuplicateKeys>(text) {
            if e.is_data() {
                return Err(PackageError::ManifestDuplicateKey(e.to_string()));
            }
        }
        let manifest = Manifest::parse(text).map_err(PackageError::Manifest)?;
        manifest
            .check_package_paths(|p| archive.files.contains_key(p))
            .map_err(PackageError::Manifest)?;
        let main = archive
            .files
            .get(&manifest.main)
            .ok_or_else(|| PackageError::Missing(manifest.main.clone()))?;
        if !is_text(main) {
            return Err(PackageError::NotText(manifest.main.clone()));
        }
        Ok(Package {
            archive,
            manifest,
            sha256,
        })
    }

    /// The validated manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The archive content.
    pub fn archive(&self) -> &Archive {
        &self.archive
    }

    /// Files (normalized path → content).
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.archive.files
    }

    /// One file's content.
    pub fn file(&self, path: &str) -> Option<&[u8]> {
        self.archive.files.get(path).map(Vec::as_slice)
    }

    /// Lowercase hex SHA-256 of the `.bpk` bytes (shown in the local-install consent prompt, §4).
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// [`Archive::content_digest`].
    pub fn content_digest(&self) -> String {
        self.archive.content_digest()
    }

    /// README.md and LICENSE are required for the catalog (§3.1), not for local installs.
    pub fn check_catalog_files(&self) -> Result<(), PackageError> {
        for f in ["README.md", "LICENSE"] {
            if !self.archive.files.contains_key(f) {
                return Err(PackageError::Missing(f.into()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
