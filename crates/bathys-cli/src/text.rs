// SPDX-License-Identifier: GPL-2.0-or-later
//! Terminal-safe output (SPEC §4 Consent): every string that comes from hostd or a plugin is
//! printed with code points outside printable ASCII escaped as `\u{…}`, so a plugin can never
//! send ESC, a C1 control, a bidirectional override or a look-alike letter to the terminal.
//! `--json` output is ASCII-only JSON (non-ASCII as `\uXXXX`), for the same reason.

use serde_json::Value;

/// Escape a string for the terminal: printable ASCII stays, `\` becomes `\\`, everything else
/// becomes `\u{<hex>}`.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            c => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
        }
    }
    out
}

/// The last line of defence for everything the CLI writes to the terminal: control characters
/// (Unicode Cc, Cf, Zl, Zp, Co, Cs and Cn; so ESC, C1 controls, bidirectional overrides and
/// zero-width characters) other than newline and tab become `\u{…}`. Text that is already
/// escaped passes unchanged; host-written text keeps its letters (`§`, `°`, `—`).
pub fn terminal_safe(s: &str) -> std::borrow::Cow<'_, str> {
    let bad = |c: char| c != '\n' && c != '\t' && bathys_proto::rules::is_control(c);
    if !s.chars().any(bad) {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if bad(c) {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Escape and cut to `max` characters (marking the cut).
pub fn esc_cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        esc(s)
    } else {
        format!("{}...", esc(&s.chars().take(max).collect::<String>()))
    }
}

/// A JSON value's string or `?`, escaped.
pub fn s(v: &Value) -> String {
    match v {
        Value::String(s) => esc(s),
        Value::Null => "-".into(),
        other => esc(&other.to_string()),
    }
}

/// Pretty JSON with every non-ASCII character written as `\uXXXX`.
pub fn ascii_json(v: &Value) -> String {
    let t = serde_json::to_string_pretty(v).unwrap_or_default();
    let mut out = String::with_capacity(t.len());
    for c in t.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes() {
        assert_eq!(esc("Plain name 1.0"), "Plain name 1.0");
        assert_eq!(esc("a\u{1b}[31mred"), "a\\u{1b}[31mred");
        assert_eq!(esc("caf\u{e9} \u{202e}x"), "caf\\u{e9} \\u{202e}x");
        assert_eq!(esc("\u{9b}2J"), "\\u{9b}2J");
        assert_eq!(esc("a\\b\nc"), "a\\\\b\\u{a}c");
        assert_eq!(esc_cut("abcdef", 3), "abc...");
        let j = ascii_json(&serde_json::json!({"n": "\u{1b}\u{9b}\u{e9}\u{1f600}"}));
        assert!(j.is_ascii());
        assert!(
            j.contains("\\u001b") && j.contains("\\u009b") && j.contains("\\u00e9") && j.contains("\\ud83d\\ude00")
        );
        assert_eq!(serde_json::from_str::<Value>(&j).unwrap()["n"], "\u{1b}\u{9b}\u{e9}\u{1f600}");
        assert_eq!(
            terminal_safe("SPEC \u{a7}1 at 90 \u{b0}C \u{2014} ok\n\tnext"),
            "SPEC \u{a7}1 at 90 \u{b0}C \u{2014} ok\n\tnext"
        );
        assert_eq!(
            terminal_safe("unknown variant `a\u{1b}[2J\u{202e}\u{9b}`"),
            "unknown variant `a\\u{1b}[2J\\u{202e}\\u{9b}`"
        );
        assert_eq!(terminal_safe(&esc("x\u{1b}")), esc("x\u{1b}"), "already escaped text passes unchanged");
    }
}
