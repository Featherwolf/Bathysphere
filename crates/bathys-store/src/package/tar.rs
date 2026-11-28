// SPDX-License-Identifier: GPL-2.0-or-later
//! Strict tar reader for `.bpk` packages.
//!
//! Only constructs every common reader (GNU tar, libarchive/bsdtar, Python's `tarfile`, the Rust
//! `tar` crate and `tools/review`'s reader) reads the same way are accepted. Everything else is an
//! error, so that the review pipeline and the store always see the same files:
//!
//! * POSIX ustar headers (`ustar\0` + `00`) or GNU headers (`ustar  \0`), not both in one archive,
//!   and not v7 headers without a magic. Checksums are the unsigned sum; numbers are octal ASCII
//!   (no base-256).
//! * In GNU headers the ustar prefix area (offset 345–499, where GNU keeps atime, ctime and sparse
//!   data) must be all zero: Python reads it as a name prefix, GNU tar and tar-rs do not.
//! * POSIX `x` headers apply to the next entry only, once, with well-formed records, no repeated
//!   key and only keys whose meaning every reader shares. A `size` record must equal the header's
//!   size field (readers disagree on which one wins), and a `path` record must equal the header
//!   name, or be longer than 100 bytes with the header holding its first 100 (the truncation GNU
//!   tar and Python write, no prefix). No `g` (global) headers at all.
//! * GNU `L` long names only in GNU archives, exactly `name + NUL`, followed directly by the entry,
//!   whose header name is the first 100 bytes of the long name. No `K` (long link names).
//! * Regular files (`0`, `\0`) and directories (`5`) only. Directories have no data.
//! * Name, prefix and link name fields hold nothing after their terminating NUL; link names are
//!   empty.
//! * The archive ends with an end-of-archive block, the stream is a whole number of blocks, and
//!   every byte after the first zero block is zero (readers that skip zero blocks would see more).
//!
//! The reader works on the decompressed bytes in memory and never touches the file system.

use super::PackageError;

/// Tar block size.
pub const BLOCK: usize = 512;
/// Longest accepted `x` header data (records for one entry: path, times, xattrs).
pub const MAX_PAX_BYTES: usize = 64 * 1024;
/// Longest accepted GNU long name (a 256-byte path plus NUL; §3.2 package paths are ≤ 256).
pub const MAX_LONG_NAME_BYTES: usize = 257;

/// What a tar entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Regular file (`0` or NUL typeflag).
    File,
    /// Directory (`5`).
    Dir,
}

/// One accepted entry: its raw name (after pax / GNU long-name handling, before §3.1
/// normalization) and where its data lies in the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEntry {
    /// Raw member name.
    pub name: String,
    /// File or directory.
    pub kind: EntryKind,
    /// Offset of the entry's (first) header block.
    pub header_offset: usize,
    /// Data range in the archive.
    pub data: std::ops::Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Posix,
    Gnu,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Format::Posix => "POSIX ustar",
            Format::Gnu => "GNU",
        }
    }
}

/// Extended data waiting for the entry it applies to.
#[derive(Debug)]
enum Pending {
    None,
    Pax {
        at: usize,
        path: Option<String>,
        size: Option<u64>,
    },
    LongName {
        at: usize,
        name: String,
    },
}

fn bad(offset: usize, reason: impl Into<String>) -> PackageError {
    PackageError::Tar {
        offset,
        reason: reason.into(),
    }
}

fn ambiguous(offset: usize, reason: impl std::fmt::Display) -> PackageError {
    PackageError::Ambiguous(format!("tar entry at offset {offset}: {reason}"))
}

/// A NUL-terminated field: the bytes before the first NUL. Bytes after it must be NUL too (no
/// hidden text that a reader using the full field would see).
fn cstr_field(field: &[u8], offset: usize, what: &str) -> Result<String, PackageError> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    if field[end..].iter().any(|&b| b != 0) {
        return Err(ambiguous(
            offset,
            format!("{what} field has bytes after its terminating NUL"),
        ));
    }
    String::from_utf8(field[..end].to_vec())
        .map_err(|_| bad(offset, format!("{what} is not UTF-8")))
}

/// An octal number field: optional leading spaces, at least one octal digit, then only NUL or
/// space. Base-256 (high bit set) is refused: nothing in a 50 MiB package needs it.
fn octal_field(field: &[u8], offset: usize, what: &str) -> Result<u64, PackageError> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        return Err(bad(offset, format!("{what} uses base-256 encoding")));
    }
    let mut i = 0;
    while i < field.len() && field[i] == b' ' {
        i += 1;
    }
    let start = i;
    let mut v: u64 = 0;
    while i < field.len() && (b'0'..=b'7').contains(&field[i]) {
        v = v
            .checked_mul(8)
            .and_then(|v| v.checked_add(u64::from(field[i] - b'0')))
            .ok_or_else(|| bad(offset, format!("{what} overflows")))?;
        i += 1;
    }
    if i == start {
        return Err(bad(offset, format!("{what} is not an octal number")));
    }
    if field[i..].iter().any(|&b| b != 0 && b != b' ') {
        return Err(bad(offset, format!("{what} is not an octal number")));
    }
    Ok(v)
}

fn checksum_ok(header: &[u8], offset: usize) -> Result<(), PackageError> {
    let stored = octal_field(&header[148..156], offset, "checksum")?;
    let computed: u64 = header
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                u64::from(b' ')
            } else {
                u64::from(b)
            }
        })
        .sum();
    if stored != computed {
        return Err(bad(offset, "header checksum mismatch"));
    }
    Ok(())
}

fn padded(size: usize) -> usize {
    size.div_ceil(BLOCK) * BLOCK
}

/// Pax keys whose value no reader uses for the file's name, type, size or content (times,
/// owners, extended attributes). They are accepted and ignored.
fn ignorable_pax_key(key: &str) -> bool {
    matches!(
        key,
        "mtime"
            | "atime"
            | "ctime"
            | "uid"
            | "gid"
            | "uname"
            | "gname"
            | "comment"
            | "SCHILY.fflags"
            | "SCHILY.dev"
            | "SCHILY.ino"
            | "SCHILY.nlink"
            | "LIBARCHIVE.creationtime"
            | "RHT.security.selinux"
    ) || key.starts_with("SCHILY.xattr.")
        || key.starts_with("LIBARCHIVE.xattr.")
}

/// Parse the records of one `x` header. Strict: `"<len> <key>=<value>\n"` records that exactly
/// cover the data, decimal lengths without leading zeros, each key at most once.
fn parse_pax(data: &[u8], offset: usize) -> Result<(Option<String>, Option<u64>), PackageError> {
    let mut path = None;
    let mut size = None;
    // A set, not a list: one 64 KiB header holds thousands of distinct `SCHILY.xattr.*` keys,
    // and a quadratic check over ~780 such headers is a CPU bomb.
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut pos = 0;
    while pos < data.len() {
        let rest = &data[pos..];
        let sp = rest
            .iter()
            .take(21)
            .position(|&b| b == b' ')
            .ok_or_else(|| bad(offset, "malformed pax record length"))?;
        let digits = &rest[..sp];
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) || (digits[0] == b'0') {
            return Err(bad(offset, "malformed pax record length"));
        }
        let len: usize = std::str::from_utf8(digits)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| bad(offset, "malformed pax record length"))?;
        if len <= sp + 1 || len > rest.len() || rest[len - 1] != b'\n' {
            return Err(bad(offset, "pax record length does not match its contents"));
        }
        let kv = &rest[sp + 1..len - 1];
        let eq = kv
            .iter()
            .position(|&b| b == b'=')
            .ok_or_else(|| bad(offset, "pax record without '='"))?;
        let key =
            std::str::from_utf8(&kv[..eq]).map_err(|_| bad(offset, "pax key is not UTF-8"))?;
        let value = &kv[eq + 1..];
        if key.is_empty() {
            return Err(bad(offset, "empty pax key"));
        }
        if !seen.insert(key) {
            return Err(ambiguous(
                offset,
                format!("pax key `{key}` appears twice (readers keep the first or the last)"),
            ));
        }
        match key {
            "path" => {
                let v =
                    std::str::from_utf8(value).map_err(|_| bad(offset, "pax path is not UTF-8"))?;
                if v.is_empty() {
                    return Err(ambiguous(
                        offset,
                        "empty pax path (some readers treat it as \"unset\")",
                    ));
                }
                path = Some(v.to_owned());
            }
            "size" => {
                if value.is_empty() || !value.iter().all(u8::is_ascii_digit) || value.len() > 20 {
                    return Err(bad(offset, "malformed pax size"));
                }
                let v: u64 = std::str::from_utf8(value)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| bad(offset, "malformed pax size"))?;
                size = Some(v);
            }
            "linkpath" => {
                return Err(PackageError::SpecialEntry {
                    path: path.clone().unwrap_or_default(),
                    kind: "link (pax linkpath)".into(),
                })
            }
            k if k.starts_with("GNU.sparse.") => {
                return Err(ambiguous(
                    offset,
                    "GNU sparse file (readers that do not expand sparse maps see other content)",
                ))
            }
            "hdrcharset" | "charset" => {
                return Err(ambiguous(
                    offset,
                    format!("pax `{key}` changes how names are decoded"),
                ))
            }
            k if ignorable_pax_key(k) => {}
            other => {
                return Err(ambiguous(
                    offset,
                    format!("unsupported pax key `{}`", other.escape_default()),
                ))
            }
        }
        pos += len;
    }
    Ok((path, size))
}

/// May an entry with header name `header_name` (prefix and name joined; `prefix` alone is the
/// ustar prefix field) carry pax `path` `p`? Either the header already says the same name (a
/// redundant record), or the name does not fit the 100-byte name field and the header holds its
/// first 100 bytes with no prefix, which is what GNU tar and Python's tarfile write. Anything else
/// (e.g. header `assets/e`, pax `assets/extra.js`) names one file for pax-aware readers and
/// another for readers that ignore pax.
fn pax_path_matches_header(p: &str, header_name: &str, prefix: &str) -> bool {
    if p == header_name {
        return true;
    }
    p.len() > 100 && prefix.is_empty() && p.is_char_boundary(100) && header_name == &p[..100]
}

/// Parse an uncompressed tar archive. `max_entries` bounds the number of file and directory
/// entries (metadata headers do not count).
pub fn read_entries(tar: &[u8], max_entries: usize) -> Result<Vec<RawEntry>, PackageError> {
    if !tar.len().is_multiple_of(BLOCK) {
        return Err(bad(
            tar.len() - tar.len() % BLOCK,
            "archive is not a whole number of 512-byte blocks",
        ));
    }
    let mut entries = Vec::new();
    let mut off = 0usize;
    let mut format: Option<Format> = None;
    let mut pending = Pending::None;
    loop {
        if off >= tar.len() {
            return Err(bad(off, "no end-of-archive block (truncated archive)"));
        }
        let header = &tar[off..off + BLOCK];
        if header.iter().all(|&b| b == 0) {
            if !matches!(pending, Pending::None) {
                return Err(ambiguous(
                    off,
                    "extended header is not followed by an entry",
                ));
            }
            if tar[off..].iter().any(|&b| b != 0) {
                return Err(PackageError::Ambiguous(format!(
                    "data after the end-of-archive block at offset {off}; readers that skip zero blocks see more entries"
                )));
            }
            return Ok(entries);
        }
        checksum_ok(header, off)?;

        let magic = &header[257..263];
        let version = &header[263..265];
        let this = if magic == b"ustar\0" && version == b"00" {
            Format::Posix
        } else if magic == b"ustar " && version == b" \0" {
            Format::Gnu
        } else if magic.starts_with(b"ustar") {
            return Err(bad(off, "unknown ustar magic/version"));
        } else {
            return Err(bad(
                off,
                "not a ustar header (pre-POSIX v7 headers are not accepted)",
            ));
        };
        match format {
            None => format = Some(this),
            Some(f) if f != this => {
                return Err(ambiguous(
                    off,
                    format!("{} header in a {} archive", this.name(), f.name()),
                ));
            }
            Some(_) => {}
        }

        let typeflag = header[156];
        let size = octal_field(&header[124..136], off, "size")?;
        let size_usize = usize::try_from(size).map_err(|_| bad(off, "size overflows"))?;
        let data_start = off + BLOCK;
        let data_end = data_start
            .checked_add(size_usize)
            .ok_or_else(|| bad(off, "size overflows"))?;
        if data_end > tar.len() {
            return Err(bad(
                off,
                format!("truncated archive: entry needs {size} bytes of data"),
            ));
        }
        let next = data_start + padded(size_usize);
        if next > tar.len() {
            return Err(bad(
                off,
                "truncated archive: missing padding after the entry's data",
            ));
        }
        let data = &tar[data_start..data_end];

        match typeflag {
            b'x' => {
                if this != Format::Posix {
                    return Err(ambiguous(off, "pax header in a GNU archive"));
                }
                if !matches!(pending, Pending::None) {
                    return Err(ambiguous(off, "two extended headers for one entry (readers merge or drop them differently)"));
                }
                if size_usize > MAX_PAX_BYTES {
                    return Err(bad(
                        off,
                        format!("pax header larger than {MAX_PAX_BYTES} bytes"),
                    ));
                }
                let (path, psize) = parse_pax(data, off)?;
                pending = Pending::Pax {
                    at: off,
                    path,
                    size: psize,
                };
                off = next;
                continue;
            }
            b'g' => {
                return Err(ambiguous(
                    off,
                    "global pax header (readers disagree whether it applies to later entries)",
                ));
            }
            b'L' => {
                if this != Format::Gnu {
                    return Err(ambiguous(off, "GNU long name in a POSIX archive"));
                }
                if !matches!(pending, Pending::None) {
                    return Err(ambiguous(off, "two extended headers for one entry"));
                }
                if cstr_field(&header[0..100], off, "name")? != "././@LongLink" {
                    return Err(ambiguous(
                        off,
                        "GNU long-name header not named ././@LongLink",
                    ));
                }
                if size_usize == 0 || size_usize > MAX_LONG_NAME_BYTES {
                    return Err(bad(off, "GNU long name is empty or longer than 256 bytes"));
                }
                if data[size_usize - 1] != 0 || data[..size_usize - 1].contains(&0) {
                    return Err(ambiguous(
                        off,
                        "GNU long name is not exactly one NUL-terminated name",
                    ));
                }
                let name = String::from_utf8(data[..size_usize - 1].to_vec())
                    .map_err(|_| bad(off, "GNU long name is not UTF-8"))?;
                if name.is_empty() {
                    return Err(bad(off, "empty GNU long name"));
                }
                pending = Pending::LongName { at: off, name };
                off = next;
                continue;
            }
            b'K' => {
                return Err(PackageError::SpecialEntry {
                    path: String::new(),
                    kind: "GNU long link name".into(),
                });
            }
            _ => {}
        }

        let kind = match typeflag {
            b'0' | 0 => EntryKind::File,
            b'5' => EntryKind::Dir,
            other => {
                let header_name = cstr_field(&header[0..100], off, "name").unwrap_or_default();
                let path = match &pending {
                    Pending::Pax { path: Some(p), .. } => p.clone(),
                    Pending::LongName { name, .. } => name.clone(),
                    _ => header_name,
                };
                let kind = match other {
                    b'1' => "hardlink".to_owned(),
                    b'2' => "symlink".to_owned(),
                    b'3' => "character device".to_owned(),
                    b'4' => "block device".to_owned(),
                    b'6' => "fifo".to_owned(),
                    b'7' => "contiguous file".to_owned(),
                    t if t.is_ascii_graphic() => format!("tar type '{}'", t as char),
                    t => format!("tar type {t:#04x}"),
                };
                return Err(PackageError::SpecialEntry { path, kind });
            }
        };

        let name_field = cstr_field(&header[0..100], off, "name")?;
        let prefix_area = &header[345..500];
        let prefix = match this {
            Format::Posix => cstr_field(prefix_area, off, "prefix")?,
            Format::Gnu => {
                if prefix_area.iter().any(|&b| b != 0) {
                    return Err(ambiguous(off, "GNU header with data in the ustar prefix area (readers disagree on its name)"));
                }
                String::new()
            }
        };
        if !prefix.is_empty() && name_field.is_empty() {
            return Err(ambiguous(off, "ustar prefix without a name"));
        }
        let header_name = if prefix.is_empty() {
            name_field
        } else {
            format!("{prefix}/{name_field}")
        };
        if header[157..257].iter().any(|&b| b != 0) {
            return Err(ambiguous(
                off,
                "link name set on a regular file or directory",
            ));
        }
        let _mode = octal_field(&header[100..108], off, "mode")?;

        let (name, pax_size) = match std::mem::replace(&mut pending, Pending::None) {
            Pending::None => (header_name, None),
            Pending::Pax {
                at,
                path,
                size: psize,
            } => {
                let name = match path {
                    Some(p) => {
                        if !pax_path_matches_header(&p, &header_name, &prefix) {
                            return Err(ambiguous(at, "pax path is neither the header name nor a name over 100 bytes whose first 100 bytes the header holds (readers that ignore pax see another file)"));
                        }
                        p
                    }
                    None => header_name,
                };
                (name, psize)
            }
            Pending::LongName { at, name } => {
                let cut = name.len().min(100);
                if !name.is_char_boundary(cut) || header_name != name[..cut] {
                    return Err(ambiguous(
                        at,
                        "header name is not the first 100 bytes of the GNU long name",
                    ));
                }
                (name, None)
            }
        };
        if let Some(ps) = pax_size {
            if ps != size {
                return Err(ambiguous(off, format!("pax size {ps} differs from the header size {size}; tar readers disagree on where its data ends")));
            }
        }
        if kind == EntryKind::Dir && size != 0 {
            return Err(ambiguous(off, "directory entry with data"));
        }
        if entries.len() >= max_entries {
            return Err(PackageError::TooManyEntries { limit: max_entries });
        }
        entries.push(RawEntry {
            name,
            kind,
            header_offset: off,
            data: data_start..data_end,
        });
        off = next;
    }
}

// ---------------------------------------------------------------------------------------------
// Header writing (used by the deterministic writer and by tests that build tricky archives)
// ---------------------------------------------------------------------------------------------

/// Fields of one header block written by [`header_block`].
#[derive(Debug, Clone)]
pub struct HeaderSpec<'a> {
    /// Name field (≤ 100 bytes).
    pub name: &'a [u8],
    /// POSIX prefix field (≤ 155 bytes; POSIX only).
    pub prefix: &'a [u8],
    /// Typeflag byte.
    pub typeflag: u8,
    /// Size field.
    pub size: u64,
    /// Mode field.
    pub mode: u32,
    /// Modification time.
    pub mtime: u64,
    /// GNU (`ustar  \0`) instead of POSIX (`ustar\0` `00`).
    pub gnu: bool,
}

fn write_octal(field: &mut [u8], value: u64) {
    let width = field.len() - 1;
    let s = format!("{value:0width$o}");
    let s = &s[s.len() - width..];
    field[..width].copy_from_slice(s.as_bytes());
    field[width] = 0;
}

/// Compute and store the checksum of a header block (after other fields are final).
pub fn fix_checksum(h: &mut [u8]) {
    h[148..156].fill(b' ');
    let sum: u64 = h[..BLOCK].iter().map(|&b| u64::from(b)).sum();
    let s = format!("{sum:06o}");
    h[148..154].copy_from_slice(s.as_bytes());
    h[154] = 0;
    h[155] = b' ';
}

/// One 512-byte header block (uid/gid 0, empty user and group names, checksum set).
pub fn header_block(spec: &HeaderSpec<'_>) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    h[..spec.name.len().min(100)].copy_from_slice(&spec.name[..spec.name.len().min(100)]);
    write_octal(&mut h[100..108], u64::from(spec.mode));
    write_octal(&mut h[108..116], 0);
    write_octal(&mut h[116..124], 0);
    write_octal(&mut h[124..136], spec.size);
    write_octal(&mut h[136..148], spec.mtime);
    h[156] = spec.typeflag;
    if spec.gnu {
        h[257..263].copy_from_slice(b"ustar ");
        h[263..265].copy_from_slice(b" \0");
    } else {
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        write_octal(&mut h[329..337], 0);
        write_octal(&mut h[337..345], 0);
        let n = spec.prefix.len().min(155);
        h[345..345 + n].copy_from_slice(&spec.prefix[..n]);
    }
    fix_checksum(&mut h);
    h
}

/// One pax record `"<len> <key>=<value>\n"`.
pub fn pax_record(key: &str, value: &str) -> String {
    let body = key.len() + value.len() + 3;
    let mut len = body + body.to_string().len();
    if len.to_string().len() != body.to_string().len() {
        len = body + len.to_string().len();
    }
    format!("{len} {key}={value}\n")
}

/// Append `data` and its zero padding.
pub fn push_data(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(data);
    out.resize(out.len() + padded(data.len()) - data.len(), 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(out: &mut Vec<u8>, name: &str, data: &[u8]) {
        out.extend_from_slice(&header_block(&HeaderSpec {
            name: name.as_bytes(),
            prefix: b"",
            typeflag: b'0',
            size: data.len() as u64,
            mode: 0o644,
            mtime: 0,
            gnu: false,
        }));
        push_data(out, data);
    }

    fn end(out: &mut Vec<u8>) {
        out.extend_from_slice(&[0u8; 1024]);
    }

    #[test]
    fn reads_simple_archive() {
        let mut t = Vec::new();
        file(&mut t, "a.txt", b"hello");
        file(&mut t, "b/c.txt", b"");
        end(&mut t);
        let e = read_entries(&t, 10).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].name, "a.txt");
        assert_eq!(&t[e[0].data.clone()], b"hello");
        assert_eq!(e[1].data.len(), 0);
    }

    #[test]
    fn pax_record_lengths() {
        for (k, v) in [
            ("path", "x"),
            ("path", &"a".repeat(95)),
            ("path", &"b".repeat(996)),
            ("size", "12345"),
        ] {
            let r = pax_record(k, v);
            let (n, _) = r.split_once(' ').unwrap();
            assert_eq!(n.parse::<usize>().unwrap(), r.len(), "{r}");
        }
    }

    #[test]
    fn octal_rules() {
        assert_eq!(octal_field(b"0000644\0", 0, "m").unwrap(), 0o644);
        assert_eq!(octal_field(b"  644 \0\0", 0, "m").unwrap(), 0o644);
        assert!(octal_field(b"\0\0\0\0\0\0\0\0", 0, "m").is_err());
        assert!(octal_field(b"0000648\0", 0, "m").is_err());
        assert!(octal_field(b"00006 4\0", 0, "m").is_err());
        assert!(octal_field(&[0x80, 0, 0, 0, 0, 0, 0, 1], 0, "m").is_err());
    }

    #[test]
    fn refuses_missing_end_and_partial_blocks() {
        let mut t = Vec::new();
        file(&mut t, "a", b"x");
        assert!(read_entries(&t, 10).is_err(), "no end-of-archive block");
        let mut u = t.clone();
        u.push(0);
        assert!(read_entries(&u, 10).is_err(), "partial block");
        end(&mut t);
        t.extend_from_slice(&[0u8; 512 * 5]);
        assert!(
            read_entries(&t, 10).is_ok(),
            "zero padding after the end block is fine"
        );
    }

    #[test]
    fn entry_limit() {
        let mut t = Vec::new();
        for i in 0..5 {
            file(&mut t, &format!("f{i}"), b"");
        }
        end(&mut t);
        assert!(read_entries(&t, 5).is_ok());
        assert!(matches!(
            read_entries(&t, 4),
            Err(PackageError::TooManyEntries { limit: 4 })
        ));
    }
}
