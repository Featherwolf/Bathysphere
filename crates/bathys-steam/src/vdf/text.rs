// SPDX-License-Identifier: GPL-2.0-or-later
//! Valve KeyValues (KV1) **text** format, as used by `libraryfolders.vdf`, `appmanifest_*.acf`,
//! `loginusers.vdf`, `localconfig.vdf` and `registry.vdf`.
//!
//! The parser accepts:
//! - quoted tokens with the escapes `\n \t \v \b \r \f \a \\ \? \" \'` (an unknown escape such as
//!   `\x` is kept verbatim, backslash included, which is what Steam does for Windows paths written
//!   without escaping);
//! - unquoted tokens (anything up to whitespace, `"`, `{` or `}`);
//! - `//` comments to the end of the line (outside quotes);
//! - conditionals such as `[$WIN32]` or `[!$X360||$OSX]` after a value or after a section key; they
//!   are kept on the [`Entry`] (never evaluated) so a round trip preserves them;
//! - `#include` / `#base` directives, which are kept as ordinary entries;
//! - a UTF-8 byte-order mark;
//! - several top-level entries.
//!
//! Duplicate keys are preserved in file order. Lookups ([`Object::get`] and friends) are ASCII
//! case-insensitive and return the first match, like Valve's `KeyValues::FindKey`.
//!
//! [`to_string`] writes Steam's own layout (tabs, every token quoted). It round-trips the tree:
//! `parse(&to_string(&obj)) == obj`. Comments and the original whitespace are not preserved.

use std::fmt::Write as _;
use std::str::FromStr;

/// Maximum nesting depth accepted by [`parse`]; deeper input is rejected rather than risking
/// unbounded memory use on hostile files.
pub const MAX_DEPTH: usize = 256;

/// A KeyValues value: either a string leaf or a nested object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A string leaf (`"key" "value"`).
    String(String),
    /// A nested section (`"key" { ... }`).
    Object(Object),
}

impl Value {
    /// The string if this is a leaf.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            Value::Object(_) => None,
        }
    }

    /// The object if this is a section.
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            Value::String(_) => None,
        }
    }

    /// Mutable access to the object if this is a section.
    pub fn as_object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Value::Object(o) => Some(o),
            Value::String(_) => None,
        }
    }

    /// True for a section.
    pub fn is_object(&self) -> bool {
        matches!(self, Value::Object(_))
    }

    /// Parse the leaf as `T` (after trimming whitespace). `None` for sections or parse failures.
    pub fn parse<T: FromStr>(&self) -> Option<T> {
        self.as_str().and_then(|s| s.trim().parse().ok())
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::String(s.to_owned())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::String(s)
    }
}

impl From<Object> for Value {
    fn from(o: Object) -> Self {
        Value::Object(o)
    }
}

/// One `key value` pair inside an [`Object`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The key, unescaped.
    pub key: String,
    /// The value.
    pub value: Value,
    /// A conditional such as `$WIN32` (without the brackets), if the file had one.
    pub condition: Option<String>,
}

/// An ordered list of entries. Duplicate keys are allowed and kept in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Object {
    entries: Vec<Entry>,
}

fn key_eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl Object {
    /// An empty object.
    pub fn new() -> Self {
        Self::default()
    }

    /// All entries in file order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Mutable access to all entries.
    pub fn entries_mut(&mut self) -> &mut Vec<Entry> {
        &mut self.entries
    }

    /// Iterate `(key, value)` pairs in file order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.iter().map(|e| (e.key.as_str(), &e.value))
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True if there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// First value whose key matches `key` (ASCII case-insensitive).
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|e| key_eq(&e.key, key)).map(|e| &e.value)
    }

    /// Mutable access to the first value whose key matches.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.entries.iter_mut().find(|e| key_eq(&e.key, key)).map(|e| &mut e.value)
    }

    /// All values whose key matches, in file order.
    pub fn get_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.entries.iter().filter(move |e| key_eq(&e.key, key)).map(|e| &e.value)
    }

    /// First string leaf under `key`.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.entries.iter().filter(|e| key_eq(&e.key, key)).find_map(|e| e.value.as_str())
    }

    /// First section under `key`.
    pub fn get_object(&self, key: &str) -> Option<&Object> {
        self.entries.iter().filter(|e| key_eq(&e.key, key)).find_map(|e| e.value.as_object())
    }

    /// First string leaf under `key`, parsed as `T` (whitespace trimmed).
    pub fn get_parsed<T: FromStr>(&self, key: &str) -> Option<T> {
        self.get_str(key).and_then(|s| s.trim().parse().ok())
    }

    /// Follow a path of section keys, e.g. `["UserLocalConfigStore", "Software", "Valve"]`.
    /// Each step takes the first *section* with that key, so a string leaf sharing a key with a
    /// section does not hide the section. The final step may be a leaf.
    pub fn path(&self, path: &[&str]) -> Option<&Value> {
        let (last, init) = path.split_last()?;
        let mut cur = self;
        for k in init {
            cur = cur.get_object(k)?;
        }
        cur.get(last)
    }

    /// [`Object::path`] that must end in a section.
    pub fn path_object(&self, path: &[&str]) -> Option<&Object> {
        let mut cur = self;
        for k in path {
            cur = cur.get_object(k)?;
        }
        Some(cur)
    }

    /// Append an entry (keeps any existing entry with the same key).
    pub fn push(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        self.entries.push(Entry { key: key.into(), value: value.into(), condition: None });
    }

    /// Replace the first entry with this key, or append one.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        let key = key.into();
        let value = value.into();
        match self.entries.iter_mut().find(|e| key_eq(&e.key, &key)) {
            Some(e) => e.value = value,
            None => self.entries.push(Entry { key, value, condition: None }),
        }
    }

    /// Remove every entry with this key; returns how many were removed.
    pub fn remove(&mut self, key: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| !key_eq(&e.key, key));
        before - self.entries.len()
    }
}

/// A syntax error with a 1-based position.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("VDF syntax error at line {line}, column {column}: {message}")]
pub struct ParseError {
    /// 1-based line.
    pub line: usize,
    /// 1-based column (in characters).
    pub column: usize,
    /// What went wrong.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Str(String),
    Open,
    Close,
    Cond(String),
}

struct Lexer<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    line: usize,
    column: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        Self { chars: src.chars().peekable(), line: 1, column: 1 }
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.chars.next()?;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(c)
    }

    fn err(&self, message: impl Into<String>) -> ParseError {
        ParseError { line: self.line, column: self.column, message: message.into() }
    }

    /// Skip whitespace and `//` comments. A lone `/` is a token character.
    fn skip_trivia(&mut self) {
        loop {
            match self.chars.peek() {
                Some(c) if c.is_whitespace() => {
                    self.bump();
                }
                Some('/') => {
                    let mut look = self.chars.clone();
                    look.next();
                    if look.peek() == Some(&'/') {
                        while let Some(c) = self.bump() {
                            if c == '\n' {
                                break;
                            }
                        }
                    } else {
                        return;
                    }
                }
                _ => return,
            }
        }
    }

    /// Next token with the position where it starts.
    fn next(&mut self) -> Result<Option<(Tok, usize, usize)>, ParseError> {
        self.skip_trivia();
        let (line, column) = (self.line, self.column);
        let Some(&c) = self.chars.peek() else { return Ok(None) };
        let tok = match c {
            '{' => {
                self.bump();
                Tok::Open
            }
            '}' => {
                self.bump();
                Tok::Close
            }
            '"' => {
                self.bump();
                let mut s = String::new();
                loop {
                    match self.bump() {
                        None => {
                            return Err(ParseError {
                                line,
                                column,
                                message: "unterminated quoted string".into(),
                            })
                        }
                        Some('"') => break,
                        Some('\\') => match self.chars.peek().copied() {
                            Some(e) => {
                                let mapped = match e {
                                    'n' => Some('\n'),
                                    't' => Some('\t'),
                                    'v' => Some('\u{0b}'),
                                    'b' => Some('\u{08}'),
                                    'r' => Some('\r'),
                                    'f' => Some('\u{0c}'),
                                    'a' => Some('\u{07}'),
                                    '\\' => Some('\\'),
                                    '?' => Some('?'),
                                    '"' => Some('"'),
                                    '\'' => Some('\''),
                                    _ => None,
                                };
                                match mapped {
                                    Some(m) => {
                                        self.bump();
                                        s.push(m);
                                    }
                                    None => s.push('\\'),
                                }
                            }
                            None => s.push('\\'),
                        },
                        Some(ch) => s.push(ch),
                    }
                }
                Tok::Str(s)
            }
            '[' => {
                self.bump();
                let mut s = String::new();
                loop {
                    match self.bump() {
                        None | Some('\n') => {
                            return Err(ParseError {
                                line,
                                column,
                                message: "unterminated conditional".into(),
                            })
                        }
                        Some(']') => break,
                        Some(ch) => s.push(ch),
                    }
                }
                Tok::Cond(s.trim().to_owned())
            }
            _ => {
                let mut s = String::new();
                while let Some(&ch) = self.chars.peek() {
                    if ch.is_whitespace() || ch == '"' || ch == '{' || ch == '}' {
                        break;
                    }
                    s.push(ch);
                    self.bump();
                }
                Tok::Str(s)
            }
        };
        Ok(Some((tok, line, column)))
    }
}

/// Parse KeyValues text into the root [`Object`] (which holds the top-level entries; for a
/// normal Steam file that is one entry such as `"libraryfolders" { ... }`).
pub fn parse(src: &str) -> Result<Object, ParseError> {
    let mut lx = Lexer::new(src);
    // Stack of (key, condition, object being filled). The root has an empty key.
    let mut stack: Vec<(String, Option<String>, Object)> = vec![(String::new(), None, Object::new())];
    // A token we read ahead and must process next.
    let mut pending: Option<(Tok, usize, usize)> = None;

    loop {
        let next = match pending.take() {
            Some(t) => Some(t),
            None => lx.next()?,
        };
        let Some((tok, line, column)) = next else { break };
        match tok {
            Tok::Close => {
                if stack.len() == 1 {
                    return Err(ParseError { line, column, message: "unmatched '}'".into() });
                }
                let (key, condition, obj) = stack.pop().expect("checked len");
                let parent = &mut stack.last_mut().expect("root stays").2;
                parent.entries.push(Entry { key, value: Value::Object(obj), condition });
            }
            Tok::Open => {
                return Err(ParseError { line, column, message: "'{' without a key".into() });
            }
            Tok::Cond(_) => {
                return Err(ParseError { line, column, message: "conditional without a key".into() });
            }
            Tok::Str(key) => {
                // Value, section, or conditional-then-section.
                let mut condition = None;
                let mut after = lx.next()?;
                if let Some((Tok::Cond(c), _, _)) = &after {
                    condition = Some(c.clone());
                    after = lx.next()?;
                }
                match after {
                    None => {
                        return Err(ParseError {
                            line,
                            column,
                            message: format!("key {key:?} has no value (unexpected end of file)"),
                        })
                    }
                    Some((Tok::Open, l, c)) => {
                        if stack.len() > MAX_DEPTH {
                            return Err(ParseError { line: l, column: c, message: "nesting too deep".into() });
                        }
                        stack.push((key, condition, Object::new()));
                    }
                    Some((Tok::Str(value), l, c)) => {
                        if condition.is_some() {
                            return Err(ParseError {
                                line: l,
                                column: c,
                                message: "conditional must follow the value, not the key".into(),
                            });
                        }
                        // Optional conditional after the value.
                        let look = lx.next()?;
                        match look {
                            Some((Tok::Cond(cnd), _, _)) => condition = Some(cnd),
                            other => pending = other,
                        }
                        let parent = &mut stack.last_mut().expect("root stays").2;
                        parent.entries.push(Entry { key, value: Value::String(value), condition });
                    }
                    Some((Tok::Close, l, c)) | Some((Tok::Cond(_), l, c)) => {
                        return Err(ParseError {
                            line: l,
                            column: c,
                            message: format!("key {key:?} has no value"),
                        })
                    }
                }
            }
        }
    }

    if stack.len() != 1 {
        let (key, _, _) = stack.last().expect("non-empty");
        return Err(lx.err(format!("section {key:?} is not closed (unexpected end of file)")));
    }
    Ok(stack.pop().expect("root").2)
}

fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{0b}' => out.push_str("\\v"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\u{07}' => out.push_str("\\a"),
            c => out.push(c),
        }
    }
}

fn write_object(out: &mut String, obj: &Object, depth: usize) {
    for e in &obj.entries {
        for _ in 0..depth {
            out.push('\t');
        }
        out.push('"');
        escape_into(out, &e.key);
        out.push('"');
        match &e.value {
            Value::String(v) => {
                out.push_str("\t\t\"");
                escape_into(out, v);
                out.push('"');
                if let Some(c) = &e.condition {
                    let _ = write!(out, " [{c}]");
                }
                out.push('\n');
            }
            Value::Object(o) => {
                if let Some(c) = &e.condition {
                    let _ = write!(out, " [{c}]");
                }
                out.push('\n');
                for _ in 0..depth {
                    out.push('\t');
                }
                out.push_str("{\n");
                write_object(out, o, depth + 1);
                for _ in 0..depth {
                    out.push('\t');
                }
                out.push_str("}\n");
            }
        }
    }
}

/// Serialize in Steam's layout: tab indentation, every key and value quoted and escaped.
pub fn to_string(root: &Object) -> String {
    let mut out = String::new();
    write_object(&mut out, root, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_nested() {
        let src = "\"a\"\n{\n\t\"b\"\t\t\"1\"\n\t\"c\"\n\t{\n\t\t\"d\" \"x y\"\n\t}\n}\n";
        let root = parse(src).unwrap();
        let a = root.get_object("A").unwrap();
        assert_eq!(a.get_parsed::<u32>("b"), Some(1));
        assert_eq!(root.path(&["a", "c", "d"]).and_then(Value::as_str), Some("x y"));
        assert_eq!(parse(&to_string(&root)).unwrap(), root);
    }

    #[test]
    fn unquoted_and_same_line_braces() {
        let root = parse("root{ key value other \"q\" sub{x y}}").unwrap();
        let r = root.get_object("root").unwrap();
        assert_eq!(r.get_str("key"), Some("value"));
        assert_eq!(r.get_str("other"), Some("q"));
        assert_eq!(r.path(&["sub", "x"]).and_then(Value::as_str), Some("y"));
    }

    #[test]
    fn errors_have_positions() {
        let e = parse("\"a\"\n{\n\"b\" \"c\n").unwrap_err();
        assert_eq!(e.line, 3);
        assert!(e.message.contains("unterminated"));
        let e = parse("}").unwrap_err();
        assert!(e.message.contains("unmatched"));
        let e = parse("\"a\" {").unwrap_err();
        assert!(e.message.contains("not closed"));
        let e = parse("\"a\"").unwrap_err();
        assert!(e.message.contains("no value"));
    }
}
