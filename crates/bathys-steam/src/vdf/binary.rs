// SPDX-License-Identifier: GPL-2.0-or-later
//! Valve **binary** KeyValues, the format of `userdata/<accountid>/config/shortcuts.vdf`.
//!
//! Layout: a sequence of `type byte, NUL-terminated key, payload` records; a map's children follow
//! its header and end with the end byte. The type bytes are (source: the binary loader of
//! ValvePython/vdf 3.4, MIT, vendored in hhd at `src/hhd/plugins/overlay/steam/vdf/__init__.py`):
//!
//! | byte | type | payload |
//! |---|---|---|
//! | `0x00` | map | children, then the end byte |
//! | `0x01` | string | NUL-terminated bytes (UTF-8 in practice) |
//! | `0x02` | int32 | 4 bytes little-endian |
//! | `0x03` | float32 | 4 bytes little-endian |
//! | `0x04` | pointer | 4 bytes little-endian |
//! | `0x05` | wide string | UTF-16LE, terminated by `0x0000` |
//! | `0x06` | color | 4 bytes little-endian |
//! | `0x07` | uint64 | 8 bytes little-endian |
//! | `0x08` | end of map | – |
//! | `0x0A` | int64 | 8 bytes little-endian |
//! | `0x0B` | end of map in the "alternate" format (VBKV) | – |
//!
//! `shortcuts.vdf` only uses `0x00`, `0x01`, `0x02` and `0x08`; the others are supported so a file
//! that contains them still round-trips. Strings and keys are kept as raw bytes and floats as raw
//! bits, so [`Document::to_bytes`] reproduces the input **byte for byte** (tested).

use std::fmt;

/// Type byte of a map.
pub const T_MAP: u8 = 0x00;
/// Type byte of a NUL-terminated string.
pub const T_STRING: u8 = 0x01;
/// Type byte of a little-endian int32.
pub const T_INT32: u8 = 0x02;
/// Type byte of a little-endian float32.
pub const T_FLOAT32: u8 = 0x03;
/// Type byte of a 32-bit pointer value.
pub const T_POINTER: u8 = 0x04;
/// Type byte of a UTF-16LE string.
pub const T_WIDESTRING: u8 = 0x05;
/// Type byte of a 32-bit color.
pub const T_COLOR: u8 = 0x06;
/// Type byte of a little-endian uint64.
pub const T_UINT64: u8 = 0x07;
/// End-of-map byte.
pub const T_END: u8 = 0x08;
/// Type byte of a little-endian int64.
pub const T_INT64: u8 = 0x0A;
/// End-of-map byte of the alternate (VBKV) format.
pub const T_END_ALT: u8 = 0x0B;

/// Maximum nesting depth accepted by [`Document::parse`].
pub const MAX_DEPTH: usize = 128;

/// A binary KeyValues value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// `0x00`: nested map.
    Map(Map),
    /// `0x01`: string, raw bytes without the terminating NUL.
    String(Vec<u8>),
    /// `0x02`: int32.
    Int32(i32),
    /// `0x03`: float32, stored as raw bits so NaN payloads survive a round trip.
    Float32Bits(u32),
    /// `0x04`: pointer.
    Pointer(i32),
    /// `0x05`: UTF-16LE string without the terminating `0x0000`.
    WideString(Vec<u16>),
    /// `0x06`: color.
    Color(i32),
    /// `0x07`: uint64.
    UInt64(u64),
    /// `0x0A`: int64.
    Int64(i64),
}

impl Value {
    /// A string value from UTF-8 text.
    pub fn string(s: impl AsRef<str>) -> Self {
        Value::String(s.as_ref().as_bytes().to_vec())
    }

    /// The string as UTF-8 (lossy) for `String` and `WideString`.
    pub fn as_string_lossy(&self) -> Option<String> {
        match self {
            Value::String(b) => Some(String::from_utf8_lossy(b).into_owned()),
            Value::WideString(w) => Some(String::from_utf16_lossy(w)),
            _ => None,
        }
    }

    /// The integer value for `Int32`, `Pointer` and `Color`.
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Value::Int32(v) | Value::Pointer(v) | Value::Color(v) => Some(*v),
            _ => None,
        }
    }

    /// Any integer type widened to i128 (convenient for flags stored with differing widths).
    pub fn as_integer(&self) -> Option<i128> {
        match self {
            Value::Int32(v) | Value::Pointer(v) | Value::Color(v) => Some(i128::from(*v)),
            Value::UInt64(v) => Some(i128::from(*v)),
            Value::Int64(v) => Some(i128::from(*v)),
            _ => None,
        }
    }

    /// The map for `Map`.
    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }

    /// Mutable map access for `Map`.
    pub fn as_map_mut(&mut self) -> Option<&mut Map> {
        match self {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }

    fn type_byte(&self) -> u8 {
        match self {
            Value::Map(_) => T_MAP,
            Value::String(_) => T_STRING,
            Value::Int32(_) => T_INT32,
            Value::Float32Bits(_) => T_FLOAT32,
            Value::Pointer(_) => T_POINTER,
            Value::WideString(_) => T_WIDESTRING,
            Value::Color(_) => T_COLOR,
            Value::UInt64(_) => T_UINT64,
            Value::Int64(_) => T_INT64,
        }
    }
}

/// One record of a [`Map`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Raw key bytes (without NUL).
    pub key: Vec<u8>,
    /// The value.
    pub value: Value,
}

impl Entry {
    /// The key as text (lossy UTF-8).
    pub fn key_lossy(&self) -> String {
        String::from_utf8_lossy(&self.key).into_owned()
    }
}

/// Ordered records; duplicate keys are kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Map {
    /// Records in file order.
    pub entries: Vec<Entry>,
}

fn key_matches(stored: &[u8], wanted: &str) -> bool {
    stored.eq_ignore_ascii_case(wanted.as_bytes())
}

impl Map {
    /// An empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// First value with this key (ASCII case-insensitive, like Steam's KeyValues lookups).
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|e| key_matches(&e.key, key)).map(|e| &e.value)
    }

    /// Mutable access to the first value with this key.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.entries.iter_mut().find(|e| key_matches(&e.key, key)).map(|e| &mut e.value)
    }

    /// First nested map with this key.
    pub fn get_map(&self, key: &str) -> Option<&Map> {
        self.entries.iter().filter(|e| key_matches(&e.key, key)).find_map(|e| e.value.as_map())
    }

    /// Mutable access to the first nested map with this key.
    pub fn get_map_mut(&mut self, key: &str) -> Option<&mut Map> {
        self.entries
            .iter_mut()
            .filter(|e| key_matches(&e.key, key))
            .find_map(|e| e.value.as_map_mut())
    }

    /// First string (or wide string) under this key, as lossy UTF-8.
    pub fn get_string(&self, key: &str) -> Option<String> {
        self.entries
            .iter()
            .filter(|e| key_matches(&e.key, key))
            .find_map(|e| e.value.as_string_lossy())
    }

    /// First integer under this key, any width.
    pub fn get_integer(&self, key: &str) -> Option<i128> {
        self.entries.iter().filter(|e| key_matches(&e.key, key)).find_map(|e| e.value.as_integer())
    }

    /// Replace the value of the first entry with this key (keeping the stored key spelling and
    /// position), or append a new entry with the given spelling.
    pub fn set(&mut self, key: &str, value: Value) {
        match self.entries.iter_mut().find(|e| key_matches(&e.key, key)) {
            Some(e) => e.value = value,
            None => self.entries.push(Entry { key: key.as_bytes().to_vec(), value }),
        }
    }

    /// Append a record (no de-duplication).
    pub fn push(&mut self, key: &str, value: Value) {
        self.entries.push(Entry { key: key.as_bytes().to_vec(), value });
    }

    /// Remove every entry with this key; returns how many were removed.
    pub fn remove(&mut self, key: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| !key_matches(&e.key, key));
        before - self.entries.len()
    }
}

/// A whole binary KeyValues file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// Top-level records (for `shortcuts.vdf`: one map named `shortcuts`).
    pub root: Map,
    /// The end byte used for maps (`0x08`, or `0x0B` for the alternate format).
    pub end_byte: u8,
    /// Whether the input ended with an end byte for the root level (Steam writes one). Kept so the
    /// round trip is exact for files without it.
    pub root_terminated: bool,
}

impl Default for Document {
    fn default() -> Self {
        Self { root: Map::new(), end_byte: T_END, root_terminated: true }
    }
}

/// Why a binary file could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct BinaryError {
    /// Byte offset where the problem was found.
    pub offset: usize,
    /// What went wrong.
    pub message: String,
}

impl fmt::Display for BinaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "binary VDF error at offset {}: {}", self.offset, self.message)
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn err(&self, message: impl Into<String>) -> BinaryError {
        BinaryError { offset: self.pos, message: message.into() }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], BinaryError> {
        if self.buf.len() - self.pos < n {
            return Err(self.err(format!("truncated: need {n} bytes")));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn cstr(&mut self) -> Result<Vec<u8>, BinaryError> {
        let rest = &self.buf[self.pos..];
        let Some(end) = rest.iter().position(|&b| b == 0) else {
            return Err(self.err("unterminated string"));
        };
        let s = rest[..end].to_vec();
        self.pos += end + 1;
        Ok(s)
    }

    fn wstr(&mut self) -> Result<Vec<u16>, BinaryError> {
        let mut out = Vec::new();
        loop {
            let b = self.take(2).map_err(|_| self.err("unterminated wide string"))?;
            let u = u16::from_le_bytes([b[0], b[1]]);
            if u == 0 {
                return Ok(out);
            }
            out.push(u);
        }
    }

    fn u32(&mut self) -> Result<u32, BinaryError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, BinaryError> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }
}

impl Document {
    /// An empty `shortcuts.vdf` document: one empty `shortcuts` map.
    pub fn empty_shortcuts() -> Self {
        let mut root = Map::new();
        root.push("shortcuts", Value::Map(Map::new()));
        Self { root, end_byte: T_END, root_terminated: true }
    }

    /// Parse binary KeyValues with the standard end byte (`0x08`). An empty input yields an
    /// empty document. Trailing bytes after the root's end byte are an error.
    pub fn parse(buf: &[u8]) -> Result<Self, BinaryError> {
        Self::parse_with_end(buf, T_END)
    }

    /// Parse with an explicit end byte (`0x08`, or `0x0B` for the alternate format).
    pub fn parse_with_end(buf: &[u8], end_byte: u8) -> Result<Self, BinaryError> {
        let mut r = Reader { buf, pos: 0 };
        // Stack of (key, map under construction); index 0 is the root (empty key).
        let mut stack: Vec<(Vec<u8>, Map)> = vec![(Vec::new(), Map::new())];
        let mut root_terminated = false;
        while r.pos < buf.len() {
            let t = buf[r.pos];
            r.pos += 1;
            if t == end_byte {
                if stack.len() > 1 {
                    let (key, map) = stack.pop().expect("len > 1");
                    stack.last_mut().expect("root").1.entries.push(Entry { key, value: Value::Map(map) });
                    continue;
                }
                root_terminated = true;
                break;
            }
            if !matches!(
                t,
                T_MAP | T_STRING | T_INT32 | T_FLOAT32 | T_POINTER | T_WIDESTRING | T_COLOR | T_UINT64 | T_INT64
            ) {
                return Err(BinaryError { offset: r.pos - 1, message: format!("unknown type byte 0x{t:02x}") });
            }
            let key = r.cstr()?;
            let value = match t {
                T_MAP => {
                    if stack.len() > MAX_DEPTH {
                        return Err(r.err("nesting too deep"));
                    }
                    stack.push((key, Map::new()));
                    continue;
                }
                T_STRING => Value::String(r.cstr()?),
                T_INT32 => Value::Int32(r.u32()? as i32),
                T_FLOAT32 => Value::Float32Bits(r.u32()?),
                T_POINTER => Value::Pointer(r.u32()? as i32),
                T_WIDESTRING => Value::WideString(r.wstr()?),
                T_COLOR => Value::Color(r.u32()? as i32),
                T_UINT64 => Value::UInt64(r.u64()?),
                T_INT64 => Value::Int64(r.u64()? as i64),
                _ => unreachable!("type byte checked above"),
            };
            stack.last_mut().expect("root").1.entries.push(Entry { key, value });
        }
        if stack.len() != 1 {
            return Err(r.err("unexpected end of data inside a map"));
        }
        if r.pos != buf.len() {
            return Err(r.err(format!("{} trailing bytes after the end of the root", buf.len() - r.pos)));
        }
        let root = stack.pop().expect("root").1;
        Ok(Self { root, end_byte, root_terminated })
    }

    /// Serialize. For a parsed document this reproduces the input exactly.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        write_map(&mut out, &self.root, self.end_byte);
        if self.root_terminated {
            out.push(self.end_byte);
        }
        out
    }
}

fn write_map(out: &mut Vec<u8>, map: &Map, end: u8) {
    for e in &map.entries {
        out.push(e.value.type_byte());
        out.extend_from_slice(&e.key);
        out.push(0);
        match &e.value {
            Value::Map(m) => {
                write_map(out, m, end);
                out.push(end);
            }
            Value::String(s) => {
                out.extend_from_slice(s);
                out.push(0);
            }
            Value::Int32(v) | Value::Pointer(v) | Value::Color(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::Float32Bits(b) => out.extend_from_slice(&b.to_le_bytes()),
            Value::WideString(w) => {
                for u in w {
                    out.extend_from_slice(&u.to_le_bytes());
                }
                out.extend_from_slice(&[0, 0]);
            }
            Value::UInt64(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::Int64(v) => out.extend_from_slice(&v.to_le_bytes()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_empty_document() {
        let d = Document::parse(&[]).unwrap();
        assert!(d.root.entries.is_empty());
        assert!(!d.root_terminated);
        assert_eq!(d.to_bytes(), Vec::<u8>::new());
    }

    #[test]
    fn empty_shortcuts_bytes() {
        let d = Document::empty_shortcuts();
        assert_eq!(d.to_bytes(), b"\x00shortcuts\x00\x08\x08".to_vec());
        assert_eq!(Document::parse(&d.to_bytes()).unwrap(), d);
    }

    #[test]
    fn all_types_round_trip() {
        let mut m = Map::new();
        m.push("s", Value::string("héllo"));
        m.push("i", Value::Int32(-5));
        m.push("f", Value::Float32Bits(0x7fc0_0001));
        m.push("p", Value::Pointer(7));
        m.push("w", Value::WideString("wide".encode_utf16().collect()));
        m.push("c", Value::Color(0x00ff_00ff));
        m.push("u", Value::UInt64(u64::MAX));
        m.push("l", Value::Int64(i64::MIN));
        m.push("s", Value::string("dup"));
        let mut root = Map::new();
        root.push("root", Value::Map(m));
        let d = Document { root, end_byte: T_END, root_terminated: true };
        let bytes = d.to_bytes();
        let back = Document::parse(&bytes).unwrap();
        assert_eq!(back, d);
        assert_eq!(back.to_bytes(), bytes);
        let m = back.root.get_map("ROOT").unwrap();
        assert_eq!(m.get_string("s").as_deref(), Some("héllo"));
        assert_eq!(m.get_integer("u"), Some(i128::from(u64::MAX)));
    }

    #[test]
    fn errors() {
        assert!(Document::parse(b"\x01key\x00value").unwrap_err().message.contains("unterminated"));
        assert!(Document::parse(b"\x02key\x00\x01\x02").unwrap_err().message.contains("truncated"));
        assert!(Document::parse(b"\x00m\x00").unwrap_err().message.contains("inside a map"));
        assert!(Document::parse(b"\x09k\x00").unwrap_err().message.contains("unknown type"));
        assert!(Document::parse(b"\x08junk").unwrap_err().message.contains("trailing"));
    }

    #[test]
    fn alt_end_byte() {
        let bytes = b"\x00m\x00\x02a\x00\x01\x00\x00\x00\x0b\x0b".to_vec();
        let d = Document::parse_with_end(&bytes, T_END_ALT).unwrap();
        assert_eq!(d.root.get_map("m").unwrap().get_integer("a"), Some(1));
        assert_eq!(d.to_bytes(), bytes);
    }
}
