// SPDX-License-Identifier: MIT
//! Text helpers behind the web globals: the WHATWG UTF-8 decoder (`TextDecoder`), forgiving
//! base64 (`atob`) and its encoder (`btoa`). Pure functions over bytes, so they are unit-tested
//! without QuickJS. Every buffer they return is allocated fallibly (see [`OutOfMemory`]): an input
//! too big for the memory left is an error the natives turn into the out-of-memory exit.

use crate::alloc::{try_push_str, try_string, try_vec, OutOfMemory};

/// Why a text function failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextError {
    /// The input is not acceptable: not UTF-8 for a `fatal` decoder, not base64, or a code point
    /// above U+00FF for `btoa`.
    Invalid,
    /// A buffer could not be allocated.
    OutOfMemory(OutOfMemory),
}

impl From<OutOfMemory> for TextError {
    fn from(e: OutOfMemory) -> Self {
        TextError::OutOfMemory(e)
    }
}

/// Decode UTF-8 the way the WHATWG Encoding Standard's UTF-8 decoder does: each maximal invalid
/// subpart becomes one U+FFFD (or [`TextError::Invalid`] when `fatal`). With `stream`, an
/// incomplete sequence at the end is not consumed; the returned count says how many bytes were.
pub fn decode_utf8(bytes: &[u8], fatal: bool, stream: bool) -> Result<(String, usize), TextError> {
    let mut out = try_string(bytes.len())?;
    let mut i = 0;
    loop {
        match std::str::from_utf8(&bytes[i..]) {
            Ok(s) => {
                try_push_str(&mut out, s)?;
                return Ok((out, bytes.len()));
            }
            Err(e) => {
                let good = e.valid_up_to();
                // SAFETY: `Utf8Error::valid_up_to` guarantees `bytes[i..i + good]` is valid UTF-8.
                try_push_str(&mut out, unsafe { std::str::from_utf8_unchecked(&bytes[i..i + good]) })?;
                i += good;
                match e.error_len() {
                    Some(n) => {
                        if fatal {
                            return Err(TextError::Invalid);
                        }
                        try_push_str(&mut out, "\u{FFFD}")?;
                        i += n;
                    }
                    None => {
                        // Truncated sequence at the end of the input.
                        if stream {
                            return Ok((out, i));
                        }
                        if fatal {
                            return Err(TextError::Invalid);
                        }
                        try_push_str(&mut out, "\u{FFFD}")?;
                        return Ok((out, bytes.len()));
                    }
                }
            }
        }
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(bytes: &[u8]) -> Result<String, OutOfMemory> {
    let len = bytes.len().div_ceil(3).checked_mul(4).ok_or(OutOfMemory(usize::MAX))?;
    // Exactly `len` characters are pushed below, so the string never grows past this.
    let mut out = try_string(len)?;
    for chunk in bytes.chunks(3) {
        let n = match *chunk {
            [a, b, c] => u32::from(a) << 16 | u32::from(b) << 8 | u32::from(c),
            [a, b] => u32::from(a) << 16 | u32::from(b) << 8,
            [a] => u32::from(a) << 16,
            _ => unreachable!("chunks(3) yields 1 to 3 bytes"),
        };
        let sym = |shift: u32| char::from(ALPHABET[((n >> shift) & 63) as usize]);
        out.push(sym(18));
        out.push(sym(12));
        out.push(if chunk.len() > 1 { sym(6) } else { '=' });
        out.push(if chunk.len() > 2 { sym(0) } else { '=' });
    }
    Ok(out)
}

/// The HTML "forgiving-base64 decode" algorithm. [`TextError::Invalid`] is a failure (`atob`
/// throws `InvalidCharacterError`).
pub fn forgiving_base64_decode(input: &[u8]) -> Result<Vec<u8>, TextError> {
    // 1. Remove ASCII whitespace (TAB, LF, FF, CR, SPACE). (Within the exact reservation.)
    let mut data: Vec<u8> = try_vec(input.len())?;
    data.extend(input.iter().copied().filter(|b| !matches!(b, b'\t' | b'\n' | b'\x0C' | b'\r' | b' ')));
    // 2. If the length is a multiple of 4, remove one or two trailing '='.
    if data.len().is_multiple_of(4) && data.last() == Some(&b'=') {
        data.pop();
        if data.last() == Some(&b'=') {
            data.pop();
        }
    }
    // 3. Length % 4 == 1 is a failure.
    if data.len() % 4 == 1 {
        return Err(TextError::Invalid);
    }
    // 4. Only the base64 alphabet remains. Each 4 symbols give 3 bytes, a tail of 2 or 3 symbols
    //    gives 1 or 2: exactly this many bytes are pushed.
    let mut out = try_vec(data.len() / 4 * 3 + data.len() % 4 * 3 / 4)?;
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for &c in &data {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(TextError::Invalid),
        };
        buffer = buffer << 6 | u32::from(v);
        bits += 6;
        if bits == 24 {
            out.extend_from_slice(&[(buffer >> 16) as u8, (buffer >> 8) as u8, buffer as u8]);
            buffer = 0;
            bits = 0;
        }
    }
    // 5. Leftover bits: 12 → one byte, 18 → two bytes (the low bits are discarded).
    match bits {
        12 => out.push((buffer >> 4) as u8),
        18 => out.extend_from_slice(&[(buffer >> 10) as u8, (buffer >> 2) as u8]),
        _ => {}
    }
    Ok(out)
}

/// `btoa` input check: the string's code points (from QuickJS as UTF-8) must all be ≤ U+00FF;
/// returns them as bytes. [`TextError::Invalid`] means `InvalidCharacterError`.
pub fn latin1_bytes(utf8: &str) -> Result<Vec<u8>, TextError> {
    let mut out = try_vec(utf8.chars().count())?;
    for c in utf8.chars() {
        out.push(u8::try_from(u32::from(c)).map_err(|_| TextError::Invalid)?);
    }
    Ok(out)
}

/// `btoa` over a JavaScript string's WTF-8 bytes: a lone surrogate (not UTF-8) is above U+00FF
/// like any other code point that is.
pub fn btoa(wtf8: &[u8]) -> Result<String, TextError> {
    let s = std::str::from_utf8(wtf8).map_err(|_| TextError::Invalid)?;
    Ok(base64_encode(&latin1_bytes(s)?)?)
}

/// Bytes as a Latin-1 string (each byte one code point), as `atob` returns them.
pub fn latin1_string(bytes: &[u8]) -> Result<String, OutOfMemory> {
    // Bytes from 0x80 take two bytes in UTF-8: exactly this many are pushed.
    let len = bytes.len().saturating_add(bytes.iter().filter(|&&b| b >= 0x80).count());
    let mut out = try_string(len)?;
    out.extend(bytes.iter().map(|&b| char::from(b)));
    Ok(out)
}

/// `atob` over a JavaScript string's WTF-8 bytes.
pub fn atob(wtf8: &[u8]) -> Result<String, TextError> {
    Ok(latin1_string(&forgiving_base64_decode(wtf8)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_decoder_matches_whatwg_replacement() {
        // Examples from the Encoding Standard / Unicode "maximal subpart" practice.
        let cases: &[(&[u8], &str)] = &[
            (b"abc", "abc"),
            (b"\xC3\xA9", "é"),
            (b"\xFF", "\u{FFFD}"),
            (b"\xC0\x80", "\u{FFFD}\u{FFFD}"),
            (b"\xE0\x80\x80", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            (b"\xED\xA0\x80", "\u{FFFD}\u{FFFD}\u{FFFD}"),
            (b"\xF0\x9F\x98", "\u{FFFD}"),
            (b"\xF0\x9F\x98\x80", "😀"),
            (b"\xE2\x82x", "\u{FFFD}x"),
            (b"\xF4\x90\x80\x80", "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"),
            (b"\xEF\xBB\xBFx", "\u{FEFF}x"),
        ];
        for (input, want) in cases {
            assert_eq!(decode_utf8(input, false, false).unwrap(), ((*want).to_owned(), input.len()), "{input:?}");
        }
        assert_eq!(decode_utf8(b"\xFF", true, false), Err(TextError::Invalid));
        assert_eq!(decode_utf8(b"ok\xF0\x9F", true, false), Err(TextError::Invalid));
        // Replacements grow the output past the input's size.
        assert_eq!(decode_utf8(&[0xFF; 1000], false, false).unwrap().0, "\u{FFFD}".repeat(1000));
    }

    #[test]
    fn utf8_decoder_streams_partial_sequences() {
        assert_eq!(decode_utf8(b"a\xF0\x9F", false, true).unwrap(), ("a".to_owned(), 1));
        assert_eq!(decode_utf8(b"\xF0\x9F\x98\x80", false, true).unwrap(), ("😀".to_owned(), 4));
        // An invalid byte is not "incomplete": it is replaced even when streaming.
        assert_eq!(decode_utf8(b"a\xFF", false, true).unwrap(), ("a\u{FFFD}".to_owned(), 2));
        // fatal + stream: incomplete tail is fine.
        assert_eq!(decode_utf8(b"\xE2\x82", true, true).unwrap(), (String::new(), 0));
    }

    #[test]
    fn base64_round_trip_and_rfc4648_vectors() {
        let vectors = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (plain, enc) in vectors {
            assert_eq!(base64_encode(plain.as_bytes()).unwrap(), enc);
            assert_eq!(forgiving_base64_decode(enc.as_bytes()).unwrap(), plain.as_bytes());
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(forgiving_base64_decode(base64_encode(&all).unwrap().as_bytes()).unwrap(), all);
        // Exact sizes: no buffer is reallocated after its reservation.
        for n in 0..10 {
            let enc = base64_encode(&all[..n]).unwrap();
            assert_eq!(enc.len(), enc.capacity(), "{n}");
            let dec = forgiving_base64_decode(enc.trim_end_matches('=').as_bytes()).unwrap();
            assert_eq!((dec.len(), dec.capacity()), (n, n));
        }
        assert_eq!(latin1_string(&all).unwrap().capacity(), 256 + 128);
    }

    #[test]
    fn forgiving_base64_rules() {
        // Whitespace anywhere, missing padding, discarded low bits.
        assert_eq!(forgiving_base64_decode(b" Zm 9v\nYg ").unwrap(), b"foob");
        assert_eq!(forgiving_base64_decode(b"Zm9vYg").unwrap(), b"foob");
        assert_eq!(forgiving_base64_decode(b"YR").unwrap(), b"a");
        // Failures.
        for bad in [&b"Zm9vY"[..], b"Zm9v=", b"Zg===", b"Z===", b"Zm-9", b"Zm_9", b"=Zm9", b"Zm=9", b"\xC3\xA9"] {
            assert_eq!(forgiving_base64_decode(bad), Err(TextError::Invalid), "{bad:?}");
        }
        assert_eq!(forgiving_base64_decode(b"").unwrap(), b"");
        assert_eq!(forgiving_base64_decode(b"===="), Err(TextError::Invalid));
    }

    #[test]
    fn latin1_checks() {
        assert_eq!(latin1_bytes("aé\u{FF}").unwrap(), vec![b'a', 0xE9, 0xFF]);
        assert_eq!(latin1_bytes("\u{100}"), Err(TextError::Invalid));
        assert_eq!(latin1_bytes("😀"), Err(TextError::Invalid));
        assert_eq!(latin1_string(&[0x61, 0xE9, 0xFF]).unwrap(), "aé\u{FF}");
        assert_eq!(btoa("aé".as_bytes()).unwrap(), "Yek=");
        assert_eq!(btoa(b"a\xED\xA0\x80"), Err(TextError::Invalid), "a lone surrogate is not Latin-1");
        assert_eq!(atob(b"Yek=").unwrap(), "aé");
        assert_eq!(atob(b"Y"), Err(TextError::Invalid));
    }
}
