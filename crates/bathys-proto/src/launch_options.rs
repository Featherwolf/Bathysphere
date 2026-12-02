// SPDX-License-Identifier: MIT
//! Steam launch options: the host's parser and rewriter for `steam.apps.launchOptions.*` (§5.3).
//!
//! hostd reads an app's whole launch-options string, reports the variables and arguments the
//! plugin declared (`managed`), and rewrites only those. `schemas/fixtures/launch-options/` holds
//! input, operation and expected-text cases (OXP3Deck's cases included, adapted to these rules);
//! this implementation and every other one are tested against them.
//!
//! Parsing ([`parse`]):
//! * With `%command%` in the text, the text is split into POSIX shell words, keeping quotes as
//!   written. Exactly one word must equal `%command%` and no other part of the text may contain
//!   it; otherwise, or with an unclosed quote or a trailing backslash, the result is
//!   [`LaunchWarning::Unparsed`]. Before `%command%`, `NAME=value` words are variables and other
//!   words are wrapper words ([`LaunchWarning::Wrapper`]); an unquoted operator before it is
//!   unparsed. The arguments are the words after it up to the first unquoted control operator
//!   (`;` `&` `|` `(` `)` `<` `>` and the forms starting with them such as `&&` `||` `>>`, a
//!   digit-only word directly followed by `<` or `>` such as `2>`, a newline, or a `#` starting a
//!   word, which begins a shell comment); that operator and everything after it is the tail
//!   ([`LaunchWarning::Tail`]), kept verbatim.
//! * Without `%command%`, the text is split the way Steam splits game arguments: whitespace
//!   separates words, `'` and `"` group and are removed, `\` is literal; every word is an
//!   argument. An unclosed quote is unparsed.
//!
//! Rewriting ([`apply`]): `vars` maps names to a value (replace in place; with several copies the
//! last is replaced and the earlier ones removed; a new variable goes at the start, new ones in
//! name order) or `null` (remove every copy); `args.add` appends declared arguments not yet
//! present, before the tail; `args.remove` removes them. Every other word keeps its text and
//! order. When the result has variables and the text had no `%command%`, `%command%` is inserted
//! after them and each existing argument is re-quoted as one single-quoted shell word unless it
//! matches `^[A-Za-z0-9_./=:,+@%^-]+$`. Words are joined with one space; an unchanged result
//! returns the text byte for byte; a result over 4,096 bytes is refused.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::manifest::{LaunchOptionsDecl, LaunchVarAllowlist};
use crate::rpc::broker::{ArgsChange, LaunchOptionsInfo, ManagedOptions};
use crate::rpc::{ErrorCode, RpcError};

/// The `%command%` placeholder.
pub const COMMAND: &str = "%command%";

/// A `steam.apps.launchOptions.get` warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchWarning {
    /// The text could not be parsed; `set` is refused (`EINVAL`) until the user fixes it.
    Unparsed,
    /// A non-assignment word before `%command%`.
    Wrapper,
    /// A control operator after `%command%`; the tail is kept verbatim.
    Tail,
    /// Read from `localconfig.vdf` while Steam runs; may be stale (set by hostd).
    FromFile,
}

/// What a word before `%command%` is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadWord {
    /// `NAME=value` (`value` with quotes removed).
    Var {
        /// The word as written.
        raw: String,
        /// Variable name.
        name: String,
        /// Value after quote removal.
        value: String,
    },
    /// Any other word (a wrapper such as `gamemoderun`).
    Wrapper {
        /// The word as written.
        raw: String,
    },
}

impl HeadWord {
    fn raw(&self) -> &str {
        match self {
            HeadWord::Var { raw, .. } | HeadWord::Wrapper { raw } => raw,
        }
    }
}

/// One argument word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgWord {
    /// The word as written (quotes kept).
    pub raw: String,
    /// Its value (quotes removed).
    pub value: String,
}

/// A parsed launch-options string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The text contained `%command%` (and parsed).
    pub has_command: bool,
    /// Words before `%command%`.
    pub head: Vec<HeadWord>,
    /// Arguments.
    pub args: Vec<ArgWord>,
    /// The tail from the first control operator after `%command%`, verbatim.
    pub tail: Option<String>,
    /// The tail follows the previous word with no whitespace (`-x|tee`): a rewrite keeps it glued.
    pub tail_glued: bool,
}

/// The text cannot be parsed ([`LaunchWarning::Unparsed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the launch options cannot be parsed (unclosed quote, a misplaced %command% or an operator before it)")]
pub struct Unparsed;

fn is_op(c: char) -> bool {
    matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>' | '\n' | '\r')
}

fn is_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && (b[0].is_ascii_alphabetic() || b[0] == b'_') && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// Scan one POSIX shell word starting at `i` (not a blank or operator). Returns (raw end, value).
fn shell_word(chars: &[(usize, char)], mut i: usize) -> Result<(usize, String), Unparsed> {
    let mut value = String::new();
    while i < chars.len() {
        let c = chars[i].1;
        match c {
            ' ' | '\t' => break,
            c if is_op(c) => break,
            '\'' => {
                let close = chars[i + 1..].iter().position(|&(_, x)| x == '\'').ok_or(Unparsed)?;
                value.extend(chars[i + 1..i + 1 + close].iter().map(|&(_, x)| x));
                i += close + 2;
            }
            '"' => {
                i += 1;
                loop {
                    let &(_, x) = chars.get(i).ok_or(Unparsed)?;
                    match x {
                        '"' => break,
                        '\\' if matches!(chars.get(i + 1).map(|p| p.1), Some('$' | '`' | '"' | '\\')) => {
                            value.push(chars[i + 1].1);
                            i += 2;
                        }
                        '\\' if chars.get(i + 1).map(|p| p.1) == Some('\n') => i += 2,
                        _ => {
                            value.push(x);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '\\' => {
                let &(_, next) = chars.get(i + 1).ok_or(Unparsed)?;
                if next != '\n' {
                    value.push(next);
                }
                i += 2;
            }
            c => {
                value.push(c);
                i += 1;
            }
        }
    }
    Ok((i, value))
}

/// Parse with the POSIX rules (text contains `%command%`).
fn parse_shell(text: &str) -> Result<Parsed, Unparsed> {
    if text.matches(COMMAND).count() != 1 {
        return Err(Unparsed);
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let byte_at = |i: usize| chars.get(i).map_or(text.len(), |p| p.0);
    let mut head = Vec::new();
    let mut args = Vec::new();
    let mut tail = None;
    let mut tail_glued = false;
    let mut seen_command = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].1;
        if c == ' ' || c == '\t' {
            i += 1;
            continue;
        }
        let op_here = is_op(c) || c == '#';
        if !op_here {
            let (end, value) = shell_word(&chars, i)?;
            let raw = &text[byte_at(i)..byte_at(end)];
            // `2>file`: a digit-only word directly followed by a redirection is an IO number.
            let io_number = raw.bytes().all(|b| b.is_ascii_digit()) && matches!(chars.get(end).map(|p| p.1), Some('<' | '>'));
            if !io_number {
                if !seen_command {
                    if raw == COMMAND {
                        seen_command = true;
                    } else if let Some((name, _)) = raw.split_once('=').filter(|(n, _)| is_name(n)) {
                        let value = value[name.len() + 1..].to_owned();
                        head.push(HeadWord::Var { raw: raw.to_owned(), name: name.to_owned(), value });
                    } else {
                        head.push(HeadWord::Wrapper { raw: raw.to_owned() });
                    }
                } else {
                    args.push(ArgWord { raw: raw.to_owned(), value });
                }
                i = end;
                continue;
            }
        }
        // An operator, a comment or an IO number.
        if !seen_command {
            return Err(Unparsed);
        }
        tail = Some(text[byte_at(i)..].to_owned());
        tail_glued = text[..byte_at(i)].chars().last().is_some_and(|c| !c.is_whitespace());
        // Quotes in the tail must still balance (the whole text is one shell line).
        let mut j = i;
        while j < chars.len() {
            let c = chars[j].1;
            if c == ' ' || c == '\t' || is_op(c) {
                j += 1;
                continue;
            }
            let (end, _) = shell_word(&chars, j)?;
            j = end;
        }
        break;
    }
    if !seen_command {
        return Err(Unparsed);
    }
    Ok(Parsed { has_command: true, head, args, tail, tail_glued })
}

/// Parse the way Steam splits game arguments (no `%command%`).
fn parse_steam(text: &str) -> Result<Parsed, Unparsed> {
    let mut args = Vec::new();
    let mut raw = String::new();
    let mut value = String::new();
    let mut in_word = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => {
                if in_word {
                    args.push(ArgWord { raw: std::mem::take(&mut raw), value: std::mem::take(&mut value) });
                    in_word = false;
                }
            }
            '\'' | '"' => {
                in_word = true;
                raw.push(c);
                loop {
                    let x = chars.next().ok_or(Unparsed)?;
                    raw.push(x);
                    if x == c {
                        break;
                    }
                    value.push(x);
                }
            }
            c => {
                in_word = true;
                raw.push(c);
                value.push(c);
            }
        }
    }
    if in_word {
        args.push(ArgWord { raw, value });
    }
    Ok(Parsed { has_command: false, head: Vec::new(), args, tail: None, tail_glued: false })
}

/// Parse a launch-options string.
pub fn parse(text: &str) -> Result<Parsed, Unparsed> {
    if text.contains(COMMAND) {
        parse_shell(text)
    } else {
        parse_steam(text)
    }
}

impl Parsed {
    /// The parse warnings (`wrapper`, `tail`).
    pub fn warnings(&self) -> Vec<LaunchWarning> {
        let mut w = Vec::new();
        if self.head.iter().any(|h| matches!(h, HeadWord::Wrapper { .. })) {
            w.push(LaunchWarning::Wrapper);
        }
        if self.tail.is_some() {
            w.push(LaunchWarning::Tail);
        }
        w
    }

    /// The value of variable `name` (the last copy wins, as in a shell).
    pub fn var(&self, name: &str) -> Option<&str> {
        self.head.iter().rev().find_map(|h| match h {
            HeadWord::Var { name: n, value, .. } if n == name => Some(value.as_str()),
            _ => None,
        })
    }

    /// The declared variables and arguments present.
    pub fn managed(&self, decl: &LaunchOptionsDecl) -> ManagedOptions {
        let mut out = ManagedOptions::default();
        for v in &decl.vars {
            if let Some(value) = self.var(&v.name) {
                out.vars.insert(v.name.clone(), value.to_owned());
            }
        }
        for a in &self.args {
            if decl.has_arg(&a.value) && !out.args.contains(&a.value) {
                out.args.push(a.value.clone());
            }
        }
        out
    }
}

/// The `steam.apps.launchOptions.get` result for `text` (`from_file`: read from
/// `localconfig.vdf` while Steam runs).
pub fn get(text: &str, decl: &LaunchOptionsDecl, from_file: bool) -> LaunchOptionsInfo {
    let (managed, mut warnings) = match parse(text) {
        Ok(p) => (p.managed(decl), p.warnings()),
        Err(Unparsed) => (ManagedOptions::default(), vec![LaunchWarning::Unparsed]),
    };
    if from_file {
        warnings.push(LaunchWarning::FromFile);
    }
    LaunchOptionsInfo { text: text.to_owned(), managed, warnings }
}

/// Re-quote a game argument as one shell word.
pub fn quote_arg(value: &str) -> String {
    let safe = !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./=:,+@%^-".contains(&b));
    if safe {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Apply a `steam.apps.launchOptions.set` to `text` (§5.3). Errors: unparsed text, a value that
/// fails its patterns, an argument in both `add` and `remove`, or a result over 4,096 bytes →
/// `EINVAL`; an undeclared variable or argument → `EPERM`.
pub fn apply(
    text: &str,
    decl: &LaunchOptionsDecl,
    allowlist: &LaunchVarAllowlist,
    vars: &BTreeMap<String, Option<String>>,
    args: &ArgsChange,
) -> Result<String, RpcError> {
    let p = parse(text).map_err(|e| RpcError::new(ErrorCode::Einval, e.to_string()))?;
    let add = args.add.as_deref().unwrap_or_default();
    let remove = args.remove.as_deref().unwrap_or_default();
    for name in vars.keys() {
        if decl.var(name).is_none() {
            return Err(RpcError::new(ErrorCode::Eperm, format!("variable `{name}` is not declared in launchOptions")));
        }
    }
    for a in add.iter().chain(remove) {
        if !decl.has_arg(a) {
            return Err(RpcError::new(ErrorCode::Eperm, format!("argument `{a}` is not declared in launchOptions")));
        }
    }
    for (name, value) in vars {
        if let (Some(value), Some(d)) = (value, decl.var(name)) {
            if !allowlist.value_allowed(name, &d.values, value) {
                return Err(RpcError::new(ErrorCode::Einval, format!("value for `{name}` does not match its patterns")));
            }
        }
    }
    if let Some(a) = add.iter().find(|a| remove.contains(a)) {
        return Err(RpcError::new(ErrorCode::Einval, format!("argument `{a}` is both added and removed")));
    }

    let mut head: Vec<HeadWord> = p.head.clone();
    let mut new_vars = Vec::new();
    for (name, value) in vars {
        let at: Vec<usize> =
            head.iter().enumerate().filter(|(_, h)| matches!(h, HeadWord::Var { name: n, .. } if n == name)).map(|(i, _)| i).collect();
        match value {
            None => head.retain(|h| !matches!(h, HeadWord::Var { name: n, .. } if n == name)),
            Some(v) => {
                let word = HeadWord::Var { raw: format!("{name}={v}"), name: name.clone(), value: v.clone() };
                match at.last() {
                    Some(&last) => {
                        head[last] = word;
                        let mut idx = 0;
                        head.retain(|_| {
                            let keep = !at.contains(&idx) || idx == last;
                            idx += 1;
                            keep
                        });
                    }
                    None => new_vars.push(word),
                }
            }
        }
    }
    new_vars.extend(head);
    let head = new_vars;

    let mut arg_words = p.args.clone();
    arg_words.retain(|a| !remove.contains(&a.value));
    for a in add {
        if !arg_words.iter().any(|w| &w.value == a) {
            arg_words.push(ArgWord { raw: a.clone(), value: a.clone() });
        }
    }

    let head_raw: Vec<&str> = head.iter().map(HeadWord::raw).collect();
    let old_head_raw: Vec<&str> = p.head.iter().map(HeadWord::raw).collect();
    let args_raw: Vec<&str> = arg_words.iter().map(|a| a.raw.as_str()).collect();
    let old_args_raw: Vec<&str> = p.args.iter().map(|a| a.raw.as_str()).collect();
    if head_raw == old_head_raw && args_raw == old_args_raw {
        return Ok(text.to_owned());
    }

    let mut words: Vec<String> = head_raw.iter().map(|s| (*s).to_owned()).collect();
    if p.has_command {
        words.push(COMMAND.to_owned());
        words.extend(args_raw.iter().map(|s| (*s).to_owned()));
        if let Some(t) = &p.tail {
            match words.last_mut() {
                Some(last) if p.tail_glued => last.push_str(t),
                _ => words.push(t.clone()),
            }
        }
    } else if !words.is_empty() {
        words.push(COMMAND.to_owned());
        words.extend(arg_words.iter().map(|a| quote_arg(&a.value)));
    } else {
        words.extend(args_raw.iter().map(|s| (*s).to_owned()));
    }
    let out = words.join(" ");
    if out.len() > crate::rpc::broker::limits::LAUNCH_OPTIONS_MAX_BYTES {
        return Err(RpcError::new(ErrorCode::Einval, "the launch options would be longer than 4096 bytes"));
    }
    // Fail closed: what hostd writes must parse back with one exact `%command%` word. A Steam-style
    // argument whose quotes hide it (`'%com'mand%` is the argument `%command%`) would otherwise
    // become a second `%command%` word, which Steam would replace with the game's command line too.
    if parse(&out).map_or(true, |q| !q.has_command && !out.is_empty() && !head.is_empty()) {
        return Err(RpcError::new(ErrorCode::Einval, "an argument would read as `%command%`; fix the launch options first"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{LaunchArgDecl, LaunchVarDecl};

    fn decl() -> LaunchOptionsDecl {
        LaunchOptionsDecl {
            vars: ["XESS", "XESS_FG", "MESA", "force_vk_vendor", "FSR", "FSR_FG"]
                .iter()
                .map(|n| LaunchVarDecl { name: (*n).into(), values: "^[A-Za-z0-9.-]{1,16}$".into() })
                .collect(),
            args: vec![LaunchArgDecl { value: "-dx12".into() }, LaunchArgDecl { value: "--launcher-skip".into() }],
        }
    }

    #[test]
    fn an_argument_that_reads_as_command_is_refused() {
        // Steam-style splitting removes the quotes: the argument is `%command%`, which re-quoting
        // leaves bare (it matches the safe set), so the result would have two `%command%` words.
        assert_eq!(parse("'%com'mand%").unwrap().args[0].value, COMMAND);
        let e = set("'%com'mand% -x", &[("XESS", Some("1"))]).unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        assert_eq!(set("-x \"%comm\"and%", &[("XESS", Some("1"))]).unwrap_err().code, ErrorCode::Einval);
        // Without a var to insert, the text is only args and stays as written.
        assert!(apply("'%com'mand%", &decl(), &LaunchVarAllowlist::builtin(), &BTreeMap::new(), &ArgsChange::default()).is_ok());
    }

    fn set(text: &str, vars: &[(&str, Option<&str>)]) -> Result<String, RpcError> {
        let v = vars.iter().map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned))).collect();
        apply(text, &decl(), &LaunchVarAllowlist::builtin(), &v, &ArgsChange::default())
    }

    fn args(text: &str, add: &[&str], remove: &[&str]) -> Result<String, RpcError> {
        let a = ArgsChange {
            add: Some(add.iter().map(|s| (*s).to_owned()).collect()),
            remove: Some(remove.iter().map(|s| (*s).to_owned()).collect()),
        };
        apply(text, &decl(), &LaunchVarAllowlist::builtin(), &BTreeMap::new(), &a)
    }

    #[test]
    fn parses() {
        let p = parse("PROTON_LOG=1 XESS=\"latest\" gamemoderun %command% -dx11  --skip").unwrap();
        assert_eq!(p.var("XESS"), Some("latest"));
        assert_eq!(p.warnings(), vec![LaunchWarning::Wrapper]);
        assert_eq!(p.args.iter().map(|a| a.value.as_str()).collect::<Vec<_>>(), ["-dx11", "--skip"]);
        let p = parse("%command% -x 2>&1 | tee /tmp/log").unwrap();
        assert_eq!(p.tail.as_deref(), Some("2>&1 | tee /tmp/log"));
        let p = parse("%command% -x # note").unwrap();
        assert_eq!(p.tail.as_deref(), Some("# note"));
        let p = parse("%command% 'a|b'").unwrap();
        assert!(p.tail.is_none());
        for bad in [
            "%command% %command%",
            "'%command%'",
            "a%command%",
            "x; %command%",
            "%command% 'x",
            "FOO=\"x %command%",
            "%command% | grep '%command%'",
        ] {
            assert_eq!(parse(bad), Err(Unparsed), "{bad}");
        }
        let p = parse("-name \"Player One\" C:\\a.ini").unwrap();
        assert_eq!(p.args.iter().map(|a| a.value.as_str()).collect::<Vec<_>>(), ["-name", "Player One", "C:\\a.ini"]);
        assert_eq!(parse("-x \"a b"), Err(Unparsed));
    }

    #[test]
    fn rewrites() {
        assert_eq!(set("", &[("XESS", Some("latest"))]).unwrap(), "XESS=latest %command%");
        assert_eq!(set("-dx11 -novid", &[("XESS", Some("dp4a"))]).unwrap(), "XESS=dp4a %command% -dx11 -novid");
        assert_eq!(set("-name (Player One)", &[("XESS_FG", Some("3"))]).unwrap(), "XESS_FG=3 %command% -name '(Player' 'One)'");
        assert_eq!(set("-say \"it's\"", &[("XESS_FG", Some("3"))]).unwrap(), "XESS_FG=3 %command% -say 'it'\\''s'");
        assert_eq!(set("A=1 XESS_FG=2 B=2 %command%", &[("XESS_FG", Some("4"))]).unwrap(), "A=1 XESS_FG=4 B=2 %command%");
        assert_eq!(set("XESS=dp4a XESS=latest %command%", &[("XESS", Some("latest"))]).unwrap(), "XESS=latest %command%");
        assert_eq!(set("PROTON_LOG=1 %command%", &[("XESS", Some("1"))]).unwrap(), "XESS=1 PROTON_LOG=1 %command%");
        assert_eq!(set("XESS=latest %command% -dx11", &[("XESS", None)]).unwrap(), "%command% -dx11");
        let same = "  XESS=latest   %command%   -x ";
        assert_eq!(set(same, &[("XESS", Some("latest"))]).unwrap(), same);
        assert_eq!(args("%command% -x | tee l", &["-dx12"], &[]).unwrap(), "%command% -x -dx12 | tee l");
        assert_eq!(args("%command% -dx12 -x -dx12", &[], &["-dx12"]).unwrap(), "%command% -x");
        assert_eq!(args("-x", &["-dx12"], &[]).unwrap(), "-x -dx12");
        assert_eq!(set("x; %command%", &[("XESS", Some("1"))]).unwrap_err().code, ErrorCode::Einval);
        assert_eq!(set("%command%", &[("LD_PRELOAD", Some("x"))]).unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(set("%command%", &[("XESS", Some("a b"))]).unwrap_err().code, ErrorCode::Einval);
        assert_eq!(args("%command%", &["-other"], &[]).unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(args("%command%", &["-dx12"], &["-dx12"]).unwrap_err().code, ErrorCode::Einval);
        let long = format!("%command% {}", "a".repeat(4090));
        assert_eq!(set(&long, &[("XESS", Some("1"))]).unwrap_err().code, ErrorCode::Einval);
    }

    #[test]
    fn get_reports_managed_and_warnings() {
        let info = get("XESS=1 XESS=2 gamemoderun %command% -dx12 -dx12 | tee x", &decl(), true);
        assert_eq!(info.managed.vars.get("XESS").map(String::as_str), Some("2"));
        assert_eq!(info.managed.args, ["-dx12"]);
        assert_eq!(info.warnings, [LaunchWarning::Wrapper, LaunchWarning::Tail, LaunchWarning::FromFile]);
        let info = get("%command% 'x", &decl(), false);
        assert_eq!(info.warnings, [LaunchWarning::Unparsed]);
        assert!(info.managed.vars.is_empty());
        assert_eq!(serde_json::to_value(LaunchWarning::FromFile).unwrap(), "fromFile");
        assert_eq!(quote_arg("ok-1.0"), "ok-1.0");
        assert_eq!(quote_arg(""), "''");
        assert_eq!(quote_arg("$x"), "'$x'");
    }
}
