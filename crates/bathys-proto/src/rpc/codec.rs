// SPDX-License-Identifier: MIT
//! Line framing for the runtime protocol (§5.2): UTF-8 JSON, one object per line, at most
//! [`MAX_LINE_BYTES`] (1 MiB) per line, the terminating `\n` not counted.
//!
//! * [`encode_line`] / [`decode_line`]: one message ↔ one line.
//! * [`LineReader`]: blocking reader over any [`BufRead`] (the runtime and tests).
//! * [`LineSplitter`]: push-based splitter for async hosts (feed it whatever the pipe returned).
//!
//! An over-long line never makes either reader buffer more than the limit: the rest of the line
//! is skipped up to the next `\n`, and the reader reports [`CodecError::LineTooLong`] once for it,
//! after which reading continues with the next line. Whether to keep going is the caller's
//! decision (hostd treats it as a protocol violation and stops the sandbox).

use std::io::{self, BufRead, Write};

use serde::de::DeserializeOwned;
use serde::Serialize;

/// Maximum bytes per line, excluding the `\n` (§5.2: 1 MiB).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// A line nests at most this many arrays and objects, the envelope included (`{}` is depth 1,
/// §5.2). [`decode_line`] refuses a deeper line (a protocol violation from a runtime); `JSON.parse`
/// inside a plugin may nest deeper, but a value a plugin sends must fit.
pub const MAX_JSON_DEPTH: usize = 128;

/// The deepest nesting of arrays and objects in `text` (brackets inside strings do not count).
/// For text that is not JSON the result is only an upper bound of what a parser would reach.
pub fn json_nesting_depth(text: &[u8]) -> usize {
    let (mut depth, mut max, mut in_str, mut esc) = (0usize, 0usize, false, false);
    for &b in text {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'[' | b'{' => {
                depth += 1;
                max = max.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

/// Framing or decoding failure.
#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    /// A line (or an encoded message) exceeds the limit.
    #[error("line exceeds the {max}-byte limit")]
    LineTooLong {
        /// The limit that applied.
        max: usize,
    },
    /// The line is not UTF-8.
    #[error("line is not valid UTF-8")]
    NotUtf8,
    /// The line is UTF-8 but not a valid message.
    #[error("invalid message: {0}")]
    Json(#[from] serde_json::Error),
    /// Reading or writing failed.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Encode `msg` as one compact JSON line including the trailing `\n`.
///
/// Compact JSON never contains a raw newline (string newlines are escaped), so the result is
/// always exactly one line. Fails with [`CodecError::LineTooLong`] above [`MAX_LINE_BYTES`].
pub fn encode_line<T: Serialize + ?Sized>(msg: &T) -> Result<Vec<u8>, CodecError> {
    encode_line_with_limit(msg, MAX_LINE_BYTES)
}

/// [`encode_line`] with a custom limit.
pub fn encode_line_with_limit<T: Serialize + ?Sized>(msg: &T, max: usize) -> Result<Vec<u8>, CodecError> {
    let mut buf = serde_json::to_vec(msg)?;
    if buf.len() > max {
        return Err(CodecError::LineTooLong { max });
    }
    buf.push(b'\n');
    Ok(buf)
}

/// Encode `msg` and write it (one `write_all`, then `flush`).
pub fn write_message<W: Write + ?Sized, T: Serialize + ?Sized>(w: &mut W, msg: &T) -> Result<(), CodecError> {
    let line = encode_line(msg)?;
    w.write_all(&line)?;
    w.flush()?;
    Ok(())
}

/// Decode one line (with or without its trailing `\n`) into a message.
pub fn decode_line<T: DeserializeOwned>(line: &[u8]) -> Result<T, CodecError> {
    decode_line_with_limit(line, MAX_LINE_BYTES)
}

/// [`decode_line`] with a custom limit.
pub fn decode_line_with_limit<T: DeserializeOwned>(line: &[u8], max: usize) -> Result<T, CodecError> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    if line.len() > max {
        return Err(CodecError::LineTooLong { max });
    }
    let text = std::str::from_utf8(line).map_err(|_| CodecError::NotUtf8)?;
    // The depth rule is checked here, explicitly, rather than left to serde_json's built-in
    // recursion limit (which refuses 128 levels already): a line of exactly MAX_JSON_DEPTH levels
    // decodes, a deeper one is refused before parsing.
    let depth = json_nesting_depth(line);
    if depth > MAX_JSON_DEPTH {
        return Err(CodecError::Json(<serde_json::Error as serde::de::Error>::custom(format!(
            "line nests {depth} arrays and objects; at most {MAX_JSON_DEPTH} allowed"
        ))));
    }
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let v: T = serde::Deserialize::deserialize(&mut de)?;
    de.end()?;
    Ok(v)
}

/// Shared state of the two readers.
#[derive(Debug)]
struct Framer {
    max: usize,
    buf: Vec<u8>,
    /// Currently skipping the rest of an over-long line.
    skipping: bool,
}

enum Step {
    /// A complete line (without `\n`), or an over-long one that just ended.
    Line(Result<Vec<u8>, CodecError>),
    /// Need more input.
    More,
}

impl Framer {
    fn new(max: usize) -> Framer {
        Framer { max, buf: Vec::new(), skipping: false }
    }

    /// Consume from `input`; returns how many bytes were used and whether a line completed.
    fn feed(&mut self, input: &[u8]) -> (usize, Step) {
        match input.iter().position(|&b| b == b'\n') {
            Some(pos) => {
                let used = pos + 1;
                if self.skipping {
                    self.skipping = false;
                    return (used, Step::Line(Err(CodecError::LineTooLong { max: self.max })));
                }
                if self.buf.len() + pos > self.max {
                    self.buf.clear();
                    return (used, Step::Line(Err(CodecError::LineTooLong { max: self.max })));
                }
                self.buf.extend_from_slice(&input[..pos]);
                (used, Step::Line(Ok(std::mem::take(&mut self.buf))))
            }
            None => {
                if !self.skipping {
                    if self.buf.len() + input.len() > self.max {
                        self.buf = Vec::new();
                        self.skipping = true;
                    } else {
                        self.buf.extend_from_slice(input);
                    }
                }
                (input.len(), Step::More)
            }
        }
    }

    /// End of input: flush a final unterminated line.
    fn finish(&mut self) -> Option<Result<Vec<u8>, CodecError>> {
        if self.skipping {
            self.skipping = false;
            return Some(Err(CodecError::LineTooLong { max: self.max }));
        }
        if self.buf.is_empty() {
            None
        } else {
            Some(Ok(std::mem::take(&mut self.buf)))
        }
    }
}

/// Blocking line reader with the size limit.
#[derive(Debug)]
pub struct LineReader<R> {
    inner: R,
    framer: Framer,
}

impl<R: BufRead> LineReader<R> {
    /// Reader with the protocol limit ([`MAX_LINE_BYTES`]).
    pub fn new(inner: R) -> Self {
        Self::with_limit(inner, MAX_LINE_BYTES)
    }

    /// Reader with a custom limit.
    pub fn with_limit(inner: R, max: usize) -> Self {
        LineReader { inner, framer: Framer::new(max) }
    }

    /// Next line without its `\n`; `Ok(None)` at end of input. A final line without `\n` is
    /// returned as a line. Empty lines are returned as empty vectors.
    pub fn read_line(&mut self) -> Result<Option<Vec<u8>>, CodecError> {
        loop {
            let available = match self.inner.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            if available.is_empty() {
                return self.framer.finish().transpose();
            }
            let (used, step) = self.framer.feed(available);
            self.inner.consume(used);
            if let Step::Line(line) = step {
                return line.map(Some);
            }
        }
    }

    /// Next non-empty line decoded as `T`; `Ok(None)` at end of input.
    pub fn read_message<T: DeserializeOwned>(&mut self) -> Result<Option<T>, CodecError> {
        loop {
            match self.read_line()? {
                None => return Ok(None),
                Some(line) if line.iter().all(u8::is_ascii_whitespace) => continue,
                Some(line) => return decode_line_with_limit(&line, self.framer.max).map(Some),
            }
        }
    }

    /// The wrapped reader.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

/// Push-based line splitter with the size limit, for async readers.
///
/// ```
/// use bathys_proto::rpc::LineSplitter;
/// let mut s = LineSplitter::new();
/// s.push(b"{\"t\":\"re");
/// assert!(s.next_line().is_none());
/// s.push(b"ady\"}\n{\"t\":");
/// assert_eq!(s.next_line().unwrap().unwrap(), b"{\"t\":\"ready\"}");
/// assert!(s.next_line().is_none());
/// ```
#[derive(Debug)]
pub struct LineSplitter {
    framer: Framer,
    pending: Vec<u8>,
    pos: usize,
}

impl Default for LineSplitter {
    fn default() -> Self {
        Self::new()
    }
}

impl LineSplitter {
    /// Splitter with the protocol limit ([`MAX_LINE_BYTES`]).
    pub fn new() -> Self {
        Self::with_limit(MAX_LINE_BYTES)
    }

    /// Splitter with a custom limit.
    pub fn with_limit(max: usize) -> Self {
        LineSplitter { framer: Framer::new(max), pending: Vec::new(), pos: 0 }
    }

    /// Append bytes read from the stream. Drain [`LineSplitter::next_line`] until it returns
    /// `None` after every push: the limit bounds the partial line being assembled, not input
    /// that was pushed but never consumed.
    pub fn push(&mut self, bytes: &[u8]) {
        if self.pos > 0 {
            self.pending.drain(..self.pos);
            self.pos = 0;
        }
        self.pending.extend_from_slice(bytes);
    }

    /// The next complete line (without `\n`), if one is available. Over-long lines yield one
    /// [`CodecError::LineTooLong`] each.
    pub fn next_line(&mut self) -> Option<Result<Vec<u8>, CodecError>> {
        while self.pos < self.pending.len() {
            let (used, step) = self.framer.feed(&self.pending[self.pos..]);
            self.pos += used;
            if let Step::Line(line) = step {
                return Some(line);
            }
        }
        // Everything pushed so far is now owned by the framer (or skipped).
        self.pending.clear();
        self.pos = 0;
        None
    }

    /// End of stream: the final unterminated line, if any.
    pub fn finish(&mut self) -> Option<Result<Vec<u8>, CodecError>> {
        if let Some(line) = self.next_line() {
            return Some(line);
        }
        self.framer.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{HostToRuntime, RuntimeToHost};
    use std::io::{BufReader, Cursor};

    #[test]
    fn encode_is_one_compact_line() {
        let msg = RuntimeToHost::Log { level: crate::rpc::LogLevel::Info, msg: "a\nb".into() };
        let line = encode_line(&msg).unwrap();
        assert_eq!(line, b"{\"t\":\"log\",\"level\":\"info\",\"msg\":\"a\\nb\"}\n");
        assert_eq!(line.iter().filter(|&&b| b == b'\n').count(), 1);
        let back: RuntimeToHost = decode_line(&line).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn encode_limit_is_exact() {
        // {"t":"log","level":"info","msg":"<n x a>"} has 34 bytes of framing.
        let framing = encode_line(&RuntimeToHost::Log { level: crate::rpc::LogLevel::Info, msg: String::new() })
            .unwrap()
            .len()
            - 1;
        let fits = RuntimeToHost::Log { level: crate::rpc::LogLevel::Info, msg: "a".repeat(MAX_LINE_BYTES - framing) };
        assert_eq!(encode_line(&fits).unwrap().len(), MAX_LINE_BYTES + 1);
        let too_big =
            RuntimeToHost::Log { level: crate::rpc::LogLevel::Info, msg: "a".repeat(MAX_LINE_BYTES - framing + 1) };
        assert!(matches!(encode_line(&too_big), Err(CodecError::LineTooLong { max: MAX_LINE_BYTES })));
    }

    #[test]
    fn decode_limit_is_exact() {
        let mut ok = br#"{"t":"log","level":"info","msg":""#.to_vec();
        let pad = MAX_LINE_BYTES - ok.len() - 2;
        ok.extend(std::iter::repeat_n(b'a', pad));
        ok.extend_from_slice(b"\"}");
        assert_eq!(ok.len(), MAX_LINE_BYTES);
        assert!(decode_line::<RuntimeToHost>(&ok).is_ok());
        let mut with_nl = ok.clone();
        with_nl.push(b'\n');
        assert!(decode_line::<RuntimeToHost>(&with_nl).is_ok(), "newline is not counted");
        let mut too_long = ok.clone();
        too_long.insert(1, b' ');
        assert!(matches!(decode_line::<RuntimeToHost>(&too_long), Err(CodecError::LineTooLong { .. })));
    }

    #[test]
    fn decode_rejects_bad_input() {
        assert!(matches!(decode_line::<RuntimeToHost>(b"\xff\xfe"), Err(CodecError::NotUtf8)));
        assert!(matches!(decode_line::<RuntimeToHost>(b"{\"t\":\"nope\"}"), Err(CodecError::Json(_))));
        assert!(matches!(decode_line::<RuntimeToHost>(b"[1,2]"), Err(CodecError::Json(_))));
        assert!(matches!(decode_line::<RuntimeToHost>(b"{\"t\":\"ready\"} {\"t\":\"ready\"}"), Err(CodecError::Json(_))));
    }

    #[test]
    fn nesting_limit_is_128_levels_envelope_included() {
        // A `storage.set` call whose value nests to exactly `depth` levels in total.
        let call = |depth: usize| {
            let inner = depth - 2; // the envelope and `p`
            format!(
                "{{\"t\":\"call\",\"id\":1,\"m\":\"storage.set\",\"p\":{{\"key\":\"k\",\"value\":{}{}}}}}",
                "[".repeat(inner),
                "]".repeat(inner)
            )
        };
        assert_eq!(json_nesting_depth(call(128).as_bytes()), 128);
        assert!(decode_line::<RuntimeToHost>(call(128).as_bytes()).is_ok(), "128 levels decode");
        let err = decode_line::<RuntimeToHost>(call(129).as_bytes()).unwrap_err();
        assert!(err.to_string().contains("at most 128"), "{err}");
        assert!(decode_line::<RuntimeToHost>(call(1000).as_bytes()).is_err());
        // Brackets inside strings do not count; escaped quotes do not end a string.
        let s = format!("{{\"t\":\"log\",\"level\":\"info\",\"msg\":\"\\\"{}\"}}", "[".repeat(500));
        assert_eq!(json_nesting_depth(s.as_bytes()), 1);
        assert!(decode_line::<RuntimeToHost>(s.as_bytes()).is_ok());
        // serde_json's own limit stops at 127 levels; the explicit check is what decides.
        let raw = format!("{}{}", "[".repeat(128), "]".repeat(128));
        assert!(serde_json::from_str::<serde_json::Value>(&raw).is_err());
        assert!(decode_line::<serde_json::Value>(raw.as_bytes()).is_ok());
    }

    #[test]
    fn reader_splits_lines_and_recovers_after_overlong() {
        let mut input = Vec::new();
        input.extend_from_slice(b"{\"t\":\"ready\"}\n");
        input.extend(std::iter::repeat_n(b'x', 100));
        input.push(b'\n');
        input.extend_from_slice(b"\n{\"t\":\"timer.clear\",\"id\":3}\n{\"t\":\"ready\"}");
        // Tiny BufReader capacity forces many partial reads.
        let mut r = LineReader::with_limit(BufReader::with_capacity(7, Cursor::new(input)), 50);
        assert_eq!(r.read_line().unwrap().unwrap(), b"{\"t\":\"ready\"}");
        assert!(matches!(r.read_line(), Err(CodecError::LineTooLong { max: 50 })));
        assert_eq!(r.read_line().unwrap().unwrap(), b"");
        let m: RuntimeToHost = r.read_message().unwrap().unwrap();
        assert_eq!(m, RuntimeToHost::TimerClear { id: 3 });
        let m: RuntimeToHost = r.read_message().unwrap().unwrap();
        assert_eq!(m, RuntimeToHost::Ready);
        assert!(r.read_line().unwrap().is_none());
        assert!(r.read_line().unwrap().is_none());
    }

    #[test]
    fn reader_reports_overlong_final_line() {
        let input = vec![b'y'; 60];
        let mut r = LineReader::with_limit(Cursor::new(input), 50);
        assert!(matches!(r.read_line(), Err(CodecError::LineTooLong { .. })));
        assert!(r.read_line().unwrap().is_none());
    }

    #[test]
    fn line_exactly_at_limit_is_accepted() {
        let mut input = vec![b'z'; 50];
        input.push(b'\n');
        input.extend(vec![b'z'; 51]);
        input.push(b'\n');
        let mut r = LineReader::with_limit(BufReader::with_capacity(16, Cursor::new(input.clone())), 50);
        assert_eq!(r.read_line().unwrap().unwrap().len(), 50);
        assert!(matches!(r.read_line(), Err(CodecError::LineTooLong { .. })));

        let mut s = LineSplitter::with_limit(50);
        for chunk in input.chunks(9) {
            s.push(chunk);
        }
        assert_eq!(s.next_line().unwrap().unwrap().len(), 50);
        assert!(matches!(s.next_line(), Some(Err(CodecError::LineTooLong { .. }))));
        assert!(s.next_line().is_none());
        assert!(s.finish().is_none());
    }

    #[test]
    fn splitter_handles_arbitrary_chunking() {
        let msgs = vec![
            HostToRuntime::Timer { id: 1 },
            HostToRuntime::Shutdown,
            HostToRuntime::result_ok(9, serde_json::json!({"a": "é\n"})),
        ];
        let mut stream = Vec::new();
        for m in &msgs {
            stream.extend(encode_line(m).unwrap());
        }
        for chunk_size in [1, 2, 3, 5, 64, 4096] {
            let mut s = LineSplitter::new();
            let mut got = Vec::new();
            for chunk in stream.chunks(chunk_size) {
                s.push(chunk);
                while let Some(line) = s.next_line() {
                    got.push(decode_line::<HostToRuntime>(&line.unwrap()).unwrap());
                }
            }
            assert!(s.finish().is_none());
            assert_eq!(got, msgs, "chunk size {chunk_size}");
        }
    }

    #[test]
    fn splitter_never_buffers_more_than_limit() {
        let mut s = LineSplitter::with_limit(10);
        for _ in 0..1000 {
            s.push(&[b'q'; 100]);
            assert!(s.next_line().is_none());
            assert!(s.framer.buf.len() <= 10);
            assert!(s.pending.is_empty());
        }
        s.push(b"\nok\n");
        assert!(matches!(s.next_line(), Some(Err(CodecError::LineTooLong { .. }))));
        assert_eq!(s.next_line().unwrap().unwrap(), b"ok");
        s.push(b"tail");
        assert!(s.next_line().is_none());
        assert_eq!(s.finish().unwrap().unwrap(), b"tail");
    }

    #[test]
    fn write_message_writes_one_line() {
        let mut out = Vec::new();
        write_message(&mut out, &RuntimeToHost::Ready).unwrap();
        assert_eq!(out, b"{\"t\":\"ready\"}\n");
    }
}
