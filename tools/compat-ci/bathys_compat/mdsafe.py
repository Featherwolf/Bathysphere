# SPDX-License-Identifier: GPL-2.0-or-later
"""GitHub-flavoured markdown from untrusted text.

Everything compat-ci reports about a Steam build (file names, class names, bindings, code
snippets, the reasons it composes from them) comes from Steam's files as extracted by
SteamTracking, so it is untrusted. An issue body must not let that text mention a user,
reference an issue or commit, form a link, an image or HTML, or break out of the table cell
or code block it is in. Three ways to put it into markdown:

* `fence(s)`: a fenced code block. The fence is one backtick longer than the longest backtick
  run inside, so no line of the snippet can close it. Nothing inside a code block is a
  mention, reference, link or HTML. Used for every code snippet.
* `code(s)`: an inline code span, for short identifiers (file, class or binding names) in
  tables. Same fence rule; newlines become spaces; `|` is escaped when the span is in a table.
* `text(s)`: plain text, one line. Markdown and HTML punctuation is backslash-escaped, `&` too
  (so `&#64;` cannot decode to `@`), a leading list, quote or setext marker is escaped, and the
  patterns GitHub links or replaces after rendering (mentions, `#1`, `GH-1`, `owner/repo#1`,
  hex runs that could be commit hashes, URLs, `www.`, e-mail addresses, `:emoji:` shortcodes)
  get a WORD JOINER (U+2060) inserted: backslash escapes do not stop those, because GitHub finds
  them in the rendered text.

All three first remove control characters (Unicode categories Cc, Cf, Zl, Zp, Co, Cs, Cn:
NUL, bidi overrides such as U+202E, zero-width characters), turn lone surrogates into U+FFFD
and cap the length, before anything is scanned, so a 1 MB line costs no more than a short one.
"""
from __future__ import annotations

import html as _html
import re
import unicodedata

WJ = "\u2060"
_DROP = frozenset(("Cc", "Cf", "Zl", "Zp", "Co", "Cs", "Cn"))
_NEWLINES = frozenset("\n\r\x0b\x0c\x1c\x1d\x1e\x85\u2028\u2029")
ELLIPSIS = "\u2026"


def strip(s: object, *, newlines: bool = False, limit: int | None = None) -> str:
    """Remove control, format (bidi, zero-width), private-use, surrogate and unassigned
    characters. Tabs become a space; line breaks become `\\n` if `newlines`, else a space.
    With `limit`, only about the first `limit` characters are looked at."""
    if s is None:
        return ""
    if not isinstance(s, str):
        s = str(s)
    if limit is not None:
        s = s[:max(0, limit) * 2 + 8]
    out = []
    prev_cr = False
    for ch in s:
        if ch == "\n" and prev_cr:
            prev_cr = False
            continue
        prev_cr = ch == "\r"
        if ch in _NEWLINES:
            out.append("\n" if newlines else " ")
            continue
        if ch == "\t":
            out.append(" ")
            continue
        o = ord(ch)
        if 0xD800 <= o <= 0xDFFF:
            out.append("\ufffd")
            continue
        if unicodedata.category(ch) in _DROP:
            continue
        out.append(ch)
    return "".join(out)


def cap(s: str, limit: int) -> str:
    return s if len(s) <= limit else s[:max(0, limit - 1)] + ELLIPSIS


# ---------------------------------------------------------------------------- plain text
_ESCAPE = re.compile(r"([\\`*_{}\[\]()<>#!|~&$])")
_LEADING_MARK = re.compile(r"^[-+=>]")
_LEADING_NUM = re.compile(r"^([0-9]{1,9})([.)])")
_MENTION = re.compile(r"@(?=[A-Za-z0-9_])")
_NUMREF = re.compile(r"#(?=[0-9])")
_GH = re.compile(r"(?i)(\bgh\\?-)(?=[0-9])")
_SCHEME = re.compile(r"(?i)([a-z][a-z0-9+.\\-]{0,30}):(?=\\?/)")
_WWW = re.compile(r"(?i)\b(www)(?=\\?\.)")
_EMOJI = re.compile(r":(?=[A-Za-z0-9_+\-]{1,40}:)")
_HEX = re.compile(r"(?<![0-9A-Za-z])[0-9a-fA-F]{7,}(?![0-9A-Za-z])")


def defang(s: str) -> str:
    """Break the patterns GitHub turns into mentions, references or links in rendered text."""
    s = _MENTION.sub("@" + WJ, s)
    s = _NUMREF.sub("#" + WJ, s)
    s = _GH.sub(lambda m: m.group(1) + WJ, s)
    s = _SCHEME.sub(lambda m: m.group(1) + ":" + WJ, s)
    s = _WWW.sub(lambda m: m.group(1) + WJ, s)
    s = _HEX.sub(lambda m: WJ.join(m.group(0)[i:i + 4] for i in range(0, len(m.group(0)), 4)), s)
    s = _EMOJI.sub(":" + WJ, s)
    return s


def text(s: object, limit: int = 300) -> str:
    """Untrusted text as inert markdown: one line, no markup, no mentions, references or links."""
    t = cap(" ".join(strip(s, limit=limit).split()), limit)
    t = _ESCAPE.sub(r"\\\1", t)
    # the text may start a line: no list item, quote or setext marker there
    t = _LEADING_MARK.sub(lambda m: "\\" + m.group(0), t)
    t = _LEADING_NUM.sub(r"\1\\\2", t)
    return defang(t)


def html_text(s: object, limit: int = 200) -> str:
    """Text inside an HTML element we write ourselves (e.g. `<summary>`)."""
    t = cap(" ".join(strip(s, limit=limit).split()), limit)
    return defang(_html.escape(t, quote=True))


# ---------------------------------------------------------------------------- code
def _longest_backticks(s: str) -> int:
    return max((len(m.group(0)) for m in re.finditer(r"`+", s)), default=0)


def code(s: object, limit: int = 120, *, table: bool = False) -> str:
    """An inline code span. In a table cell (`table=True`) `|` is escaped, which GFM unescapes
    inside a code span; elsewhere it stays as is (a backslash would show)."""
    t = cap(strip(s, limit=limit), limit)
    if not t.strip():
        return "(empty)"
    if table:
        t = t.replace("|", "\\|")
    fence = "`" * (_longest_backticks(t) + 1)
    pad = " " if t[0] in "` " or t[-1] in "` " else ""
    return f"{fence}{pad}{t}{pad}{fence}"


def fence(s: object, *, info: str = "text", max_lines: int = 8, max_line: int = 200) -> str:
    """A fenced code block holding untrusted text, cut to `max_lines` lines of `max_line` chars."""
    raw = s if isinstance(s, str) else ("" if s is None else str(s))
    raw = raw[:max_lines * (max_line * 2 + 10) + 16]
    lines = strip(raw, newlines=True).split("\n")
    cut = len(lines) > max_lines
    lines = [cap(x.rstrip(), max_line) for x in lines[:max_lines]]
    if cut:
        lines.append(ELLIPSIS)
    body = "\n".join(lines)
    f = "`" * max(3, _longest_backticks(body) + 1)
    info = re.sub(r"[^a-z0-9+-]", "", info.lower())[:20]
    return f"{f}{info}\n{body}\n{f}"


def is_safe_word(s: object, pattern: str) -> bool:
    """True when `s` is a string that fully matches `pattern` (for ids we may print bare)."""
    return isinstance(s, str) and re.fullmatch(pattern, s) is not None
