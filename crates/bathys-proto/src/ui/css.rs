// SPDX-License-Identifier: MIT
//! Plugin CSS (§6.9) and the value check it shares with inline styles and SVG attributes (§6.8
//! rule 7).
//!
//! A CSS Syntax Level 3 tokenizer and component-value parser, written for these checks, reads
//! every stylesheet and value; escapes are decoded. Only what the checks understood is written
//! again, by a writer that escapes what needs it and puts a comment between two tokens that would
//! otherwise merge (CSS Syntax's serialisation table), so what it writes tokenizes back to the
//! tokens it wrote. [`check_css`] keeps style rules, `@keyframes`, `@media`, `@supports` and
//! `@layer`, flattens nesting, anchors every complex selector at `:scope`, prefixes ids, keyframe
//! and layer names, and wraps the sheet in `@scope` for the plugin's mounts, with its keyframes
//! outside.

use std::collections::HashSet;
use std::fmt::Write;

use super::elements::{id_prefix, is_id, Host};
use super::{classify_image, is_data_image, is_data_ref, ImgRef};
use crate::rules::is_image_path;

#[cfg(test)]
thread_local! {
    /// Writer faults a test turns on, to see the self-checks refuse what a faulty writer writes:
    /// the old trimmed `@layer` head, and a written value or declaration ending in a stray `}`.
    pub(crate) static FAULT: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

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
pub const MAX_BLOCK_NESTING: usize = 32;

/// Declarations of these properties are dropped (§6.8 rule 7): they hide text as a password, name
/// what is outside the plugin's elements (timelines, anchors, containers, view transitions), draw
/// outside its mounts (markers), or reach past what the paint budget measured (rule 15): an
/// animation's values added to the value under it, container units of a container larger than
/// the window.
pub const DROPPED_PROPERTIES: &[&str] = &[
    "-webkit-text-security",
    "animation-composition",
    "view-transition-name",
    "will-change",
    "animation-timeline",
    "scroll-timeline",
    "scroll-timeline-axis",
    "scroll-timeline-name",
    "view-timeline",
    "view-timeline-axis",
    "view-timeline-inset",
    "view-timeline-name",
    "timeline-scope",
    "anchor-name",
    "anchor-scope",
    "position-anchor",
    "container",
    "container-name",
    "container-type",
    "marker",
    "marker-start",
    "marker-mid",
    "marker-end",
];
/// Functions that drop their declaration: they name an anchor outside the plugin's elements.
pub const DROPPED_FUNCTIONS: &[&str] = &["anchor", "anchor-size"];
/// The at-rules a stylesheet keeps (§6.9 rule 2); every other is dropped.
pub const AT_RULES: &[&str] = &["keyframes", "media", "supports", "layer"];
/// Functions whose image arguments must be a `url()` or a string hostd rewrites (§6.8 rule 7),
/// with `src()` (one string, as `url()`).
pub const IMAGE_FUNCTIONS: &[&str] = &["image-set", "-webkit-image-set", "cross-fade", "-webkit-cross-fade", "image"];
/// The only functions `animation` keeps.
pub const TIMING_FUNCTIONS: &[&str] = &["cubic-bezier", "steps", "linear"];
/// The idents of `animation-name` that are not keyframe names.
const NAME_KEYWORDS: &[&str] = &["none", "initial", "inherit", "unset", "revert", "revert-layer"];
/// The other idents of `animation` that are not keyframe names.
const ANIMATION_KEYWORDS: &[&str] = &[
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
/// The pseudo-elements the paint budget measures (§6.8 rule 15). A rule for any other (`::marker`,
/// `::selection`, the scrollbar's) drops what the budget would count there.
const MEASURED_PSEUDO_ELEMENTS: &[&str] = &["after", "before", "first-letter", "first-line", "placeholder"];
/// The properties the paint budget counts (shim-l3 `render/budget.ts`), but `background-color`.
const BUDGETED_PROPERTIES: &[&str] = &[
    "backdrop-filter",
    "mix-blend-mode",
    "filter",
    "transform",
    "translate",
    "rotate",
    "scale",
    "perspective",
    "mask-image",
    "box-shadow",
    "text-shadow",
    "stroke-dasharray",
    "background-image",
];
/// Functions whose value differs from element to element or moment to moment, which the paint budget cannot
/// read from a rule's text: dropped in what it counts and in custom properties.
const UNMEASURED_FUNCTIONS: &[&str] =
    &["sibling-index", "sibling-count", "if", "progress", "media-progress", "container-progress", "random", "random-item"];
/// Functions that name a colour: a `background` of one paints no image.
const COLOUR_FUNCTIONS: &[&str] =
    &["rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch", "color", "color-mix", "light-dark"];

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
    /// A bad string or URL: never kept.
    Bad,
    /// `<!--` or `-->`: skipped at a stylesheet's top level, never kept elsewhere.
    Cdx,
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
                T::Cdx
            }
            '<' if self.at(1) == '!' && self.at(2) == '-' && self.at(3) == '-' => {
                self.i += 4;
                T::Cdx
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

/// An ident, or a name (not `start`: a hash that is not an id), escaped to tokenize back to itself. A quote or a
/// backslash in it is hex-escaped, never `\"`: shim-l3 rewrites the checked text with a pass that takes a `"` for the
/// start of a string, and an ident's `\"` made it misread the rest (and close the `@scope` early, §6.9).
fn ident(out: &mut String, s: &str, start: bool) {
    if start && s == "-" {
        out.push_str("\\-");
        return;
    }
    let dash = start && s.starts_with('-');
    for (i, c) in s.chars().enumerate() {
        match c {
            '\u{1}'..='\u{1f}' | '\u{7f}' | '"' | '\'' | '\\' => hex(out, c),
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
        T::Bad | T::Cdx => {}
    }
}

/// Would `a` followed by `b` tokenize as something else?
fn glue(a: &T, b: &Cv) -> bool {
    use T::*;
    let word = matches!(b, Cv::Func(..) | Cv::T(Ident(_) | Url(_) | Num(_) | Pct(_) | Dim(..) | Delim('-')));
    let number = matches!(b, Cv::T(Num(_) | Pct(_) | Dim(..)));
    match a {
        // `u+…` would read as a unicode-range to a tokenizer that has them.
        Ident(s) => {
            word || matches!(b, Cv::Block('(', _))
                || (s == "--" && *b == Cv::T(Delim('>')))
                || (s.eq_ignore_ascii_case("u") && *b == Cv::T(Delim('+')))
        }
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

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Plain,
    /// Inside an image function: strings are URLs, and no function but `url()` and `src()`.
    Image,
    /// `animation`: names take the prefix, and no function but the timing ones.
    Anim,
    /// `animation-name`: every ident but `none` and the CSS-wide keywords is a name, and no function.
    Name,
}

/// Rule 7's check of values, with what their URLs may become.
pub(crate) struct Values<'a> {
    pub prefix: &'a str,
    pub host: &'a mut dyn Host,
    /// The ids `url(#id)` may name: in an element tree, its own; `None` in a stylesheet (none).
    pub ids: Option<&'a HashSet<String>>,
}

/// Does `prop` paint with what it names (`fill` and `stroke`, which descendants inherit)?
pub(crate) fn paints(prop: &str) -> bool {
    prop == "fill" || prop == "stroke"
}

/// Does `prop` clip or mask (`mask-type` takes keywords only)? Nested clips and masks multiply
/// painting, so a stylesheet, whose rules cannot be counted per element, passes them no reference:
/// no `var()`, `inherit`, `unset`, `revert` or `revert-layer`, and no `all`.
pub(crate) fn clips(prop: &str) -> bool {
    let p = prop.strip_prefix("-webkit-").unwrap_or(prop);
    p == "clip-path" || (p.starts_with("mask") && p != "mask-type")
}

impl Values<'_> {
    /// One inline style value or SVG attribute value of property or attribute `prop` (lowercase,
    /// or a custom property): what to deliver, or `None` to drop it. A value the check does not
    /// change is delivered as written, unless it holds a `u+`, which the writer separates from what
    /// follows (a tokenizer with unicode-range tokens would read `u+a` and then `url(` in `u+aurl(`).
    pub fn inline(&mut self, prop: &str, raw: &str) -> Option<String> {
        if raw.contains(['\\', '@', '<', '>', '{', '}']) {
            return None;
        }
        let cvs = parse(raw);
        let out = self.value(prop, &cvs)?;
        if out == cvs && !raw.to_ascii_lowercase().contains("u+") {
            return Some(raw.to_owned());
        }
        let mut s = String::new();
        write(&mut s, &out);
        #[cfg(test)]
        if FAULT.get().1 {
            s.push('}');
        }
        // Read back, it is this one value, with nothing that ends the declaration.
        (parse(&s) == out).then_some(s)
    }

    fn value(&mut self, prop: &str, cvs: &[Cv]) -> Option<Vec<Cv>> {
        // A cursor image is drawn outside the mount: `cursor` takes keywords only, no function.
        let keywords = cvs.iter().all(|c| matches!(c, Cv::T(T::Ident(_) | T::Ws | T::Comma)));
        let passed = |c: &Cv| match c {
            Cv::T(T::Ident(s)) => ["inherit", "unset", "revert", "revert-layer"].iter().any(|k| s.eq_ignore_ascii_case(k)),
            Cv::Func(n, _) => n.eq_ignore_ascii_case("var"),
            _ => false,
        };
        let sheet = self.ids.is_none() && (prop == "all" || (clips(prop) && any(cvs, &passed)));
        // `url(#id)` names an element only as a value of `fill`, `stroke`, `clip-path` or `mask*` in
        // a tree, which counts what it paints (rule 3): not in a function, a custom property (no
        // `var()` hides one) or a stylesheet, whose rules cannot be counted per element.
        let nested = cvs.iter().any(|c| match c {
            Cv::Func(n, _) if n.eq_ignore_ascii_case("url") || n.eq_ignore_ascii_case("src") => false,
            Cv::Block(..) | Cv::Func(..) => names_id(std::slice::from_ref(c), false),
            _ => false,
        });
        let id = names_id(cvs, false) && (self.ids.is_none() || nested || !(paints(prop) || clips(prop)));
        // What the paint budget counts, or a custom property that may feed it, holds no value it cannot read (rule 15).
        let p = prop.strip_prefix("-webkit-").unwrap_or(prop);
        let counted = prop.starts_with("--")
            || BUDGETED_PROPERTIES.contains(&p)
            || matches!(p, "background-color" | "background" | "mask" | "font-size" | "line-height" | "font");
        // a font size or line height that a math function makes shrink as the parent's grows: the budget scales them up
        let shrinking = matches!(p, "font-size" | "line-height" | "font")
            && any(cvs, &|c| matches!(c, Cv::Func(n, a) if !n.eq_ignore_ascii_case("var") && shrinks(a)));
        let unread = shrinking
            || counted && any(cvs, &|c| matches!(c, Cv::Func(n, _) if UNMEASURED_FUNCTIONS.contains(&n.to_ascii_lowercase().as_str())))
            // a custom property taking its value from the parent or another layer, which the budget does not follow
            || (prop.starts_with("--") && matches!(trim(cvs), [Cv::T(T::Ident(k))] if ["inherit", "unset", "revert", "revert-layer"].iter().any(|w| k.eq_ignore_ascii_case(w))));
        if DROPPED_PROPERTIES.contains(&prop) || (prop == "cursor" && !keywords) || id || sheet || unread {
            return None;
        }
        let mode = match prop.strip_prefix("-webkit-").unwrap_or(prop) {
            "animation" => Mode::Anim,
            "animation-name" => Mode::Name,
            _ => Mode::Plain,
        };
        self.cvs(cvs, mode)
    }

    fn cvs(&mut self, cvs: &[Cv], mode: Mode) -> Option<Vec<Cv>> {
        cvs.iter().map(|cv| self.cv(cv, mode)).collect()
    }

    fn cv(&mut self, cv: &Cv, mode: Mode) -> Option<Cv> {
        let prefix = self.prefix;
        let prefixed = |s: &str| format!("{prefix}{s}");
        let anim = matches!(mode, Mode::Anim | Mode::Name);
        let keyword = |s: &str| {
            let s = s.to_ascii_lowercase();
            NAME_KEYWORDS.contains(&s.as_str()) || (mode == Mode::Anim && ANIMATION_KEYWORDS.contains(&s.as_str()))
        };
        Some(match cv {
            Cv::T(T::Url(u)) => url(self.url(u)?),
            Cv::T(T::Bad | T::Cdx | T::Delim('\\' | '@') | T::Semi | T::At(_) | T::Open(_) | T::Close(_)) | Cv::Block('{', _) => {
                return None
            }
            Cv::T(T::Ident(s)) if s.eq_ignore_ascii_case("base-select") => return None,
            Cv::T(T::Ident(s)) if anim && !keyword(s) => Cv::T(T::Ident(prefixed(s))),
            Cv::T(T::Str(s)) if anim => Cv::T(T::Str(prefixed(s))),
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
                    "cubic-bezier" | "linear" if mode != Mode::Name => Cv::Func(n.clone(), self.cvs(&eased(&n, args)?, Mode::Plain)?),
                    t if mode == Mode::Anim && TIMING_FUNCTIONS.contains(&t) => Cv::Func(n, self.cvs(args, Mode::Plain)?),
                    t if anim || DROPPED_FUNCTIONS.contains(&t) => return None,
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

/// An easing function's arguments with its outputs clamped into 0..1 (§6.8 rule 15): an output past
/// them carries an animated value past what the paint budget measured (a spring's overshoot is cut).
/// `cubic-bezier()`'s second and fourth arguments and each `linear()` stop's first; `None` when one
/// is not a plain number.
fn eased(name: &str, args: &[Cv]) -> Option<Vec<Cv>> {
    let mut out = args.to_vec();
    let starts: Vec<usize> =
        [0].into_iter().chain(args.iter().enumerate().filter(|(_, c)| **c == Cv::T(T::Comma)).map(|(i, _)| i + 1)).collect();
    if name == "cubic-bezier" && starts.len() != 4 {
        return None;
    }
    for (k, &s) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map_or(args.len(), |e| e - 1);
        let toks: Vec<usize> = (s..end).filter(|&i| args[i] != Cv::T(T::Ws)).collect();
        if name == "cubic-bezier" && (k % 2 == 0 || toks.len() != 1) {
            if k % 2 == 0 {
                continue;
            }
            return None;
        }
        let &i = toks.first()?;
        let Cv::T(T::Num(n)) = &args[i] else { return None };
        let x: f64 = n.parse().ok()?;
        if !(0.0..=1.0).contains(&x) {
            out[i] = Cv::T(T::Num(if x < 0.0 { "0" } else { "1" }.into()));
        }
    }
    Some(out)
}

/// The units of the font's size (`rem`, the root's, does not grow with a parent's).
const FONT_UNITS: &[&str] = &["em", "ex", "ch", "lh", "cap", "ic"];

fn fontish(x: &Cv) -> bool {
    matches!(x, Cv::T(T::Pct(_))) || matches!(x, Cv::T(T::Dim(_, u)) if FONT_UNITS.iter().any(|f| u.eq_ignore_ascii_case(f)))
}

/// Does a math function's arguments count a term of the font's size against the value (subtracted, or
/// with a negative number), so that a font size or line height can shrink as the parent's grows?
fn shrinks(args: &[Cv]) -> bool {
    let toks: Vec<&Cv> = args.iter().filter(|c| **c != Cv::T(T::Ws)).collect();
    let holds = |x: &Cv| fontish(x) || matches!(x, Cv::Block(_, b) | Cv::Func(_, b) if any(b, &fontish));
    let negative = |x: &Cv| matches!(x, Cv::T(T::Num(n) | T::Dim(n, _) | T::Pct(n)) if n.starts_with('-'));
    toks.windows(2).any(|w| *w[0] == Cv::T(T::Delim('-')) && holds(w[1]))
        || (any(args, &fontish) && any(args, &negative))
        || args.iter().any(|c| matches!(c, Cv::Block(_, b) | Cv::Func(_, b) if shrinks(b)))
}

/// Would the paint budget count this declaration, or could it bring one (an animation)? On a
/// pseudo-element the budget does not measure, it is dropped: a budgeted property's, an
/// `animation*`, or a `background` or `mask` with more than a colour.
fn budgeted(prop: &str, value: &[Cv]) -> bool {
    let p = prop.strip_prefix("-webkit-").unwrap_or(prop);
    let image = |c: &Cv| match c {
        Cv::T(T::Url(_)) => true,
        Cv::Func(n, _) => !COLOUR_FUNCTIONS.contains(&n.to_ascii_lowercase().as_str()),
        _ => false,
    };
    BUDGETED_PROPERTIES.contains(&p) || p.starts_with("animation") || (matches!(p, "background" | "mask") && value.iter().any(image))
}

/// Does a complex selector reach a pseudo-element the paint budget does not measure?
fn unmeasured(c: &Complex) -> bool {
    c.iter().flat_map(|k| &k.simples).any(|s| match s {
        Simple::Written(w) => w.strip_prefix("::").is_some_and(|n| !MEASURED_PSEUDO_ELEMENTS.contains(&n)),
        Simple::Func(_, l, _) => l.iter().any(unmeasured),
        _ => false,
    })
}

/// Does a value name an id (`url(#id)`, or `#id` as a string in an image function)?
fn names_id(cvs: &[Cv], image: bool) -> bool {
    cvs.iter().any(|c| match c {
        Cv::T(T::Url(u)) => u.starts_with('#'),
        Cv::T(T::Str(u)) => image && u.starts_with('#'),
        Cv::Block(_, b) => names_id(b, image),
        Cv::Func(n, b) => {
            let n = n.to_ascii_lowercase();
            names_id(b, image || n == "url" || n == "src" || IMAGE_FUNCTIONS.contains(&n.as_str()))
        }
        _ => false,
    })
}

/// Does a component value, or one nested in it, satisfy `f`?
fn any(cvs: &[Cv], f: &dyn Fn(&Cv) -> bool) -> bool {
    cvs.iter().any(|c| f(c) || matches!(c, Cv::Block(_, b) | Cv::Func(_, b) if any(b, f)))
}

/// The ids a written value names with `url("#id")` (what the check writes for `url(#id)`).
pub(crate) fn id_refs(value: &str) -> Vec<String> {
    fn walk(cvs: &[Cv], out: &mut Vec<String>) {
        for c in cvs {
            match c {
                Cv::Func(n, args) if n == "url" || n == "src" => out.extend(match args.as_slice() {
                    [Cv::T(T::Str(u))] => u.strip_prefix('#').map(str::to_owned),
                    _ => None,
                }),
                Cv::Block(_, b) | Cv::Func(_, b) => walk(b, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    if value.contains("(\"#") {
        walk(&parse(value), &mut out);
    }
    out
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
    /// One reaches a pseudo-element the paint budget does not measure.
    unmeasured: bool,
}

/// The `&`s in `c`.
fn nests(c: &Complex) -> usize {
    c.iter()
        .flat_map(|k| &k.simples)
        .map(|s| match s {
            Simple::Nest => 1,
            Simple::Func(_, l, _) => l.iter().map(nests).sum(),
            _ => 0,
        })
        .sum()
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

/// A complex selector of a style rule, measured and with its `&`s expanded, or `None` to drop it.
/// Nested, it is relative to its parent's (`.b` and `> .b` mean `& .b` and `& > .b`); `expanded`
/// counts the parent text its `&`s copy, which stops at a plugin's CSS limit.
fn flatten(mut c: Complex, parent: Option<&Parent>, expanded: &mut usize) -> Option<(Complex, usize, usize)> {
    match parent {
        None if nests(&c) > 0 => return None,
        Some(_) if nests(&c) == 0 || c[0].comb.is_some() => {
            c[0].comb.get_or_insert(' ');
            c.insert(0, Compound { comb: None, simples: vec![Simple::Nest] });
        }
        _ => {}
    }
    let (n, d) = measure(&c, parent);
    if n > MAX_COMPOUNDS || d > MAX_PSEUDO_NESTING {
        return None;
    }
    if let Some(p) = parent {
        *expanded += nests(&c) * p.text.len();
        if *expanded > MAX_PLUGIN_CSS_BYTES {
            return None;
        }
        expand(&mut c, &p.sels);
    }
    Some((c, n, d))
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
    for cv in trim(cvs) {
        match cv {
            Cv::T(T::Ws) => s.push(' '),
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
        // Whitespace only around the sign before B (`2n + 1`); in `An` or a number (`2 n`, `+ n`) it
        // does not parse.
        _ => match s.split_once('n') {
            None => (0, s.parse().ok()?),
            Some((a, b)) => {
                let b = b.replace(' ', "");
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

/// What a check dropped (§6.8 rule 3): the first of each kind (`element`, `attribute`, `prop`,
/// `handler`, `declaration`, `rule`, `selector`) and where, a JSON pointer in a tree, what was
/// written in a stylesheet. hostd logs them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dropped(pub Vec<(&'static str, String)>);

impl Dropped {
    /// Note a drop of `kind`, unless one is noted already. Where it was is kept to 80 bytes of
    /// printable ASCII: other characters are written `\u{…}`, so nothing the plugin wrote can forge a
    /// log line.
    pub(crate) fn add(&mut self, kind: &'static str, at: impl FnOnce() -> String) {
        if self.0.iter().any(|(k, _)| *k == kind) {
            return;
        }
        let mut s = String::new();
        for c in at().chars() {
            if c == ' ' || c.is_ascii_graphic() {
                s.push(c);
            } else {
                let _ = write!(s, "\\u{{{:x}}}", c as u32);
            }
            if s.len() >= 80 {
                break;
            }
        }
        s.truncate(80);
        self.0.push((kind, s));
    }
}

/// What was dropped, as written.
fn brief(cvs: &[Cv]) -> String {
    let mut s = String::new();
    write(&mut s, trim(cvs));
    s
}

/// A checked stylesheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    /// What shim-l3 applies.
    pub text: String,
    /// Its rules: style rules, keyframes, and `@media`, `@supports` and `@layer` rules.
    pub rules: usize,
    /// What the check dropped.
    pub dropped: Dropped,
}

/// Check one stylesheet of `plugin` (§6.9): the stylesheet hostd delivers, or `None` when it is
/// larger than [`MAX_SHEET_BYTES`] or its checked form alone goes over a plugin's CSS limits.
/// Every `url()` hostd rewrites goes through `host` ([`Host::media`]).
pub fn check_css(plugin: &str, css: &str, host: &mut dyn Host) -> Option<Sheet> {
    write_css(plugin, css, host).filter(|s| shaped(&s.text, plugin))
}

/// Read back with the same tokenizer, does `text` hold at its top level only `@layer` statements and
/// the plugin's prefixed `@keyframes` (in copies of the group rules around them), then one `@scope`
/// with its prelude that ends the input? [`check_css`] refuses a sheet that does not, failing
/// closed should the writer ever let a rule out of `@scope`.
fn shaped(text: &str, plugin: &str) -> bool {
    let prefix = id_prefix(plugin);
    fn hoisted(list: &[(&[Cv], Option<&[Cv]>)], prefix: &str) -> bool {
        list.iter().all(|(head, body)| match (trim(head), body) {
            ([Cv::T(T::At(n)), ..], None) => n == "layer",
            ([Cv::T(T::At(n)), Cv::T(T::Ws), Cv::T(T::Ident(k))], Some(_)) if n == "keyframes" => k.starts_with(prefix),
            ([Cv::T(T::At(n)), ..], Some(b)) if ["media", "supports", "layer"].contains(&n.as_str()) => {
                hoisted(&items(b, List::Rules), prefix)
            }
            _ => false,
        })
    }
    let mut scope = String::from("@scope ([data-bs-plugin=");
    string(&mut scope, plugin);
    scope.push_str("])");
    let cvs = parse(text);
    let all = items(&cvs, List::Top);
    match all.split_last() {
        Some(((head, Some(_)), before)) if trim(head) == parse(&scope) => hoisted(before, &prefix),
        _ => hoisted(&all, &prefix),
    }
}

/// [`check_css`] before its self-check.
fn write_css(plugin: &str, css: &str, host: &mut dyn Host) -> Option<Sheet> {
    if css.len() > MAX_SHEET_BYTES {
        return None;
    }
    let prefix = id_prefix(plugin);
    let v = Values { prefix: &prefix, host, ids: None };
    let mut c =
        Css { v, bytes: 0, expanded: 0, layer: Some(String::new()), layers: Vec::new(), seen: HashSet::new(), dropped: Dropped::default() };
    let rules = c.block(&parse(css), None, List::Top);
    let (mut text, mut inner, mut n) = (String::new(), String::new(), 0);
    emit(&rules, true, &mut text, &mut n);
    // Keyframes hoisted in their `@layer` rules would order those layers first: the source's order
    // comes before them.
    if !text.is_empty() && !c.layers.is_empty() {
        text.insert_str(0, &format!("@layer {};", c.layers.join(",")));
        n += 1;
    }
    emit(&rules, false, &mut inner, &mut n);
    if !inner.is_empty() {
        text.push_str("@scope ([data-bs-plugin=");
        string(&mut text, plugin);
        let _ = write!(text, "]){{{inner}}}");
    }
    let ok = c.bytes <= MAX_PLUGIN_CSS_BYTES && text.len() <= MAX_PLUGIN_CSS_BYTES && n <= MAX_PLUGIN_CSS_RULES;
    ok.then_some(Sheet { text, rules: n, dropped: c.dropped })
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

/// What a block holds, as CSS Syntax reads it: a stylesheet's rules (`<!--` and `-->` skipped),
/// another rule list (`@media` and `@supports` outside style rules, `@keyframes`), or a style
/// rule's declarations and nested rules.
#[derive(Clone, Copy, PartialEq)]
enum List {
    Top,
    Rules,
    Decls,
}

/// The items of a block: what comes before each `{}` block (or `;`, for an at-rule or in a
/// declaration list), and the block. In a rule list a `;` is part of the next rule's prelude, which
/// it makes invalid, as in browsers.
fn items(mut rest: &[Cv], list: List) -> Vec<(&[Cv], Option<&[Cv]>)> {
    let mut out = Vec::new();
    loop {
        while let [first, r @ ..] = rest {
            match first {
                Cv::T(T::Ws) => {}
                Cv::T(T::Semi) if list == List::Decls => {}
                Cv::T(T::Cdx) if list == List::Top => {}
                _ => break,
            }
            rest = r;
        }
        if rest.is_empty() {
            return out;
        }
        let semi = list == List::Decls || matches!(rest[0], Cv::T(T::At(_)));
        let end = rest.iter().position(|c| matches!(c, Cv::Block('{', _)) || (semi && *c == Cv::T(T::Semi))).unwrap_or(rest.len());
        let body = match rest.get(end) {
            Some(Cv::Block('{', b)) => Some(&b[..]),
            _ => None,
        };
        out.push((&rest[..end], body));
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
}

/// Is there no URL or image in `cvs` (and nothing else a value drops)?
fn plain(cvs: &[Cv]) -> bool {
    cvs.iter().all(|cv| match cv {
        Cv::T(t) => !matches!(t, T::Url(_) | T::Bad | T::Cdx | T::Delim('\\' | '@') | T::At(_) | T::Close(_)),
        Cv::Block(c, b) => *c != '{' && plain(b),
        Cv::Func(n, b) => {
            let n = n.to_ascii_lowercase();
            n != "url" && n != "src" && !IMAGE_FUNCTIONS.contains(&n.as_str()) && plain(b)
        }
    })
}

/// A layer's full name in the one around it.
fn layer_path(outer: &str, name: &str) -> String {
    if outer.is_empty() {
        name.to_owned()
    } else {
        format!("{outer}.{name}")
    }
}

struct Css<'a> {
    v: Values<'a>,
    /// Written so far; past a plugin's limit nothing more is read.
    bytes: usize,
    /// Parent text copied into `&`s so far; past a plugin's limit, rules with `&` are dropped.
    expanded: usize,
    /// The `@layer` the parser is in: `""` outside any, `None` in an anonymous one.
    layer: Option<String>,
    /// The layers' full names in source order.
    layers: Vec<String>,
    seen: HashSet<String>,
    dropped: Dropped,
}

impl Css<'_> {
    fn text(&mut self, t: String) -> Rule {
        self.bytes += t.len();
        Rule::Text(t)
    }

    /// A stylesheet, or the block of a rule: in a style rule (`parent`), its declarations
    /// become rules of the parent's selectors, in order with its nested rules.
    fn block(&mut self, cvs: &[Cv], parent: Option<&Parent>, list: List) -> Vec<Rule> {
        let (mut out, mut decls) = (Vec::new(), Vec::new());
        for (head, body) in items(cvs, list) {
            if self.bytes > MAX_PLUGIN_CSS_BYTES {
                break;
            }
            let rules = match (head, body) {
                ([Cv::T(T::At(name)), prelude @ ..], _) => self.at_rule(name, trim(prelude), body, parent),
                (_, Some(b)) => match self.selectors(head, parent) {
                    Some(p) => self.block(b, Some(&p), List::Decls),
                    None => {
                        self.dropped.add("rule", || brief(head));
                        continue;
                    }
                },
                (_, None) => {
                    match (parent, self.decl(head, parent.is_some_and(|p| p.unmeasured))) {
                        (Some(_), Some(d)) => decls.push(d),
                        (Some(_), None) => self.dropped.add("declaration", || brief(head)),
                        (None, _) => self.dropped.add("rule", || brief(head)),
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
        let outer = self.layer.clone();
        let head = match (name.as_str(), body, self.layers(prelude)) {
            ("media" | "supports", Some(_), _) if plain(prelude) => {
                let mut h = format!("@{name} ");
                write(&mut h, prelude);
                h
            }
            ("layer", None, Some(names)) if parent.is_none() && !names.is_empty() => {
                self.order(&names);
                let t = format!("@layer {};", names.join(","));
                return vec![self.text(t)];
            }
            ("layer", Some(_), Some(names)) if names.len() <= 1 => {
                self.order(&names);
                // In an anonymous layer, no name can be reached.
                self.layer = names.first().zip(outer.as_deref()).map(|(n, o)| layer_path(o, n));
                let head = names.first().map_or("@layer".into(), |n| format!("@layer {n}"));
                #[cfg(test)]
                let head = if FAULT.get().0 { head.trim_end().to_owned() } else { head };
                head
            }
            ("keyframes", Some(b), _) if parent.is_none() => return self.keyframes(prelude, b).into_iter().collect(),
            _ => {
                self.dropped.add("rule", || format!("@{name}"));
                return vec![];
            }
        };
        let inner = self.block(body.unwrap_or_default(), parent, if parent.is_some() { List::Decls } else { List::Rules });
        self.layer = outer;
        if inner.is_empty() {
            vec![]
        } else {
            vec![Rule::Group(head, inner)]
        }
    }

    /// Note `@layer` names in source order, with their full names.
    fn order(&mut self, names: &[String]) {
        let Some(outer) = &self.layer else { return };
        for n in names {
            let full = layer_path(outer, n);
            if self.seen.insert(full.clone()) {
                self.layers.push(full);
            }
        }
    }

    /// `@layer` names, the first segment of each prefixed, as written; none for an anonymous layer.
    fn layers(&self, cvs: &[Cv]) -> Option<Vec<String>> {
        if cvs.is_empty() {
            return Some(Vec::new());
        }
        let mut names = Vec::new();
        for part in cvs.split(|c| *c == Cv::T(T::Comma)) {
            let (part, mut out) = (trim(part), String::new());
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
            names.push(out);
        }
        Some(names)
    }

    fn keyframes(&mut self, prelude: &[Cv], body: &[Cv]) -> Option<Rule> {
        let [Cv::T(T::Ident(name) | T::Str(name))] = prelude else {
            self.dropped.add("rule", || "@keyframes".into());
            return None;
        };
        let mut out = String::from("@keyframes ");
        ident(&mut out, &format!("{}{name}", self.v.prefix), true);
        out.push('{');
        for (head, body) in items(body, List::Rules) {
            let sels: Option<Vec<String>> = trim(head)
                .split(|c| *c == Cv::T(T::Comma))
                .map(|s| match trim(s) {
                    [Cv::T(T::Ident(k))] if k.eq_ignore_ascii_case("from") || k.eq_ignore_ascii_case("to") => Some(k.to_ascii_lowercase()),
                    [Cv::T(T::Pct(r))] => Some(format!("{r}%")),
                    _ => None,
                })
                .collect();
            let (Some(b), Some(sels)) = (body, sels) else {
                self.dropped.add("rule", || brief(head));
                continue;
            };
            let mut decls = Vec::new();
            for (h, b) in items(b, List::Decls) {
                match (b, self.decl(h, false)) {
                    (None, Some(d)) => decls.push(d),
                    _ => self.dropped.add("declaration", || brief(h)),
                }
            }
            let _ = write!(out, "{}{{{}}}", sels.join(","), decls.join(";"));
        }
        out.push('}');
        self.bytes += out.len();
        Some(Rule::Keyframes(out))
    }

    /// One declaration, or `None` to drop it; `unmeasured`: of a rule for a pseudo-element the paint
    /// budget does not measure.
    fn decl(&mut self, cvs: &[Cv], unmeasured: bool) -> Option<String> {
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
        let mut name = if name.starts_with("--") { name.clone() } else { name.to_ascii_lowercase() };
        if unmeasured && budgeted(&name, value) {
            // a `background` of colours and `var()`s is its colour there (a `var()` holding an image is then no value)
            let colour = |c: &Cv| match c {
                Cv::T(T::Url(_)) => false,
                Cv::Func(n, _) => n.eq_ignore_ascii_case("var") || COLOUR_FUNCTIONS.contains(&n.to_ascii_lowercase().as_str()),
                _ => true,
            };
            if name != "background" || !value.iter().all(colour) {
                return None;
            }
            name = "background-color".into();
        }
        let mut out = vec![Cv::T(T::Ident(name.clone())), Cv::T(T::Colon)];
        out.extend(self.v.value(&name, value)?);
        if important {
            out.extend([Cv::T(T::Delim('!')), Cv::T(T::Ident("important".into()))]);
        }
        let mut s = String::new();
        write(&mut s, &out);
        #[cfg(test)]
        if FAULT.get().1 {
            s.push('}');
        }
        // Read back, it is this one declaration.
        (parse(&s) == out).then_some(s)
    }

    /// A style rule's selector list: each complex selector parsed and flattened, or dropped.
    /// `None` when none is left.
    fn selectors(&mut self, cvs: &[Cv], parent: Option<&Parent>) -> Option<Parent> {
        let (mut sels, mut count, mut depth) = (Vec::new(), 0, 0);
        for part in cvs.split(|c| *c == Cv::T(T::Comma)) {
            match self.complex(part, parent.is_some()).and_then(|c| flatten(c, parent, &mut self.expanded)) {
                Some((c, n, d)) => {
                    count += n;
                    depth = depth.max(d);
                    sels.push(c);
                }
                None => self.dropped.add("selector", || brief(part)),
            }
        }
        if sels.is_empty() {
            return None;
        }
        let mut text = String::new();
        write_list(&mut text, &sels, true);
        let unmeasured = sels.iter().any(unmeasured);
        Some(Parent { sels, count, depth, text, unmeasured })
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
            [Cv::T(T::Hash(n, true)), ..] if is_id(n) => (Simple::Id(format!("{}{n}", self.v.prefix)), 1),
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
