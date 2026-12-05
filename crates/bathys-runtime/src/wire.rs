// SPDX-License-Identifier: MIT
//! The bytes on the wire (§5.2): decoding host lines and producing runtime lines.
//!
//! **Incoming.** Host lines are decoded into [`Incoming`], a zero-copy view: payloads (`v`, `p`,
//! `manifest`, `layers`, `settings`) stay [`RawValue`] slices of the line and go straight to
//! QuickJS's `JSON.parse`, so a 1 MiB line never becomes a `serde_json::Value` tree outside the
//! QuickJS heap limit. The view is deliberately lenient where [`bathys_proto::HostToRuntime`] is
//! strict: unknown fields (v1.1 additions such as `steamLanguage`) and unknown error codes pass
//! through, because a call whose `result` fails to decode would never settle. The fake host in
//! the tests writes every message with `bathys_proto` encoders, which keeps this view honest.
//!
//! **Outgoing.** Every line the runtime writes comes from one of two places:
//! * JSON built in JavaScript (`JSON.stringify`): [`push_json_line`] copies it while replacing
//!   lone surrogates, which `JSON.stringify` writes as `\udXXX` escapes (and any raw WTF-8
//!   surrogate, which it never writes) with U+FFFD;
//! * log lines: [`push_log_line`] escapes the message itself and truncates it to fit the line cap.
//!
//! Neither ever produces a line over [`MAX_LINE_BYTES`], a line that nests more than
//! [`MAX_JSON_DEPTH`] arrays and objects, or bytes that are not UTF-8.

use std::borrow::Cow;

use bathys_proto::rpc::{json_nesting_depth, MAX_JSON_DEPTH, MAX_LINE_BYTES};

use crate::alloc::{try_extend, try_vec, OutOfMemory};
use serde::Deserialize;
use serde_json::value::RawValue;

/// One host → runtime line, all message kinds in one lenient struct (see the module docs).
#[derive(Debug, Deserialize)]
pub struct Incoming<'a> {
    /// Message type.
    #[serde(borrow)]
    pub t: Cow<'a, str>,
    /// `result`, `invoke`, `timer`: the id.
    #[serde(default)]
    pub id: Option<u64>,
    /// `result`: success flag.
    #[serde(default)]
    pub ok: Option<bool>,
    /// `result`: value.
    #[serde(borrow, default)]
    pub v: Option<&'a RawValue>,
    /// `result`: error.
    #[serde(borrow, default)]
    pub e: Option<WireError<'a>>,
    /// `invoke`: method.
    #[serde(borrow, default)]
    pub m: Option<Cow<'a, str>>,
    /// `invoke`: params.
    #[serde(borrow, default)]
    pub p: Option<&'a RawValue>,
    /// `part` (Phase D): a piece of a result's JSON text.
    #[serde(borrow, default)]
    pub data: Option<Cow<'a, str>>,
    /// `init`: manifest (passed to the plugin untouched).
    #[serde(borrow, default)]
    pub manifest: Option<&'a RawValue>,
    /// `init`: host API version.
    #[serde(borrow, default)]
    pub api: Option<Cow<'a, str>>,
    /// `init`: UI locale.
    #[serde(borrow, default)]
    pub locale: Option<Cow<'a, str>>,
    /// `init`: layer flags.
    #[serde(borrow, default)]
    pub layers: Option<&'a RawValue>,
    /// `init`: settings values.
    #[serde(borrow, default)]
    pub settings: Option<&'a RawValue>,
    /// `init` (v1.1): Steam client language name.
    #[serde(borrow, default, rename = "steamLanguage")]
    pub steam_language: Option<Cow<'a, str>>,
    /// `init` (v1.1, absent means [`crate::DEFAULT_MEMORY_LIMIT_MB`]): the sandbox's linear
    /// memory cap in MiB.
    #[serde(default, rename = "memoryLimitMb")]
    pub memory_limit_mb: Option<u32>,
    /// `init` (Phase D): the device's UTC offset now, in minutes.
    #[serde(default, rename = "utcOffsetMin")]
    pub utc_offset_min: Option<i32>,
    /// `init` (Phase D): `[from, minutes]` pairs, the offset from each time on (passed to the plugin untouched).
    #[serde(borrow, default, rename = "utcOffsets")]
    pub utc_offsets: Option<&'a RawValue>,
}

/// `e` of a failed `result`: any code string is accepted (unknown codes reach the plugin as-is).
#[derive(Debug, Default, Deserialize)]
pub struct WireError<'a> {
    /// Error code.
    #[serde(borrow, default)]
    pub code: Option<Cow<'a, str>>,
    /// Message.
    #[serde(borrow, default)]
    pub message: Option<Cow<'a, str>>,
}

/// Decode one host line (without its `\n`).
pub fn decode(line: &[u8]) -> Result<Incoming<'_>, String> {
    let text = std::str::from_utf8(line).map_err(|_| "line is not valid UTF-8".to_owned())?;
    serde_json::from_str(text).map_err(|e| format!("line is not a valid message: {e}"))
}

/// The parts of the manifest the runtime itself reads.
#[derive(Debug, Deserialize)]
pub struct ManifestView {
    /// `main` (relative path of the module inside the package).
    #[serde(default)]
    pub main: Option<String>,
    /// `id`, for messages.
    #[serde(default)]
    pub id: Option<String>,
}

/// Is `main` a safe relative path inside the package (§3.1 name rules, no `..`, not absolute)?
pub fn check_main_path(main: &str) -> Result<(), String> {
    if main.is_empty() {
        return Err("manifest.main is empty".into());
    }
    if main.len() > 255 {
        return Err("manifest.main is longer than 255 bytes".into());
    }
    if !main.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-')) {
        return Err(format!("manifest.main {main:?} has characters outside [A-Za-z0-9._/-]"));
    }
    if main.starts_with('/') {
        return Err(format!("manifest.main {main:?} is absolute"));
    }
    let main = main.strip_prefix("./").unwrap_or(main);
    if main.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(format!("manifest.main {main:?} must be a plain relative path (no empty, `.` or `..` segments)"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Outgoing
// ---------------------------------------------------------------------------------------------

const REPLACEMENT: &[u8] = "\u{FFFD}".as_bytes();

/// Does `b[i..]` start with the WTF-8 encoding of a surrogate code point (`ED A0..BF 80..BF`)?
///
/// QuickJS's `JS_ToCStringLen` combines surrogate pairs into 4-byte UTF-8 and writes lone
/// surrogates like this, so every match is a lone surrogate.
#[inline]
fn wtf8_surrogate_at(b: &[u8], i: usize) -> bool {
    b[i] == 0xED && i + 2 < b.len() && (0xA0..=0xBF).contains(&b[i + 1]) && (0x80..=0xBF).contains(&b[i + 2])
}

/// Append `wtf8` to `out` as UTF-8: each lone surrogate (and, defensively, each other invalid
/// sequence) becomes one U+FFFD. `out` grows fallibly; on `Err` it holds a prefix of the result.
pub fn try_push_utf8_lossy(out: &mut Vec<u8>, wtf8: &[u8]) -> Result<(), OutOfMemory> {
    let mut rest = wtf8;
    loop {
        match std::str::from_utf8(rest) {
            Ok(s) => return try_extend(out, s.as_bytes()),
            Err(e) => {
                let good = e.valid_up_to();
                try_extend(out, &rest[..good])?;
                try_extend(out, REPLACEMENT)?;
                let skip = if wtf8_surrogate_at(rest, good) { 3 } else { e.error_len().unwrap_or(rest.len() - good) };
                rest = &rest[good + skip..];
            }
        }
    }
}

/// [`try_push_utf8_lossy`] into a new `String` (a lone surrogate takes 3 bytes in WTF-8 and in
/// U+FFFD, so the reservation is exact for QuickJS's strings).
pub fn try_utf8_lossy(wtf8: &[u8]) -> Result<String, OutOfMemory> {
    let mut out = try_vec(wtf8.len())?;
    try_push_utf8_lossy(&mut out, wtf8)?;
    // try_push_utf8_lossy only appends valid UTF-8.
    Ok(String::from_utf8(out).unwrap_or_default())
}

/// [`try_utf8_lossy`] for text the runtime handles infallibly anyway (log messages, which go
/// into the output buffer): an allocation failure aborts, as any infallible allocation does.
pub fn utf8_lossy(wtf8: &[u8]) -> String {
    try_utf8_lossy(wtf8).unwrap_or_else(|OutOfMemory(n)| {
        std::alloc::handle_alloc_error(std::alloc::Layout::array::<u8>(n).unwrap_or(std::alloc::Layout::new::<u8>()))
    })
}

#[inline]
fn hex_val(b: u8) -> Option<u16> {
    match b {
        b'0'..=b'9' => Some(u16::from(b - b'0')),
        b'a'..=b'f' => Some(u16::from(b - b'a' + 10)),
        b'A'..=b'F' => Some(u16::from(b - b'A' + 10)),
        _ => None,
    }
}

/// Why [`push_json_line`] refused a line (nothing was written).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineRefused {
    /// The line would be this many bytes, over [`MAX_LINE_BYTES`].
    TooLong(usize),
    /// The text holds a raw control character (U+0000–U+001F). `JSON.stringify` never writes one
    /// (it escapes them), so this only happens when the prelude's string building was subverted;
    /// written as is, a raw `\n` would end the line early and turn one write into two messages.
    Control,
    /// The line nests this many arrays and objects (envelope included), over [`MAX_JSON_DEPTH`]:
    /// hostd would treat it as a protocol violation (§5.2).
    TooDeep(usize),
}

/// Append one JSON line produced by `JSON.stringify` (WTF-8 bytes from QuickJS), replacing lone
/// surrogates with U+FFFD. Returns `Err` without writing anything if the result would exceed
/// [`MAX_LINE_BYTES`], nest more than [`MAX_JSON_DEPTH`] arrays and objects or hold a raw control
/// character. No `\n` is appended.
///
/// `JSON.stringify` escapes a lone surrogate as `\udXXX` and keeps paired surrogates as raw
/// characters, so every escape of a code unit in D800–DFFF in its output is a lone one; it is
/// replaced with the escape of U+FFFD (same length). A JSON text could in principle hold an
/// escaped *pair* (a high and a low surrogate escape in a row), which is kept.
pub fn push_json_line(out: &mut Vec<u8>, json: &[u8]) -> Result<(), LineRefused> {
    // Replacements keep the byte length (3 → 3 raw, 6 → 6 escaped), so the check is exact.
    if json.len() > MAX_LINE_BYTES {
        return Err(LineRefused::TooLong(json.len()));
    }
    // Brackets and quotes are ASCII, so counting on the WTF-8 bytes is exact; the replacements
    // below never add or remove one.
    let depth = json_nesting_depth(json);
    if depth > MAX_JSON_DEPTH {
        return Err(LineRefused::TooDeep(depth));
    }
    let start = out.len();
    out.reserve(json.len());
    let b = json;
    let mut i = 0;
    let mut copied = 0;
    while i < b.len() {
        match b[i] {
            // Only an escape of a printable ASCII character is skipped as a unit, so a raw
            // control or non-ASCII byte after a backslash is still checked below.
            b'\\' if i + 1 < b.len() && (0x20..0x80).contains(&b[i + 1]) => {
                if b[i + 1] == b'u' && i + 5 < b.len() {
                    let code = (|| {
                        Some(
                            hex_val(b[i + 2])? << 12
                                | hex_val(b[i + 3])? << 8
                                | hex_val(b[i + 4])? << 4
                                | hex_val(b[i + 5])?,
                        )
                    })();
                    if let Some(c) = code {
                        if (0xD800..=0xDFFF).contains(&c) {
                            let paired = if (0xD800..0xDC00).contains(&c) {
                                next_escape(b, i + 6).is_some_and(|n| (0xDC00..=0xDFFF).contains(&n))
                            } else {
                                false
                            };
                            if paired {
                                // Keep the pair; skip both escapes.
                                i += 12;
                                continue;
                            }
                            out.extend_from_slice(&b[copied..i]);
                            out.extend_from_slice(b"\\ufffd");
                            i += 6;
                            copied = i;
                            continue;
                        }
                        i += 6;
                        continue;
                    }
                }
                i += 2;
            }
            byte if byte < 0x20 => {
                out.truncate(start);
                return Err(LineRefused::Control);
            }
            0xED if wtf8_surrogate_at(b, i) => {
                out.extend_from_slice(&b[copied..i]);
                out.extend_from_slice(REPLACEMENT);
                i += 3;
                copied = i;
            }
            byte if byte >= 0x80 => {
                // Validate the rest of a multi-byte sequence; anything invalid becomes U+FFFD.
                let width = utf8_width(byte);
                let valid = width > 1 && i + width <= b.len() && std::str::from_utf8(&b[i..i + width]).is_ok();
                if valid {
                    i += width;
                } else {
                    out.extend_from_slice(&b[copied..i]);
                    out.extend_from_slice(REPLACEMENT);
                    i += 1;
                    copied = i;
                }
            }
            _ => i += 1,
        }
    }
    out.extend_from_slice(&b[copied..]);
    if out.len() - start > MAX_LINE_BYTES {
        // Only reachable through defensive replacements of invalid bytes (1 → 3 bytes).
        let n = out.len() - start;
        out.truncate(start);
        return Err(LineRefused::TooLong(n));
    }
    Ok(())
}

/// Is the nesting of arrays and objects in the JSON text `b` at most `max` levels? One linear
/// pass that skips strings (and their escapes) the way a JSON parser does and counts brackets
/// outside them, so for valid JSON it is exactly the recursion depth of the parser. Anything else
/// about the text is left to the parser.
pub fn json_depth_ok(b: &[u8], max: usize) -> bool {
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() {
                    match b[i] {
                        b'\\' => i += 2,
                        b'"' => break,
                        _ => i += 1,
                    }
                }
            }
            b'[' | b'{' => {
                depth += 1;
                if depth > max {
                    return false;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    true
}

fn next_escape(b: &[u8], i: usize) -> Option<u16> {
    if i + 5 < b.len() && b[i] == b'\\' && b[i + 1] == b'u' {
        Some(hex_val(b[i + 2])? << 12 | hex_val(b[i + 3])? << 8 | hex_val(b[i + 4])? << 4 | hex_val(b[i + 5])?)
    } else {
        None
    }
}

#[inline]
fn utf8_width(lead: u8) -> usize {
    match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 0,
    }
}

/// Room kept for the truncation marker of a log message.
const LOG_MARKER_RESERVE: usize = 96;

/// Append `{"t":"log","level":<level>,"msg":<msg>}` (no `\n`). `msg` is WTF-8 from QuickJS (lone
/// surrogates become U+FFFD). If the line would exceed [`MAX_LINE_BYTES`], the message is cut at
/// a character boundary and ends with `… [truncated: <total> UTF-16 units]`, where `total` is the
/// length of the message before any truncation (`total_units`, as JavaScript counts it).
pub fn push_log_line(out: &mut Vec<u8>, level: &str, msg: &[u8], total_units: usize, already_cut: bool) {
    let level = match level {
        "debug" | "info" | "warn" | "error" => level,
        _ => "info",
    };
    let start = out.len();
    out.extend_from_slice(b"{\"t\":\"log\",\"level\":\"");
    out.extend_from_slice(level.as_bytes());
    out.extend_from_slice(b"\",\"msg\":\"");
    let budget = MAX_LINE_BYTES - (out.len() - start) - 2 - LOG_MARKER_RESERVE;
    let text = utf8_lossy(msg);
    let mut written = 0usize;
    let mut cut = already_cut;
    let mut esc: [u8; 6];
    for ch in text.chars() {
        let piece: &[u8] = match ch {
            '"' => b"\\\"",
            '\\' => b"\\\\",
            '\n' => b"\\n",
            '\r' => b"\\r",
            '\t' => b"\\t",
            '\u{08}' => b"\\b",
            '\u{0C}' => b"\\f",
            c if (c as u32) < 0x20 => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                esc = [b'\\', b'u', b'0', b'0', HEX[(c as usize) >> 4], HEX[(c as usize) & 15]];
                &esc
            }
            c => {
                let n = c.len_utf8();
                if written + n > budget {
                    cut = true;
                    break;
                }
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                written += n;
                continue;
            }
        };
        if written + piece.len() > budget {
            cut = true;
            break;
        }
        out.extend_from_slice(piece);
        written += piece.len();
    }
    if cut {
        out.extend_from_slice(format!("\u{2026} [truncated: {total_units} UTF-16 units]").as_bytes());
    }
    out.extend_from_slice(b"\"}");
    debug_assert!(out.len() - start <= MAX_LINE_BYTES);
}

/// A runtime-generated log line (UTF-8 message, no truncation marker unless needed).
pub fn log_line(level: &str, msg: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(msg.len() + 40);
    push_log_line(&mut out, level, msg.as_bytes(), msg.encode_utf16().count(), false);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bathys_proto::rpc::{decode_line, LogLevel, RuntimeToHost};

    fn json_line(s: &[u8]) -> Result<String, LineRefused> {
        let mut out = Vec::new();
        push_json_line(&mut out, s).map(|()| String::from_utf8(out).expect("valid UTF-8"))
    }

    #[test]
    fn json_line_replaces_lone_surrogate_escapes_only() {
        // `e(hex)` is the JSON escape backslash-u-<hex>.
        let e = |hex: &str| format!("\\u{hex}");
        let case = |input: String, want: String| assert_eq!(json_line(input.as_bytes()).unwrap(), want, "{input}");
        case(format!("{{\"a\":\"x{}y\"}}", e("d800")), format!("{{\"a\":\"x{}y\"}}", e("fffd")));
        case(format!("{{\"a\":\"{}\"}}", e("DFFF")), format!("{{\"a\":\"{}\"}}", e("fffd")));
        // An escaped pair stays.
        case(format!("[\"{}{}\"]", e("d83d"), e("de00")), format!("[\"{}{}\"]", e("d83d"), e("de00")));
        // An escaped backslash followed by the letters of an escape is plain text.
        case(format!("[\"\\{}\"]", e("d800")), format!("[\"\\{}\"]", e("d800")));
        // High surrogate followed by a non-low escape, and two highs: each replaced on its own.
        case(format!("[\"{}{}\"]", e("d800"), e("0041")), format!("[\"{}{}\"]", e("fffd"), e("0041")));
        case(format!("[\"{}{}\"]", e("d800"), e("d800")), format!("[\"{}{}\"]", e("fffd"), e("fffd")));
        // Escapes in keys.
        case(format!("{{\"{}\":1}}", e("dc00")), format!("{{\"{}\":1}}", e("fffd")));
        // Raw WTF-8 surrogate (never produced by JSON.stringify, handled anyway).
        assert_eq!(json_line(b"[\"a\xED\xA0\x80b\"]").unwrap(), "[\"a\u{FFFD}b\"]");
        // Raw valid UTF-8 kept.
        assert_eq!(json_line("[\"\u{e9}\u{1F600}\"]".as_bytes()).unwrap(), "[\"\u{e9}\u{1F600}\"]");
        // Invalid bytes become U+FFFD.
        assert_eq!(json_line(b"[\"\xFF\"]").unwrap(), "[\"\u{FFFD}\"]");
        // Every output parses with serde_json (which rejects lone surrogate escapes).
        for s in [
            format!("[\"x{}y\"]", e("d800")),
            format!("[\"{}{}\"]", e("d800"), e("d800")),
            format!("{{\"{}\":1}}", e("dc00")),
        ] {
            let out = json_line(s.as_bytes()).unwrap();
            serde_json::from_str::<serde_json::Value>(&out).unwrap();
        }
    }

    #[test]
    fn json_line_refuses_raw_control_characters() {
        // A raw newline would end the line early: `{"t":"call",...}\n{"t":"reply",...}` must never
        // reach the pipe as two messages, wherever the byte sits.
        let mut out = b"kept".to_vec();
        assert_eq!(
            push_json_line(&mut out, b"{\"t\":\"timer.set\",\"id\":1,\"ms\":1}\n{\"t\":\"ready\"}"),
            Err(LineRefused::Control)
        );
        assert_eq!(out, b"kept", "nothing written");
        for c in 0u8..0x20 {
            let line = [b"[\"a".as_slice(), &[c], b"\"]"].concat();
            assert_eq!(json_line(&line), Err(LineRefused::Control), "byte {c:#x}");
            // After a backslash too (a backslash-escape is skipped only for printable ASCII).
            let line = [b"[\"a\\".as_slice(), &[c], b"\"]"].concat();
            assert_eq!(json_line(&line), Err(LineRefused::Control), "backslash + byte {c:#x}");
        }
        // `\u` followed by non-hex does not skip validation of what follows.
        assert_eq!(json_line(b"[\"\\u\n123\"]"), Err(LineRefused::Control));
        assert_eq!(json_line(b"[\"\\u\xFF\xFF12\"]").unwrap(), "[\"\\u\u{FFFD}\u{FFFD}12\"]");
        // Escaped control characters are fine.
        assert_eq!(json_line(b"[\"a\\nb\\u0000\"]").unwrap(), "[\"a\\nb\\u0000\"]");
    }

    #[test]
    fn json_depth_is_counted_outside_strings() {
        let nest = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(json_depth_ok(nest(10).as_bytes(), 10));
        assert!(!json_depth_ok(nest(11).as_bytes(), 10));
        assert!(json_depth_ok(b"{\"a\":[{\"b\":[]}]}", 4));
        assert!(!json_depth_ok(b"{\"a\":[{\"b\":[]}]}", 3));
        // Brackets inside strings, including after escaped quotes and backslashes, do not count.
        assert!(json_depth_ok(br#"["[[[[{{{{", "\"[[[[", "\\", "\\\"[[[["]"#, 1));
        assert!(!json_depth_ok(br#"["\\", [[]]]"#, 2));
        // Closing brackets never go below zero, and scalars have depth 0.
        assert!(json_depth_ok(b"]]]]]]", 0));
        assert!(json_depth_ok(b"123", 0));
        assert!(!json_depth_ok(b"[]", 0));
        // An unterminated string ends the scan.
        assert!(json_depth_ok(b"\"[[[[", 0));
        // Real parsers agree on what is a string: serde_json accepts exactly these depths.
        let deep = nest(120);
        assert!(json_depth_ok(deep.as_bytes(), 120) && serde_json::from_str::<serde_json::Value>(&deep).is_ok());
    }

    #[test]
    fn json_line_limit_is_exact() {
        let pad = MAX_LINE_BYTES - 4;
        let ok = format!("[\"{}\"]", "a".repeat(pad));
        assert_eq!(ok.len(), MAX_LINE_BYTES);
        assert!(json_line(ok.as_bytes()).is_ok());
        let big = format!("[\"{}\"]", "a".repeat(pad + 1));
        assert_eq!(json_line(big.as_bytes()), Err(LineRefused::TooLong(MAX_LINE_BYTES + 1)));
    }

    #[test]
    fn json_line_depth_limit_matches_bathys_proto() {
        // A line of exactly MAX_JSON_DEPTH levels (envelope included) goes out and decodes in hostd;
        // one level more is refused and nothing is written.
        let line = |v_depth: usize| {
            format!("{{\"t\":\"reply\",\"id\":1,\"ok\":true,\"v\":{}{}}}", "[".repeat(v_depth), "]".repeat(v_depth))
        };
        let ok = line(MAX_JSON_DEPTH - 1);
        let out = json_line(ok.as_bytes()).unwrap();
        assert!(matches!(decode_line::<RuntimeToHost>(out.as_bytes()), Ok(RuntimeToHost::Reply { .. })));
        let mut out = b"kept".to_vec();
        assert_eq!(
            push_json_line(&mut out, line(MAX_JSON_DEPTH).as_bytes()),
            Err(LineRefused::TooDeep(MAX_JSON_DEPTH + 1))
        );
        assert_eq!(out, b"kept", "nothing written");
        assert!(decode_line::<RuntimeToHost>(line(MAX_JSON_DEPTH).as_bytes()).is_err(), "hostd refuses it too");
        // Brackets inside strings do not count.
        let s = format!("{{\"t\":\"log\",\"level\":\"info\",\"msg\":\"{}\"}}", "[{".repeat(500));
        assert!(json_line(s.as_bytes()).is_ok());
    }

    #[test]
    fn lossy_conversion_counts_one_replacement_per_lone_surrogate() {
        assert_eq!(utf8_lossy(b"a\xED\xA0\x80b"), "a\u{FFFD}b");
        assert_eq!(utf8_lossy(b"\xED\xBF\xBF\xED\xA0\x80"), "\u{FFFD}\u{FFFD}");
        assert_eq!(utf8_lossy("ok😀".as_bytes()), "ok😀");
        assert_eq!(utf8_lossy(b"\xC3"), "\u{FFFD}");
        assert_eq!(utf8_lossy(b"\xF0\x9F\x98"), "\u{FFFD}");
        assert_eq!(try_utf8_lossy(b"a\xED\xA0\x80b").unwrap(), "a\u{FFFD}b");
        let s = try_utf8_lossy("é\u{1F600}".as_bytes()).unwrap();
        assert_eq!((s.as_str(), s.capacity()), ("é\u{1F600}", 6));
    }

    #[test]
    fn log_lines_are_valid_and_capped() {
        let line = log_line("warn", "a\"b\\c\nd\u{1}\u{7f}é");
        let msg: RuntimeToHost = decode_line(&line).unwrap();
        assert_eq!(msg, RuntimeToHost::Log { level: LogLevel::Warn, msg: "a\"b\\c\nd\u{1}\u{7f}é".into() });

        let mut out = Vec::new();
        push_log_line(&mut out, "info", b"x\xED\xA0\x80", 2, false);
        let msg: RuntimeToHost = decode_line(&out).unwrap();
        assert_eq!(msg, RuntimeToHost::Log { level: LogLevel::Info, msg: "x\u{FFFD}".into() });

        // Bad level → info.
        let msg: RuntimeToHost = decode_line(&log_line("fatal", "m")).unwrap();
        assert!(matches!(msg, RuntimeToHost::Log { level: LogLevel::Info, .. }));

        // Over-long messages, including ones made of escapes (6 bytes per char), fit exactly.
        for unit in ["a", "\u{1}", "é", "😀"] {
            let big = unit.repeat(MAX_LINE_BYTES);
            let mut out = Vec::new();
            push_log_line(&mut out, "error", big.as_bytes(), big.encode_utf16().count(), false);
            assert!(out.len() <= MAX_LINE_BYTES, "{unit:?}: {}", out.len());
            assert!(out.len() > MAX_LINE_BYTES - 200, "{unit:?}: wasteful cut {}", out.len());
            let RuntimeToHost::Log { msg, .. } = decode_line(&out).unwrap() else { panic!() };
            assert!(msg.ends_with(" UTF-16 units]"), "{}", &msg[msg.len() - 60..]);
        }
    }

    #[test]
    fn decode_is_lenient_and_zero_copy() {
        let m = decode(br#"{"t":"result","id":7,"ok":false,"e":{"code":"EFUTURE","message":"m"},"x":1}"#).unwrap();
        assert_eq!(m.t, "result");
        assert_eq!(m.id, Some(7));
        assert_eq!(m.e.unwrap().code.as_deref(), Some("EFUTURE"));
        let m = decode(br#"{"t":"invoke","id":3,"m":"render","p":{"a":[1,2]}}"#).unwrap();
        assert_eq!(m.p.unwrap().get(), r#"{"a":[1,2]}"#);
        assert!(decode(b"[1]").is_err());
        assert!(decode(b"{\"t\":1}").is_err());
        assert!(decode(b"\xff").is_err());
        let m = decode(br#"{"t":"init","manifest":{"main":"main.js"},"api":"1.0.0","locale":"en","layers":{},"settings":{},"steamLanguage":"german","memoryLimitMb":32}"#).unwrap();
        assert_eq!(m.steam_language.as_deref(), Some("german"));
        assert_eq!(m.memory_limit_mb, Some(32));
    }

    #[test]
    fn main_path_rules() {
        for ok in ["main.js", "dist/main.js", "./main.js", "a-b_c.mjs"] {
            check_main_path(ok).unwrap();
        }
        for bad in ["", "/main.js", "../main.js", "a/../main.js", "a//b.js", "a\\b.js", "mäin.js", "a/./b.js", "dist/"]
        {
            assert!(check_main_path(bad).is_err(), "{bad}");
        }
    }
}
