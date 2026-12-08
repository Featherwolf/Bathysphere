// SPDX-License-Identifier: MIT
//! Plugin CSS (§6.9) and the value check it shares with inline styles and SVG attributes (§6.8
//! rule 7).
//!
//! A CSS Syntax Level 3 tokenizer and component-value parser, written for these checks, reads
//! every stylesheet and value. Only what the checks understood is written again, by a writer whose
//! output tokenizes back to the same tokens: it decodes nothing the plugin escaped into its own
//! escapes, and puts a comment between two tokens that would otherwise merge (CSS Syntax's
//! serialisation table). [`check_css`] keeps style rules, `@keyframes`, `@media`, `@supports` and
//! `@layer`, flattens nesting, anchors every complex selector at `:scope`, prefixes ids, keyframe
//! and layer names, and wraps the sheet in `@scope` for the plugin's mounts, with its keyframes
//! outside.

use std::collections::HashSet;
use std::fmt::Write;

use super::elements::{id_prefix, is_id, Host};
use super::{classify_image, is_data_ref, ImgRef, MAX_IMAGE_DATA_BYTES};
use crate::rules::{is_base64, is_image_path};

/// Maximum size of one stylesheet (§6.9 rule 4).
pub const MAX_SHEET_BYTES: usize = 256 * 1024;
/// Maximum size of a plugin's checked CSS (its `ui.styles` set and its trees' `style` elements).
pub const MAX_PLUGIN_CSS_BYTES: usize = 512 * 1024;
/// Maximum number of rules in a plugin's checked CSS.
pub const MAX_PLUGIN_CSS_RULES: usize = 10_000;
/// Maximum compound selectors in a complex selector (a nested rule's counted with its parents').
pub const MAX_COMPOUNDS: usize = 32;
/// Maximum nesting of functional pseudo-classes (after nesting is flattened).
pub const MAX_PSEUDO_NESTING: usize = 4;
/// Blocks and functions nested deeper are not understood: their declaration or rule is dropped.
const MAX_BLOCK_NESTING: usize = 32;

/// Declarations of these properties are dropped (§6.8 rule 7).
pub const DROPPED_PROPERTIES: &[&str] = &["-webkit-text-security", "view-transition-name", "will-change"];
/// The at-rules a stylesheet keeps (§6.9 rule 2); every other is dropped.
pub const AT_RULES: &[&str] = &["keyframes", "media", "supports", "layer"];
/// Functions whose image arguments must be a `url()` or a string hostd rewrites (§6.8 rule 7),
/// with `src()` (one string, as `url()`).
const IMAGE_FUNCTIONS: &[&str] = &["image-set", "-webkit-image-set", "cross-fade", "-webkit-cross-fade", "image"];
/// Idents of `animation` and `animation-name` that are not keyframe names.
const ANIMATION_KEYWORDS: &[&str] = &[
    "none",
    "initial",
    "inherit",
    "unset",
    "revert",
    "revert-layer",
    "auto",
    "ease",
    "ease-in",
    "ease-out",
    "ease-in-out",
    "linear",
    "step-start",
    "step-end",
    "infinite",
    "normal",
    "reverse",
    "alternate",
    "alternate-reverse",
    "forwards",
    "backwards",
    "both",
    "running",
    "paused",
];
/// The pseudo-classes selectors may use (with the legacy one-colon pseudo-elements). Others are
/// not understood, and drop their selector.
pub const PSEUDO_CLASSES: &[&str] = &[
    "active",
    "after",
    "before",
    "checked",
    "default",
    "defined",
    "disabled",
    "empty",
    "enabled",
    "first-child",
    "first-letter",
    "first-line",
    "first-of-type",
    "focus",
    "focus-visible",
    "focus-within",
    "fullscreen",
    "hover",
    "in-range",
    "indeterminate",
    "invalid",
    "last-child",
    "last-of-type",
    "modal",
    "only-child",
    "only-of-type",
    "open",
    "optional",
    "out-of-range",
    "placeholder-shown",
    "popover-open",
    "read-only",
    "read-write",
    "required",
    "user-invalid",
    "user-valid",
    "valid",
];
/// The pseudo-elements selectors may use.
pub const PSEUDO_ELEMENTS: &[&str] = &[
    "after",
    "before",
    "first-letter",
    "first-line",
    "marker",
    "placeholder",
    "selection",
    "-webkit-scrollbar",
    "-webkit-scrollbar-button",
    "-webkit-scrollbar-corner",
    "-webkit-scrollbar-thumb",
    "-webkit-scrollbar-track",
    "-webkit-scrollbar-track-piece",
];

// ---------------------------------------------------------------------------------------------
// Tokenizer (CSS Syntax Level 3, §4)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum T {
    Ident(String),
    Func(String),
    At(String),
    /// A hash token's name, and whether it is an id (its name would start an ident).
    Hash(String, bool),
    Str(String),
    Url(String),
    /// Numbers keep their text as written ("repr").
    Num(String),
    Pct(String),
    Dim(String, String),
    Delim(char),
    Ws,
    Colon,
    Semi,
    Comma,
    Open(char),
    Close(char),
    /// A bad string or URL, `<!--` or `-->`: never kept.
    Bad,
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c >= '\u{80}'
}

fn name_char(c: char) -> bool {
    name_start(c) || c.is_ascii_digit() || c == '-'
}

fn escape(a: char, b: char) -> bool {
    a == '\\' && b != '\n'
}

/// The input, with `'\0'` read past its end (the preprocessing replaced every real NUL).
struct Lexer {
    s: Vec<char>,
    i: usize,
}

impl Lexer {
    fn at(&self, k: usize) -> char {
        self.s.get(self.i + k).copied().unwrap_or('\0')
    }

    fn eof(&self) -> bool {
        self.i >= self.s.len()
    }

    fn ident_at(&self, k: usize) -> bool {
        let (a, b, c) = (self.at(k), self.at(k + 1), self.at(k + 2));
        match a {
            '-' => name_start(b) || b == '-' || escape(b, c),
            '\\' => escape(a, b),
            a => name_start(a),
        }
    }

    fn number_at(&self) -> bool {
        let (a, b, c) = (self.at(0), self.at(1), self.at(2));
        match a {
            '+' | '-' => b.is_ascii_digit() || (b == '.' && c.is_ascii_digit()),
            '.' => b.is_ascii_digit(),
            a => a.is_ascii_digit(),
        }
    }

    fn next(&mut self) -> Option<T> {
        while self.at(0) == '/' && self.at(1) == '*' {
            self.i += 2;
            while !self.eof() && !(self.at(0) == '*' && self.at(1) == '/') {
                self.i += 1;
            }
            self.i = (self.i + 2).min(self.s.len());
        }
        if self.eof() {
            return None;
        }
        let c = self.at(0);
        Some(match c {
            c if is_ws(c) => {
                while is_ws(self.at(0)) {
                    self.i += 1;
                }
                T::Ws
            }
            '"' | '\'' => {
                self.i += 1;
                self.string(c)
            }
            '#' if name_char(self.at(1)) || escape(self.at(1), self.at(2)) => {
                self.i += 1;
                let id = self.ident_at(0);
                T::Hash(self.name(), id)
            }
            '+' | '-' | '.' if self.number_at() => self.numeric(),
            '-' if self.at(1) == '-' && self.at(2) == '>' => {
                self.i += 3;
                T::Bad
            }
            '<' if self.at(1) == '!' && self.at(2) == '-' && self.at(3) == '-' => {
                self.i += 4;
                T::Bad
            }
            '@' if self.ident_at(1) => {
                self.i += 1;
                T::At(self.name())
            }
            c if c.is_ascii_digit() => self.numeric(),
            _ if self.ident_at(0) => self.ident_like(),
            c => {
                self.i += 1;
                match c {
                    '(' | '[' | '{' => T::Open(c),
                    ')' | ']' | '}' => T::Close(c),
                    ':' => T::Colon,
                    ';' => T::Semi,
                    ',' => T::Comma,
                    c => T::Delim(c),
                }
            }
        })
    }

    fn string(&mut self, q: char) -> T {
        let mut out = String::new();
        loop {
            if self.eof() {
                return T::Str(out);
            }
            let c = self.at(0);
            self.i += 1;
            match c {
                c if c == q => return T::Str(out),
                '\n' => {
                    self.i -= 1;
                    return T::Bad;
                }
                '\\' if self.at(0) == '\n' => self.i += 1,
                '\\' if !self.eof() => out.push(self.escaped()),
                '\\' => {}
                c => out.push(c),
            }
        }
    }

    /// After a `\`: the code point it escapes.
    fn escaped(&mut self) -> char {
        if self.eof() {
            return '\u{FFFD}';
        }
        let c = self.at(0);
        self.i += 1;
        let Some(mut v) = c.to_digit(16) else { return c };
        for _ in 0..5 {
            let Some(d) = self.at(0).to_digit(16) else { break };
            v = v * 16 + d;
            self.i += 1;
        }
        if is_ws(self.at(0)) {
            self.i += 1;
        }
        char::from_u32(v).filter(|_| v != 0).unwrap_or('\u{FFFD}')
    }

    fn name(&mut self) -> String {
        let mut out = String::new();
        loop {
            let c = self.at(0);
            if name_char(c) {
                out.push(c);
                self.i += 1;
            } else if escape(c, self.at(1)) {
                self.i += 1;
                out.push(self.escaped());
            } else {
                return out;
            }
        }
    }

    fn digits(&mut self) {
        while self.at(0).is_ascii_digit() {
            self.i += 1;
        }
    }

    fn numeric(&mut self) -> T {
        let start = self.i;
        if matches!(self.at(0), '+' | '-') {
            self.i += 1;
        }
        self.digits();
        if self.at(0) == '.' && self.at(1).is_ascii_digit() {
            self.i += 1;
            self.digits();
        }
        let (e, s, d) = (self.at(0), self.at(1), self.at(2));
        if matches!(e, 'e' | 'E') && (s.is_ascii_digit() || (matches!(s, '+' | '-') && d.is_ascii_digit())) {
            self.i += 2;
            self.digits();
        }
        let repr: String = self.s[start..self.i].iter().collect();
        if self.ident_at(0) {
            T::Dim(repr, self.name())
        } else if self.at(0) == '%' {
            self.i += 1;
            T::Pct(repr)
        } else {
            T::Num(repr)
        }
    }

    fn ident_like(&mut self) -> T {
        let n = self.name();
        if self.at(0) != '(' {
            return T::Ident(n);
        }
        self.i += 1;
        if !n.eq_ignore_ascii_case("url") {
            return T::Func(n);
        }
        while is_ws(self.at(0)) && is_ws(self.at(1)) {
            self.i += 1;
        }
        let quote = |c| c == '"' || c == '\'';
        if quote(self.at(0)) || (is_ws(self.at(0)) && quote(self.at(1))) {
            return T::Func(n);
        }
        while is_ws(self.at(0)) {
            self.i += 1;
        }
        let mut out = String::new();
        loop {
            if self.eof() {
                return T::Url(out);
            }
            let c = self.at(0);
            self.i += 1;
            match c {
                ')' => return T::Url(out),
                c if is_ws(c) => {
                    while is_ws(self.at(0)) {
                        self.i += 1;
                    }
                    if self.eof() || self.at(0) == ')' {
                        self.i = (self.i + 1).min(self.s.len());
                        return T::Url(out);
                    }
                    return self.bad_url();
                }
                '\\' if escape(c, self.at(0)) => out.push(self.escaped()),
                '"' | '\'' | '(' | '\\' | '\0'..='\u{8}' | '\u{b}' | '\u{e}'..='\u{1f}' | '\u{7f}' => return self.bad_url(),
                c => out.push(c),
            }
        }
    }

    fn bad_url(&mut self) -> T {
        while !self.eof() {
            let c = self.at(0);
            self.i += 1;
            if c == ')' {
                break;
            }
            if escape(c, self.at(0)) {
                self.escaped();
            }
        }
        T::Bad
    }
}

fn tokenize(src: &str) -> Vec<T> {
    let s = src
        .replace("\r\n", "\n")
        .chars()
        .map(|c| {
            if c == '\r' || c == '\x0c' {
                '\n'
            } else if c == '\0' {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect();
    let mut l = Lexer { s, i: 0 };
    std::iter::from_fn(|| l.next()).collect()
}

// ---------------------------------------------------------------------------------------------
// Component values and the writer
// ---------------------------------------------------------------------------------------------

/// A component value: a token, a `(`, `[` or `{` block, or a function with its arguments.
#[derive(Debug, Clone, PartialEq)]
enum Cv {
    T(T),
    Block(char, Vec<Cv>),
    Func(String, Vec<Cv>),
}

fn closer(c: char) -> char {
    match c {
        '(' => ')',
        '[' => ']',
        _ => '}',
    }
}

fn parse(src: &str) -> Vec<Cv> {
    cvs(&mut tokenize(src).into_iter(), None, 0)
}

fn cvs(it: &mut std::vec::IntoIter<T>, close: Option<char>, depth: usize) -> Vec<Cv> {
    let mut out = Vec::new();
    while let Some(t) = it.next() {
        let end = match t {
            T::Close(c) if Some(c) == close => return out,
            T::Open(c) => closer(c),
            T::Func(_) => ')',
            // Whitespace on both sides of a comment is one.
            T::Ws if out.last() == Some(&Cv::T(T::Ws)) => continue,
            t => {
                out.push(Cv::T(t));
                continue;
            }
        };
        if depth >= MAX_BLOCK_NESTING {
            let mut want = vec![end];
            for t in it.by_ref() {
                match t {
                    T::Open(c) => want.push(closer(c)),
                    T::Func(_) => want.push(')'),
                    T::Close(c) if want.last() == Some(&c) => {
                        want.pop();
                        if want.is_empty() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            out.push(Cv::T(T::Bad));
            continue;
        }
        let inner = cvs(it, Some(end), depth + 1);
        out.push(match t {
            T::Func(n) => Cv::Func(n, inner),
            T::Open(c) => Cv::Block(c, inner),
            _ => unreachable!("only blocks and functions open"),
        });
    }
    out
}

fn trim(mut cvs: &[Cv]) -> &[Cv] {
    while let [Cv::T(T::Ws), rest @ ..] = cvs {
        cvs = rest;
    }
    while let [rest @ .., Cv::T(T::Ws)] = cvs {
        cvs = rest;
    }
    cvs
}

fn hex(out: &mut String, c: char) {
    let _ = write!(out, "\\{:x} ", c as u32);
}

/// An ident, or a name (not `start`: a hash that is not an id), escaped to tokenize back to itself.
fn ident(out: &mut String, s: &str, start: bool) {
    if start && s == "-" {
        out.push_str("\\-");
        return;
    }
    let dash = start && s.starts_with('-');
    for (i, c) in s.chars().enumerate() {
        match c {
            '\0' => out.push('\u{FFFD}'),
            '\u{1}'..='\u{1f}' | '\u{7f}' => hex(out, c),
            '0'..='9' if start && (i == 0 || (i == 1 && dash)) => hex(out, c),
            c if name_char(c) => out.push(c),
            c => {
                out.push('\\');
                out.push(c);
            }
        }
    }
}

fn string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '\0' => out.push('\u{FFFD}'),
            '\u{1}'..='\u{1f}' | '\u{7f}' => hex(out, c),
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn token(out: &mut String, t: &T) {
    match t {
        T::Ident(s) => ident(out, s, true),
        T::Func(s) => {
            ident(out, s, true);
            out.push('(');
        }
        T::At(s) => {
            out.push('@');
            ident(out, s, true);
        }
        T::Hash(s, id) => {
            out.push('#');
            ident(out, s, *id);
        }
        T::Str(s) => string(out, s),
        T::Url(s) => {
            out.push_str("url(");
            string(out, s);
            out.push(')');
        }
        T::Num(r) => out.push_str(r),
        T::Pct(r) => {
            out.push_str(r);
            out.push('%');
        }
        T::Dim(r, u) => {
            out.push_str(r);
            // A unit that reads as an exponent (`e5`, `e-5`) starts with an escape.
            let rest = &u[u.chars().next().map_or(0, char::len_utf8)..];
            let digit = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
            if u.starts_with(['e', 'E']) && (digit(rest) || rest.strip_prefix('-').is_some_and(digit)) {
                hex(out, u.chars().next().unwrap_or('e'));
                ident(out, rest, false);
            } else {
                ident(out, u, true);
            }
        }
        T::Delim(c) | T::Open(c) | T::Close(c) => out.push(*c),
        T::Ws => out.push(' '),
        T::Colon => out.push(':'),
        T::Semi => out.push(';'),
        T::Comma => out.push(','),
        T::Bad => {}
    }
}

/// Would `a` followed by `b` tokenize as something else?
fn glue(a: &T, b: &Cv) -> bool {
    use T::*;
    let word = matches!(b, Cv::Func(..) | Cv::T(Ident(_) | Url(_) | Num(_) | Pct(_) | Dim(..) | Delim('-')));
    let number = matches!(b, Cv::T(Num(_) | Pct(_) | Dim(..)));
    match a {
        Ident(s) => word || matches!(b, Cv::Block('(', _)) || (s == "--" && *b == Cv::T(Delim('>'))),
        At(_) | Hash(..) | Dim(..) | Delim('#' | '-') => word,
        Num(_) => (word && *b != Cv::T(Delim('-'))) || *b == Cv::T(Delim('%')),
        Delim('@') => matches!(b, Cv::Func(..) | Cv::T(Ident(_) | Url(_) | Delim('-'))),
        Delim('.' | '+') => number,
        Delim('/') => *b == Cv::T(Delim('*')),
        Delim('<') => *b == Cv::T(Delim('!')),
        _ => false,
    }
}

fn write(out: &mut String, cvs: &[Cv]) {
    let mut prev: Option<&T> = None;
    for cv in cvs {
        if prev.is_some_and(|p| glue(p, cv)) {
            out.push_str("/**/");
        }
        prev = None;
        match cv {
            Cv::T(t) => {
                token(out, t);
                prev = Some(t);
            }
            Cv::Block(c, inner) => {
                out.push(*c);
                write(out, inner);
                out.push(closer(*c));
            }
            Cv::Func(n, inner) => {
                ident(out, n, true);
                out.push('(');
                write(out, inner);
                out.push(')');
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Values (§6.8 rule 7)
// ---------------------------------------------------------------------------------------------

/// Is `s` a `data:` URL within `image.src`'s rules (§6.2)?
pub(crate) fn is_data_image(s: &str) -> bool {
    s.len() <= MAX_IMAGE_DATA_BYTES
        && ["png", "jpeg", "webp"].iter().any(|m| {
            s.strip_prefix("data:image/").and_then(|r| r.strip_prefix(m)).and_then(|r| r.strip_prefix(";base64,")).is_some_and(is_base64)
        })
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Plain,
    /// Inside an image function: strings are URLs, and no function but `url()` and `src()`.
    Image,
    /// `animation` and `animation-name`: names take the prefix, and no function but the timing ones.
    Anim,
}

/// Rule 7's check of values, with what their URLs may become.
pub(crate) struct Values<'a> {
    pub prefix: &'a str,
    pub host: &'a mut dyn Host,
    /// The ids `url(#id)` may name: in an element tree, its own; `None` in a stylesheet (any id).
    pub ids: Option<&'a HashSet<String>>,
}

impl Values<'_> {
    /// One inline style value or SVG attribute value of property or attribute `prop` (lowercase,
    /// or a custom property): what to deliver, or `None` to drop it. A value the check does not
    /// change is delivered as written.
    pub fn inline(&mut self, prop: &str, raw: &str) -> Option<String> {
        if raw.contains(['\\', '@', '<', '>', '{', '}']) {
            return None;
        }
        let cvs = parse(raw);
        let out = self.value(prop, &cvs)?;
        Some(if out == cvs {
            raw.to_owned()
        } else {
            let mut s = String::new();
            write(&mut s, &out);
            s
        })
    }

    fn value(&mut self, prop: &str, cvs: &[Cv]) -> Option<Vec<Cv>> {
        if DROPPED_PROPERTIES.contains(&prop) {
            return None;
        }
        self.cvs(cvs, if prop == "animation" || prop == "animation-name" { Mode::Anim } else { Mode::Plain })
    }

    fn cvs(&mut self, cvs: &[Cv], mode: Mode) -> Option<Vec<Cv>> {
        cvs.iter().map(|cv| self.cv(cv, mode)).collect()
    }

    fn cv(&mut self, cv: &Cv, mode: Mode) -> Option<Cv> {
        let prefix = self.prefix;
        let prefixed = |s: &str| format!("{prefix}{s}");
        Some(match cv {
            Cv::T(T::Url(u)) => url(self.url(u)?),
            Cv::T(T::Bad | T::Delim('\\') | T::Semi | T::At(_) | T::Open(_) | T::Close(_)) | Cv::Block('{', _) => return None,
            Cv::T(T::Ident(s)) if s.eq_ignore_ascii_case("base-select") => return None,
            Cv::T(T::Ident(s)) if mode == Mode::Anim && !ANIMATION_KEYWORDS.contains(&s.to_ascii_lowercase().as_str()) => {
                Cv::T(T::Ident(prefixed(s)))
            }
            Cv::T(T::Str(s)) if mode == Mode::Anim => Cv::T(T::Str(prefixed(s))),
            Cv::T(T::Str(s)) if mode == Mode::Image => Cv::T(T::Str(self.url(s)?)),
            Cv::T(t) => Cv::T(t.clone()),
            Cv::Block(c, inner) => Cv::Block(*c, self.cvs(inner, mode)?),
            Cv::Func(name, args) => {
                let n = name.to_ascii_lowercase();
                match n.as_str() {
                    "url" | "src" => match trim(args) {
                        [Cv::T(T::Str(u))] => Cv::Func(n, vec![Cv::T(T::Str(self.url(u)?))]),
                        _ => return None,
                    },
                    _ if mode == Mode::Image => return None,
                    "cubic-bezier" | "steps" | "linear" if mode == Mode::Anim => Cv::Func(n, self.cvs(args, Mode::Plain)?),
                    _ if mode == Mode::Anim => return None,
                    // Untyped only: a name, then nothing or a comma and the fallback.
                    "attr" => {
                        let mut it = args.iter().filter(|c| **c != Cv::T(T::Ws));
                        match (it.next(), it.next()) {
                            (Some(Cv::T(T::Ident(_))), None | Some(Cv::T(T::Comma))) => Cv::Func(n, self.cvs(args, mode)?),
                            _ => return None,
                        }
                    }
                    _ if IMAGE_FUNCTIONS.contains(&n.as_str()) => Cv::Func(n, self.cvs(args, Mode::Image)?),
                    _ => Cv::Func(name.clone(), self.cvs(args, mode)?),
                }
            }
        })
    }

    /// What a URL becomes: `#id` of the tree (prefixed), or a `data:` image or `asset:` path
    /// rewritten to host media by hostd; `None` for anything else.
    fn url(&mut self, u: &str) -> Option<String> {
        if let Some(id) = u.strip_prefix('#') {
            return (is_id(id) && self.ids.is_none_or(|ids| ids.contains(id))).then(|| format!("#{}{id}", self.prefix));
        }
        let ok = match classify_image(u) {
            Some(ImgRef::Data) => is_data_image(u),
            Some(ImgRef::Asset(p)) => is_image_path(p),
            _ => false,
        };
        if !ok {
            return None;
        }
        self.host.media(u).filter(|r| is_data_ref(r) || r.strip_prefix("asset:").is_some_and(is_image_path))
    }
}

fn url(u: String) -> Cv {
    Cv::Func("url".into(), vec![Cv::T(T::Str(u))])
}

// ---------------------------------------------------------------------------------------------
// Selectors (§6.9 rule 3)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Simple {
    Type(String),
    Any,
    /// Prefixed.
    Id(String),
    Class(String),
    /// Written already: an attribute selector, a pseudo-class or a pseudo-element.
    Written(String),
    /// A functional pseudo-class: its name, selector list and `An+B`.
    Func(String, Vec<Complex>, Option<String>),
    /// `&`.
    Nest,
}

#[derive(Debug, Clone)]
struct Compound {
    /// The combinator before it (`' '`, `>`, `+`, `~`); none for the first, unless relative.
    comb: Option<char>,
    simples: Vec<Simple>,
}

type Complex = Vec<Compound>;

/// A style rule's selectors, for its declarations and nested rules.
struct Parent {
    /// Flattened, not anchored.
    sels: Vec<Complex>,
    /// Their compound selectors, and functional pseudo-class nesting.
    count: usize,
    depth: usize,
    /// Written and anchored.
    text: String,
}

fn nests(c: &Complex) -> bool {
    c.iter().flat_map(|k| &k.simples).any(|s| match s {
        Simple::Nest => true,
        Simple::Func(_, l, _) => l.iter().any(nests),
        _ => false,
    })
}

/// Compound selectors of `c` as written, an `&` counting as its parent's, and how deep its
/// functional pseudo-classes nest once `&` is `:is()`.
fn measure(c: &Complex, parent: Option<&Parent>) -> (usize, usize) {
    let (mut n, mut d) = (0, 0);
    for k in c {
        n += usize::from(k.simples.iter().any(|s| !matches!(s, Simple::Nest)));
        for s in &k.simples {
            match s {
                Simple::Nest => {
                    if let Some(p) = parent {
                        n += p.count;
                        d = d.max(p.depth + 1);
                    }
                }
                Simple::Func(_, l, _) => {
                    d = d.max(1);
                    for c in l {
                        let (cn, cd) = measure(c, parent);
                        n += cn;
                        d = d.max(cd + 1);
                    }
                }
                _ => {}
            }
        }
    }
    (n, d)
}

fn expand(c: &mut Complex, parent: &[Complex]) {
    for s in c.iter_mut().flat_map(|k| &mut k.simples) {
        match s {
            Simple::Nest => *s = Simple::Func("is".into(), parent.to_vec(), None),
            Simple::Func(_, l, _) => l.iter_mut().for_each(|c| expand(c, parent)),
            _ => {}
        }
    }
}

/// Write a selector list; `anchor`: each complex selector begins with `:scope` and a descendant
/// combinator.
fn write_list(out: &mut String, l: &[Complex], anchor: bool) {
    for (i, c) in l.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if anchor {
            out.push_str(":scope ");
        }
        for k in c {
            out.extend(k.comb);
            for s in &k.simples {
                match s {
                    Simple::Type(n) => ident(out, n, true),
                    Simple::Any => out.push('*'),
                    Simple::Id(n) => {
                        out.push('#');
                        ident(out, n, true);
                    }
                    Simple::Class(n) => {
                        out.push('.');
                        ident(out, n, true);
                    }
                    Simple::Written(w) => out.push_str(w),
                    Simple::Func(n, l, anb) => {
                        let _ = write!(out, ":{n}(");
                        if let Some(anb) = anb {
                            out.push_str(anb);
                            if !l.is_empty() {
                                out.push_str(" of ");
                            }
                        }
                        write_list(out, l, n != "has");
                        out.push(')');
                    }
                    Simple::Nest => {}
                }
            }
        }
    }
}

fn allowed(n: &str, list: &[&'static str]) -> Option<&'static str> {
    let n = n.to_ascii_lowercase();
    list.iter().find(|x| **x == n).copied()
}

/// `An+B`, written as `a`n `+` `b`; `None` if it is not one.
fn anb(cvs: &[Cv]) -> Option<String> {
    let mut s = String::new();
    for cv in cvs {
        match cv {
            Cv::T(T::Ws) => {}
            Cv::T(T::Num(r) | T::Ident(r)) => s.push_str(r),
            Cv::T(T::Dim(r, u)) => {
                s.push_str(r);
                s.push_str(u);
            }
            Cv::T(T::Delim(c @ ('+' | '-'))) => s.push(*c),
            _ => return None,
        }
    }
    let s = s.to_ascii_lowercase();
    let (a, b): (i32, i32) = match s.as_str() {
        "odd" => (2, 1),
        "even" => (2, 0),
        _ => match s.split_once('n') {
            None => (0, s.parse().ok()?),
            Some((a, b)) => {
                let a = match a {
                    "" | "+" => 1,
                    "-" => -1,
                    a => a.parse().ok()?,
                };
                let signed = b.starts_with(['+', '-']) && b.len() > 1 && b[1..].bytes().all(|c| c.is_ascii_digit());
                (a, if b.is_empty() { 0 } else { signed.then(|| b.parse().ok()).flatten()? })
            }
        },
    };
    Some(match (a, b) {
        (0, b) => b.to_string(),
        (a, 0) => format!("{a}n"),
        (a, b) => format!("{a}n {} {}", if b < 0 { '-' } else { '+' }, b.unsigned_abs()),
    })
}

fn attr(b: &[Cv]) -> Option<String> {
    let t: Vec<&Cv> = b.iter().filter(|c| **c != Cv::T(T::Ws)).collect();
    let [Cv::T(T::Ident(name)), rest @ ..] = &t[..] else { return None };
    let mut out = String::from("[");
    ident(&mut out, name, true);
    let value = match rest {
        [] => None,
        [Cv::T(T::Delim('=')), v @ ..] => Some(v),
        [Cv::T(T::Delim(c @ ('~' | '|' | '^' | '$' | '*'))), Cv::T(T::Delim('=')), v @ ..] => {
            out.push(*c);
            Some(v)
        }
        _ => return None,
    };
    if let Some(v) = value {
        let [Cv::T(T::Ident(v) | T::Str(v)), flag @ ..] = v else { return None };
        out.push('=');
        string(&mut out, v);
        match flag {
            [] => {}
            [Cv::T(T::Ident(f))] if f.eq_ignore_ascii_case("i") || f.eq_ignore_ascii_case("s") => {
                out.push(' ');
                out.push_str(&f.to_ascii_lowercase());
            }
            _ => return None,
        }
    }
    out.push(']');
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Stylesheets (§6.9)
// ---------------------------------------------------------------------------------------------

/// A checked stylesheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    /// What shim-l3 applies.
    pub text: String,
    /// Its rules: style rules, keyframes, and `@media`, `@supports` and `@layer` rules.
    pub rules: usize,
}

/// Check one stylesheet of `plugin` (§6.9): the stylesheet hostd delivers, or `None` when it is
/// larger than [`MAX_SHEET_BYTES`] or its checked form alone goes over a plugin's CSS limits.
/// Every `url()` hostd rewrites goes through `host` ([`Host::media`]).
pub fn check_css(plugin: &str, css: &str, host: &mut dyn Host) -> Option<Sheet> {
    if css.len() > MAX_SHEET_BYTES {
        return None;
    }
    let prefix = id_prefix(plugin);
    let mut c = Css { v: Values { prefix: &prefix, host, ids: None }, bytes: 0 };
    let rules = c.block(&parse(css), None);
    let (mut text, mut inner, mut n) = (String::new(), String::new(), 0);
    emit(&rules, true, &mut text, &mut n);
    emit(&rules, false, &mut inner, &mut n);
    if !inner.is_empty() {
        text.push_str("@scope ([data-bs-plugin=");
        string(&mut text, plugin);
        let _ = write!(text, "]){{{inner}}}");
    }
    (c.bytes <= MAX_PLUGIN_CSS_BYTES && text.len() <= MAX_PLUGIN_CSS_BYTES && n <= MAX_PLUGIN_CSS_RULES).then_some(Sheet { text, rules: n })
}

enum Rule {
    /// A style rule or `@layer` statement.
    Text(String),
    Keyframes(String),
    /// `@media`, `@supports` or `@layer` with a block.
    Group(String, Vec<Rule>),
}

/// Write `rules`: only the keyframes (`kf`, hoisted outside `@scope` with the group rules around
/// them), or all but them.
fn emit(rules: &[Rule], kf: bool, out: &mut String, n: &mut usize) {
    for r in rules {
        match r {
            Rule::Text(t) | Rule::Keyframes(t) if kf == matches!(r, Rule::Keyframes(_)) => {
                out.push_str(t);
                *n += 1;
            }
            Rule::Group(head, inner) => {
                let (mut s, before) = (String::new(), *n);
                emit(inner, kf, &mut s, n);
                if *n > before {
                    let _ = write!(out, "{head}{{{s}}}");
                    *n += 1;
                }
            }
            _ => {}
        }
    }
}

/// The items of a block: what comes before each `;` or `{}` block, and the block.
fn items(mut rest: &[Cv]) -> Vec<(&[Cv], Option<&[Cv]>)> {
    let mut out = Vec::new();
    loop {
        while let [Cv::T(T::Ws | T::Semi), r @ ..] = rest {
            rest = r;
        }
        if rest.is_empty() {
            return out;
        }
        let end = rest.iter().position(|c| matches!(c, Cv::T(T::Semi) | Cv::Block('{', _))).unwrap_or(rest.len());
        let body = match rest.get(end) {
            Some(Cv::Block('{', b)) => Some(&b[..]),
            _ => None,
        };
        out.push((&rest[..end], body));
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
}

fn plain(cvs: &[Cv]) -> bool {
    cvs.iter().all(|cv| match cv {
        Cv::T(t) => !matches!(t, T::Url(_) | T::Bad | T::Delim('\\') | T::At(_) | T::Close(_)),
        Cv::Block(c, b) => *c != '{' && plain(b),
        Cv::Func(n, b) => !n.eq_ignore_ascii_case("url") && !n.eq_ignore_ascii_case("src") && plain(b),
    })
}

struct Css<'a> {
    v: Values<'a>,
    /// Written so far; past a plugin's limit nothing more is read.
    bytes: usize,
}

impl Css<'_> {
    fn text(&mut self, t: String) -> Rule {
        self.bytes += t.len();
        Rule::Text(t)
    }

    /// A stylesheet, or the block of a rule: in a style rule (`parent`), its declarations
    /// become rules of the parent's selectors, in order with its nested rules.
    fn block(&mut self, cvs: &[Cv], parent: Option<&Parent>) -> Vec<Rule> {
        let (mut out, mut decls) = (Vec::new(), Vec::new());
        for (head, body) in items(cvs) {
            if self.bytes > MAX_PLUGIN_CSS_BYTES {
                break;
            }
            let rules = match (head, body) {
                ([Cv::T(T::At(name)), prelude @ ..], _) => self.at_rule(name, trim(prelude), body, parent),
                (_, Some(b)) => match self.selectors(head, parent) {
                    Some(p) => self.block(b, Some(&p)),
                    None => continue,
                },
                (_, None) => {
                    if parent.is_some() {
                        decls.extend(self.decl(head));
                    }
                    continue;
                }
            };
            if !rules.is_empty() {
                self.flush(&mut decls, parent, &mut out);
                out.extend(rules);
            }
        }
        self.flush(&mut decls, parent, &mut out);
        out
    }

    fn flush(&mut self, decls: &mut Vec<String>, parent: Option<&Parent>, out: &mut Vec<Rule>) {
        if let (Some(p), false) = (parent, decls.is_empty()) {
            let t = format!("{}{{{}}}", p.text, decls.join(";"));
            out.push(self.text(t));
        }
        decls.clear();
    }

    fn at_rule(&mut self, name: &str, prelude: &[Cv], body: Option<&[Cv]>, parent: Option<&Parent>) -> Vec<Rule> {
        let name = name.to_ascii_lowercase();
        let head = match (name.as_str(), body) {
            ("media" | "supports", Some(_)) if plain(prelude) => {
                let mut h = format!("@{name} ");
                write(&mut h, prelude);
                h
            }
            ("layer", _) => match (self.layers(prelude), body) {
                (Some(n), None) if parent.is_none() && !n.is_empty() => return vec![self.text(format!("@layer {n};"))],
                (Some(n), Some(_)) if !n.contains(',') => format!("@layer {n}").trim_end().to_owned(),
                _ => return vec![],
            },
            ("keyframes", Some(b)) if parent.is_none() => return self.keyframes(prelude, b).into_iter().collect(),
            _ => return vec![],
        };
        let inner = self.block(body.unwrap_or_default(), parent);
        if inner.is_empty() {
            vec![]
        } else {
            vec![Rule::Group(head, inner)]
        }
    }

    /// `@layer` names, the first segment of each prefixed; `""` for none.
    fn layers(&self, cvs: &[Cv]) -> Option<String> {
        let mut out = String::new();
        if cvs.is_empty() {
            return Some(out);
        }
        for (i, part) in cvs.split(|c| *c == Cv::T(T::Comma)).enumerate() {
            let part = trim(part);
            if i > 0 {
                out.push(',');
            }
            for (j, cv) in part.iter().enumerate() {
                match (j % 2, cv) {
                    (0, Cv::T(T::Ident(n))) => ident(&mut out, &if j == 0 { format!("{}{n}", self.v.prefix) } else { n.clone() }, true),
                    (1, Cv::T(T::Delim('.'))) => out.push('.'),
                    _ => return None,
                }
            }
            if part.len().is_multiple_of(2) {
                return None;
            }
        }
        Some(out)
    }

    fn keyframes(&mut self, prelude: &[Cv], body: &[Cv]) -> Option<Rule> {
        let [Cv::T(T::Ident(name) | T::Str(name))] = prelude else { return None };
        let mut out = String::from("@keyframes ");
        ident(&mut out, &format!("{}{name}", self.v.prefix), true);
        out.push('{');
        for (head, body) in items(body) {
            let Some(b) = body else { continue };
            let sels: Option<Vec<String>> = trim(head)
                .split(|c| *c == Cv::T(T::Comma))
                .map(|s| match trim(s) {
                    [Cv::T(T::Ident(k))] if k.eq_ignore_ascii_case("from") || k.eq_ignore_ascii_case("to") => Some(k.to_ascii_lowercase()),
                    [Cv::T(T::Pct(r))] => Some(format!("{r}%")),
                    _ => None,
                })
                .collect();
            let Some(sels) = sels else { continue };
            let decls: Vec<String> = items(b).into_iter().filter(|(_, b)| b.is_none()).filter_map(|(h, _)| self.decl(h)).collect();
            let _ = write!(out, "{}{{{}}}", sels.join(","), decls.join(";"));
        }
        out.push('}');
        self.bytes += out.len();
        Some(Rule::Keyframes(out))
    }

    fn decl(&mut self, cvs: &[Cv]) -> Option<String> {
        let [Cv::T(T::Ident(name)), rest @ ..] = trim(cvs) else { return None };
        let [Cv::T(T::Colon), value @ ..] = trim(rest) else { return None };
        let mut value = trim(value);
        let mut important = false;
        if let [rest @ .., Cv::T(T::Ident(i))] = value {
            if let [r @ .., Cv::T(T::Delim('!'))] = trim(rest) {
                if i.eq_ignore_ascii_case("important") {
                    (value, important) = (trim(r), true);
                }
            }
        }
        let name = if name.starts_with("--") { name.clone() } else { name.to_ascii_lowercase() };
        let mut out = vec![Cv::T(T::Ident(name.clone())), Cv::T(T::Colon)];
        out.extend(self.v.value(&name, value)?);
        if important {
            out.extend([Cv::T(T::Delim('!')), Cv::T(T::Ident("important".into()))]);
        }
        let mut s = String::new();
        write(&mut s, &out);
        Some(s)
    }

    /// A style rule's selector list: each complex selector parsed, measured, flattened, or
    /// dropped. `None` when none is left.
    fn selectors(&self, cvs: &[Cv], parent: Option<&Parent>) -> Option<Parent> {
        let (mut sels, mut count, mut depth) = (Vec::new(), 0, 0);
        for part in cvs.split(|c| *c == Cv::T(T::Comma)) {
            let Some(mut c) = self.complex(part, parent.is_some()) else { continue };
            match parent {
                None if nests(&c) => continue,
                Some(_) if !nests(&c) => {
                    c[0].comb.get_or_insert(' ');
                    c.insert(0, Compound { comb: None, simples: vec![Simple::Nest] });
                }
                _ => {}
            }
            let (n, d) = measure(&c, parent);
            if n > MAX_COMPOUNDS || d > MAX_PSEUDO_NESTING {
                continue;
            }
            if let Some(p) = parent {
                expand(&mut c, &p.sels);
            }
            count += n;
            depth = depth.max(d);
            sels.push(c);
        }
        if sels.is_empty() {
            return None;
        }
        let mut text = String::new();
        write_list(&mut text, &sels, true);
        Some(Parent { sels, count, depth, text })
    }

    fn list(&self, cvs: &[Cv], relative: bool) -> Option<Vec<Complex>> {
        cvs.split(|c| *c == Cv::T(T::Comma)).map(|p| self.complex(p, relative)).collect()
    }

    /// A complex selector; `relative`: it may begin with a combinator.
    fn complex(&self, mut cvs: &[Cv], relative: bool) -> Option<Complex> {
        let (mut out, mut comb, mut open): (Complex, Option<char>, bool) = (Vec::new(), None, false);
        while let Some(first) = cvs.first() {
            match first {
                Cv::T(T::Ws) => {
                    if open {
                        comb = Some(' ');
                    }
                    open = false;
                    cvs = &cvs[1..];
                }
                Cv::T(T::Delim(c @ ('>' | '+' | '~'))) => {
                    if comb.is_some_and(|c| c != ' ') || (out.is_empty() && !relative) {
                        return None;
                    }
                    (comb, open) = (Some(*c), false);
                    cvs = &cvs[1..];
                }
                _ => {
                    let (s, n) = self.simple(cvs)?;
                    cvs = &cvs[n..];
                    match out.last_mut() {
                        Some(k) if open => {
                            if matches!(s, Simple::Type(_) | Simple::Any) {
                                return None;
                            }
                            k.simples.push(s);
                        }
                        _ => out.push(Compound { comb: comb.take(), simples: vec![s] }),
                    }
                    open = true;
                }
            }
        }
        (!out.is_empty() && comb.is_none_or(|c| c == ' ')).then_some(out)
    }

    fn simple(&self, cvs: &[Cv]) -> Option<(Simple, usize)> {
        Some(match cvs {
            [Cv::T(T::Ident(n)), ..] => (Simple::Type(n.clone()), 1),
            [Cv::T(T::Delim('*')), ..] => (Simple::Any, 1),
            [Cv::T(T::Delim('&')), ..] => (Simple::Nest, 1),
            [Cv::T(T::Hash(n, true)), ..] => (Simple::Id(format!("{}{n}", self.v.prefix)), 1),
            [Cv::T(T::Delim('.')), Cv::T(T::Ident(n)), ..] => (Simple::Class(n.clone()), 2),
            [Cv::Block('[', b), ..] => (Simple::Written(attr(b)?), 1),
            [Cv::T(T::Colon), Cv::T(T::Colon), Cv::T(T::Ident(n)), ..] => {
                (Simple::Written(format!("::{}", allowed(n, PSEUDO_ELEMENTS)?)), 3)
            }
            [Cv::T(T::Colon), Cv::T(T::Ident(n)), ..] => (Simple::Written(format!(":{}", allowed(n, PSEUDO_CLASSES)?)), 2),
            [Cv::T(T::Colon), Cv::Func(n, args), ..] => {
                let n = n.to_ascii_lowercase();
                let of = args.iter().position(|c| matches!(c, Cv::T(T::Ident(i)) if i.eq_ignore_ascii_case("of")));
                let (anb, list) = match n.as_str() {
                    "is" | "where" | "not" => (None, self.list(args, false)?),
                    "has" => (None, self.list(args, true)?),
                    "nth-child" | "nth-last-child" if of.is_some() => {
                        let k = of.unwrap_or_default();
                        (Some(anb(&args[..k])?), self.list(&args[k + 1..], false)?)
                    }
                    "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => (Some(anb(args)?), vec![]),
                    _ => return None,
                };
                (Simple::Func(n, list, anb), 2)
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests;
