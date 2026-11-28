# SPDX-License-Identifier: GPL-2.0-or-later
"""A small, forgiving JavaScript/TypeScript scanner.

It understands just enough lexical structure (strings, template literals with `${}`
nesting, comments, regular-expression literals, brackets) to

* count the arguments of a call at a given `(` (`count_call_args`), the same way for
  minified code (`f(a,b)`) and formatter output with trailing commas (`f(\\n  a,\\n  b,\\n)`);
* blank out comments while keeping strings and line numbers (`blank_comments`), for the lint;
* tell whether a position is inside a literal or comment (`in_literal`; code inside a
  template's `${}` is code);
* list string/template/regex literals with their decoded values and blank their text
  (`literals`, `decode_string`, `mask_literals`), so the lint's identifier rules only ever
  see code and its key rules see what a string really says (`"Steam\\x43lient"`).

It never evaluates anything. Inputs are untrusted; malformed code degrades to "unknown"
(None) instead of raising.
"""
from __future__ import annotations

import re

_IDENT = re.compile(r"[A-Za-z0-9_$ -￿]+")
# After one of these, a `/` starts a regular expression literal, not a division.
_REGEX_AFTER_PUNCT = set("(,=:[!&|?{};+-*%<>~^")
_REGEX_AFTER_WORD = {"return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw",
                     "case", "do", "else", "yield", "await"}
# Tokens after which `++`/`--` is a postfix operator (the result is an operand, so a following
# `/` is a division: `f(i++/2, j/3)` has 2 arguments, not 1 argument holding a regex `/2, j/`).
_OPERAND_END = {"a", '"', ")", "]"}


def _incdec(src: str, j: int, last: str, last_word: str) -> str | None:
    """If src[j:j+2] is `++` or `--`, the `last` token state after it, else None."""
    c = src[j]
    if c not in "+-" or src[j + 1:j + 2] != c:
        return None
    if last in _OPERAND_END and not (last == "a" and last_word in _REGEX_AFTER_WORD):
        return ")"          # postfix: still an operand
    return c                # prefix: an operand follows


def _skip_quoted(src: str, i: int, end: int) -> int:
    """src[i] is ' or ". Return the index after the closing quote.

    A raw newline ends an unterminated string (JS strings cannot span lines), so a stray
    apostrophe, e.g. in JSX text, only affects one line.
    """
    q = src[i]
    j = i + 1
    while j < end:
        c = src[j]
        if c == "\\":
            j += 2
            continue
        if c == q:
            return j + 1
        if c == "\n":
            return j
        j += 1
    return end


def _skip_line_comment(src: str, i: int, end: int) -> int:
    j = src.find("\n", i, end)
    return end if j < 0 else j


def _skip_block_comment(src: str, i: int, end: int) -> int:
    j = src.find("*/", i + 2, end)
    return end if j < 0 else j + 2


def _skip_regex(src: str, i: int, end: int) -> int | None:
    """src[i] == '/' in a position where a regex literal may start. Return the index after
    the literal and its flags, or None if this is not a well-formed single-line literal."""
    j = i + 1
    in_class = False
    while j < end:
        c = src[j]
        if c == "\\":
            j += 2
            continue
        if c == "\n":
            return None
        if in_class:
            if c == "]":
                in_class = False
        elif c == "[":
            in_class = True
        elif c == "/":
            j += 1
            while j < end and (src[j].isalnum() or src[j] == "_" or src[j] == "$"):
                j += 1
            return j
        j += 1
    return None


def _skip_template(src: str, i: int, end: int) -> int:
    """src[i] == '`'. Return the index after the closing backtick (handles `${}` nesting)."""
    j = i + 1
    while j < end:
        c = src[j]
        if c == "\\":
            j += 2
            continue
        if c == "`":
            return j + 1
        if c == "$" and j + 1 < end and src[j + 1] == "{":
            j = _skip_code_block(src, j + 2, end)
            continue
        j += 1
    return end


def _skip_code_block(src: str, i: int, end: int) -> int:
    """Scan code starting at i (just after a `{`) up to and including the matching `}`."""
    depth = 1
    j = i
    last, last_word = "{", ""
    while j < end:
        c = src[j]
        if c in " \t\r\n":
            j += 1
            continue
        nxt = src[j + 1] if j + 1 < end else ""
        if c == "/" and nxt == "/":
            j = _skip_line_comment(src, j, end)
            continue
        if c == "/" and nxt == "*":
            j = _skip_block_comment(src, j, end)
            continue
        if c in "'\"":
            j = _skip_quoted(src, j, end)
            last = '"'
            continue
        if c == "`":
            j = _skip_template(src, j, end)
            last = '"'
            continue
        if c == "/" and _regex_allowed(last, last_word):
            r = _skip_regex(src, j, end)
            if r is not None:
                j = r
                last = '"'
                continue
        inc = _incdec(src, j, last, last_word)
        if inc is not None:
            last, last_word = inc, ""
            j += 2
            continue
        m = _IDENT.match(src, j)
        if m:
            last, last_word = "a", m.group(0)
            j = m.end()
            continue
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth == 0:
                return j + 1
        last, last_word = c, ""
        j += 1
    return end


def _regex_allowed(last: str, last_word: str) -> bool:
    if last in _REGEX_AFTER_PUNCT:
        return True
    if last == "a" and last_word in _REGEX_AFTER_WORD:
        return True
    return False


def count_call_args(src: str, i: int, limit: int = 400_000) -> tuple[int | None, bool]:
    """Count the top-level arguments of the call whose `(` is at src[i].

    Returns (count, spread). count is None if the argument list does not close within
    `limit` characters. spread is True when an argument is a spread (`...xs`), in which
    case the count says nothing about the arity. A trailing comma is not an argument.
    """
    if i >= len(src) or src[i] != "(":
        raise ValueError("count_call_args: src[i] must be '('")
    end = min(len(src), i + limit)
    depth = 0
    n = 0
    content = False
    spread = False
    j = i
    last, last_word = "(", ""
    while j < end:
        c = src[j]
        if c in " \t\r\n":
            j += 1
            continue
        nxt = src[j + 1] if j + 1 < end else ""
        if c == "/" and nxt == "/":
            j = _skip_line_comment(src, j, end)
            continue
        if c == "/" and nxt == "*":
            j = _skip_block_comment(src, j, end)
            continue
        if depth == 1 and not content and src.startswith("...", j):
            spread = True
            content = True
            last, last_word = ".", ""
            j += 3
            continue
        if c in "'\"":
            j = _skip_quoted(src, j, end)
            content = True
            last = '"'
            continue
        if c == "`":
            j = _skip_template(src, j, end)
            content = True
            last = '"'
            continue
        if c == "/" and _regex_allowed(last, last_word):
            r = _skip_regex(src, j, end)
            if r is not None:
                j = r
                content = True
                last = '"'
                continue
        inc = _incdec(src, j, last, last_word)
        if inc is not None:
            content = True
            last, last_word = inc, ""
            j += 2
            continue
        m = _IDENT.match(src, j)
        if m:
            content = True
            last, last_word = "a", m.group(0)
            j = m.end()
            continue
        if c in "([{":
            depth += 1
            if depth > 1:
                content = True
        elif c in ")]}":
            depth -= 1
            if depth == 0:
                return n + (1 if content else 0), spread
            if depth < 0:
                return None, spread
        elif c == "," and depth == 1:
            if content:
                n += 1
            content = False
        else:
            content = True
        last, last_word = c, ""
        j += 1
    return None, spread


def in_literal(src: str, pos: int, window: int = 4000) -> bool:
    """Is src[pos] inside a string, template literal text, regex literal or comment?

    Code inside a template literal's `${...}` is code, not text: in
    `` `secret=${await SteamClient.OpenVR.GetWebSecret()}` `` the call is a real call site.

    Lexes from the start of the line holding `pos` (at most `window` characters back, for
    minified one-line files). Strings cannot span lines, so the line start is a safe
    starting point except inside multi-line template literals or block comments, which
    are rare around call sites.
    """
    lo = max(0, pos - window)
    nl = src.rfind("\n", lo, pos)
    j = nl + 1 if nl >= 0 else lo
    try:
        state, _ = _lex_to(src, j, pos, block=False)
    except RecursionError:     # absurdly nested templates: say "literal" (not a call site)
        return True
    return bool(state)


def _lex_to(src: str, j: int, pos: int, block: bool) -> tuple[bool | None, int]:
    """Lex code from j towards pos. Returns (True, k) if pos lies in a literal or comment,
    (False, k) if pos is reached in code, and, for block=True (code inside `${`), (None, k)
    when the block's closing `}` is found at k-1 before pos."""
    n = len(src)
    depth = 0
    last, last_word = "(", ""
    while j < pos:
        c = src[j]
        if c in " \t\r\n":
            j += 1
            continue
        nxt = src[j + 1] if j + 1 < n else ""
        if c == "`":
            state, k = _template_to(src, j, pos)
            if state is not None:
                return state, k
            j = k
            last = '"'
            continue
        k = None
        if c == "/" and nxt == "/":
            k = _skip_line_comment(src, j, n)
        elif c == "/" and nxt == "*":
            k = _skip_block_comment(src, j, n)
        elif c in "'\"":
            k = _skip_quoted(src, j, n)
        elif c == "/" and _regex_allowed(last, last_word):
            k = _skip_regex(src, j, n)
        if k is not None:
            if k > pos:
                return True, k
            j = k
            last = '"'
            continue
        inc = _incdec(src, j, last, last_word)
        if inc is not None:
            last, last_word = inc, ""
            j += 2
            continue
        m = _IDENT.match(src, j)
        if m:
            last, last_word = "a", m.group(0)
            j = m.end()
            continue
        if block:
            if c in "([{":
                depth += 1
            elif c in ")]}":
                if depth == 0 and c == "}":
                    return None, j + 1
                depth -= 1
        last, last_word = c, ""
        j += 1
    return False, j


def _template_to(src: str, i: int, pos: int) -> tuple[bool | None, int]:
    """src[i] == '`'. (True, _) if pos lies in the template's text, (False, _) if in the code
    of one of its `${}` expressions, (None, k) if the template ends at k <= pos."""
    n = len(src)
    j = i + 1
    while j < n:
        if j >= pos:
            return True, j
        c = src[j]
        if c == "\\":
            j += 2
            continue
        if c == "`":
            return None, j + 1
        if c == "$" and j + 1 < n and src[j + 1] == "{":
            if j + 1 >= pos:
                return True, j
            state, k = _lex_to(src, j + 2, pos, block=True)
            if state is not None:
                return state, k
            j = k
            continue
        j += 1
    return True, n


def blank_comments(src: str) -> str:
    """Replace every comment with spaces (newlines kept), leaving code and strings intact,
    so that regexes run on the result report the right line and never match comments."""
    out = []
    j = 0
    end = len(src)
    last, last_word = "(", ""
    flush_from = 0
    while j < end:
        c = src[j]
        if c in " \t\r\n":
            j += 1
            continue
        nxt = src[j + 1] if j + 1 < end else ""
        if c == "/" and (nxt == "/" or nxt == "*"):
            k = _skip_line_comment(src, j, end) if nxt == "/" else _skip_block_comment(src, j, end)
            out.append(src[flush_from:j])
            out.append(re.sub(r"[^\n]", " ", src[j:k]))
            flush_from = j = k
            continue
        if c in "'\"":
            j = _skip_quoted(src, j, end)
            last = '"'
            continue
        if c == "`":
            j = _skip_template_blanking(src, j, end, out, flush_from)
            flush_from = j
            last = '"'
            continue
        if c == "/" and _regex_allowed(last, last_word):
            r = _skip_regex(src, j, end)
            if r is not None:
                j = r
                last = '"'
                continue
        inc = _incdec(src, j, last, last_word)
        if inc is not None:
            last, last_word = inc, ""
            j += 2
            continue
        m = _IDENT.match(src, j)
        if m:
            last, last_word = "a", m.group(0)
            j = m.end()
            continue
        last, last_word = c, ""
        j += 1
    out.append(src[flush_from:])
    return "".join(out)


def _skip_template_blanking(src: str, i: int, end: int, out: list, flush_from: int) -> int:
    """Like _skip_template, but comments inside `${}` are blanked too. Appends to `out`
    everything from flush_from up to the returned index."""
    k = _skip_template(src, i, end)
    chunk = src[i:k]
    if "/*" in chunk or "//" in chunk:
        # Rare: blank comments inside the embedded expressions only, by re-scanning them.
        pieces = []
        j = i + 1
        start = i
        while j < k:
            c = src[j]
            if c == "\\":
                j += 2
                continue
            if c == "$" and j + 1 < k and src[j + 1] == "{":
                e = _skip_code_block(src, j + 2, k)
                pieces.append(src[start:j + 2])
                pieces.append(blank_comments(src[j + 2:e - 1]) + src[e - 1:e])
                start = j = e
                continue
            j += 1
        pieces.append(src[start:k])
        out.append(src[flush_from:i])
        out.append("".join(pieces))
    else:
        out.append(src[flush_from:k])
    return k


# ---------------------------------------------------------------------------- literals (for the lint)
class Literal:
    """A string, template or regular-expression literal found by `literals()`.

    kind: "str" (quoted), "tpl" (template) or "regex". start/end: the span including the
    quotes/backticks/slashes. parts: the spans of the literal's text (for a template, the
    text between its `${}` expressions). value: the decoded text of a "str", or of a "tpl"
    without `${}`; None when the value is not static (a template with substitutions) or
    for a regex.
    """
    __slots__ = ("kind", "start", "end", "parts", "value")

    def __init__(self, kind: str, start: int, end: int, parts: list[tuple[int, int]], value: str | None):
        self.kind, self.start, self.end, self.parts, self.value = kind, start, end, parts, value

    def __repr__(self) -> str:
        return f"Literal({self.kind!r}, {self.start}, {self.end}, value={self.value!r})"


def literals(src: str) -> list[Literal]:
    """Every string, template and regex literal in `src` (which should have its comments
    blanked), including those nested in `${}` expressions, ordered by start."""
    out: list[Literal] = []
    try:
        _lex_literals(src, 0, len(src), out, block=False)
    except RecursionError:
        pass  # absurdly nested templates: report what was found so far
    out.sort(key=lambda x: x.start)
    return out


def _lex_literals(src: str, j: int, end: int, out: list, block: bool) -> int:
    depth = 0
    last, last_word = "(", ""
    while j < end:
        c = src[j]
        if c in " \t\r\n":
            j += 1
            continue
        nxt = src[j + 1] if j + 1 < end else ""
        if c == "/" and nxt == "/":
            j = _skip_line_comment(src, j, end)
            continue
        if c == "/" and nxt == "*":
            j = _skip_block_comment(src, j, end)
            continue
        if c in "'\"":
            k = _skip_quoted(src, j, end)
            closed = k - 1 > j and src[k - 1] == c
            body_end = k - 1 if closed else k
            out.append(Literal("str", j, k, [(j + 1, body_end)], decode_string(src[j + 1:body_end])))
            j = k
            last = '"'
            continue
        if c == "`":
            j = _lex_template_literal(src, j, end, out)
            last = '"'
            continue
        if c == "/" and _regex_allowed(last, last_word):
            r = _skip_regex(src, j, end)
            if r is not None:
                out.append(Literal("regex", j, r, [(j + 1, src.rfind("/", j + 1, r))], None))
                j = r
                last = '"'
                continue
        inc = _incdec(src, j, last, last_word)
        if inc is not None:
            last, last_word = inc, ""
            j += 2
            continue
        m = _IDENT.match(src, j)
        if m:
            last, last_word = "a", m.group(0)
            j = m.end()
            continue
        if block:
            if c in "([{":
                depth += 1
            elif c in ")]}":
                if depth == 0 and c == "}":
                    return j + 1
                depth -= 1
        last, last_word = c, ""
        j += 1
    return end


def _lex_template_literal(src: str, i: int, end: int, out: list) -> int:
    j = i + 1
    text_start = j
    parts: list[tuple[int, int]] = []
    subst = False
    while j < end:
        c = src[j]
        if c == "\\":
            j += 2
            continue
        if c == "`":
            parts.append((text_start, j))
            out.append(Literal("tpl", i, j + 1, parts, None if subst else decode_string(src[i + 1:j])))
            return j + 1
        if c == "$" and j + 1 < end and src[j + 1] == "{":
            parts.append((text_start, j))
            subst = True
            j = _lex_literals(src, j + 2, end, out, block=True)
            text_start = j
            continue
        j += 1
    parts.append((text_start, end))
    out.append(Literal("tpl", i, end, parts, None))
    return end


_SIMPLE_ESC = {"n": "\n", "r": "\r", "t": "\t", "b": "\b", "f": "\f", "v": "\v"}
_HEX = re.compile(r"[0-9A-Fa-f]+")


def decode_string(body: str) -> str:
    """The value of a JS string literal body (`\\x41`, `\\u0041`, `\\u{41}`, legacy octal,
    line continuations, `\\n`...). Malformed escapes decode to the escaped character."""
    if "\\" not in body:
        return body
    out = []
    i, n = 0, len(body)
    while i < n:
        c = body[i]
        if c != "\\" or i + 1 >= n:
            out.append(c)
            i += 1
            continue
        d = body[i + 1]
        if d == "x" and _HEX.fullmatch(body[i + 2:i + 4] or "-") and len(body[i + 2:i + 4]) == 2:
            out.append(chr(int(body[i + 2:i + 4], 16)))
            i += 4
        elif d == "u" and body[i + 2:i + 3] == "{":
            close = body.find("}", i + 3)
            hx = body[i + 3:close] if close > 0 else ""
            if hx and _HEX.fullmatch(hx) and int(hx, 16) <= 0x10FFFF:
                out.append(chr(int(hx, 16)))
                i = close + 1
            else:
                out.append("u")
                i += 2
        elif d == "u" and len(body[i + 2:i + 6]) == 4 and _HEX.fullmatch(body[i + 2:i + 6]):
            out.append(chr(int(body[i + 2:i + 6], 16)))
            i += 6
        elif d in "01234567":
            m = re.match(r"[0-3][0-7]{0,2}|[4-7][0-7]?", body[i + 1:])
            out.append(chr(int(m.group(0), 8)))
            i += 1 + len(m.group(0))
        elif d == "\r":
            i += 3 if body[i + 2:i + 3] == "\n" else 2
        elif d in "\n  ":
            i += 2
        else:
            out.append(_SIMPLE_ESC.get(d, d))
            i += 2
    return "".join(out)


def mask_literals(src: str, lits: list[Literal]) -> str:
    """`src` with the text of every literal replaced by spaces (quotes, backticks, slashes,
    `${}` code and newlines kept), so identifier regexes only ever match code."""
    chars = list(src)
    for lit in lits:
        for a, b in lit.parts:
            for k in range(a, b):
                if chars[k] != "\n":
                    chars[k] = " "
    return "".join(chars)
