# SPDX-License-Identifier: GPL-2.0-or-later
"""A lexical index of one JavaScript bundle file, for the L3 anchor checks (`anchors`).

It is fast enough for Steam's largest bundles (28 MB of formatted webpack code, 14 MB of
Vite code) and never evaluates anything: it finds strings, template text, comments, regex
literals and brackets, and from those

* the value of every string literal and template text segment that the caller asks about
  (`want_values`, compared after decoding, so `"x"`, `'x'` and `` `x` `` are the same marker
  and formatting does not matter: SteamTracking's formatted files and the minified code a
  running client sees give the same answers);
* positions of identifier/property-name tokens the caller asks about (`want_idents`), outside
  strings and comments;
* "units": webpack module factories (`12345: (e, t, n) => {...}` entries of a chunk's module
  map) or, for an ES module chunk (Vite), the whole file;
* the top-level bindings of each unit (`function X`, `class X`, `var/let/const X = ...`) with
  their spans and value type, and which of them the unit exports (webpack `n.d(t, {a: () => X})`
  and `module.exports = ...`; ES `export { X as a }`);
* object literals whose values are all strings (webpack CSS class maps) and class bodies'
  member names, on request.

Inputs are untrusted: malformed code degrades (an unterminated string ends at its line, an
unmatched bracket is ignored); there is no recursion, so nesting depth is not a hazard.
"""
from __future__ import annotations

import bisect
import re
from array import array
from dataclasses import dataclass, field

from .jsscan import decode_string

_INTEREST = re.compile(r"[\"'`/{}()\[\]]")
_STR = {'"': re.compile(r'"((?:[^"\\\n]|\\[\s\S])*)("?)'),
        "'": re.compile(r"'((?:[^'\\\n]|\\[\s\S])*)('?)")}
_TPL_TEXT = re.compile(r"(?:[^`\\$]|\\[\s\S]|\$(?!\{))*")
_WS_BACK = " \t\r\n"
_ID_CHARS = frozenset("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_$")
_REGEX_AFTER_PUNCT = set("(,=:[!&|?{};+-*%<>~^")
_REGEX_AFTER_WORD = {"return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw",
                     "case", "do", "else", "yield", "await"}
IDENT = re.compile(r"[A-Za-z_$\u0080-￿][\w$\u0080-￿]*")


def _is_id(c: str) -> bool:
    return c in _ID_CHARS or c > "\x7f"


def _regex_allowed_before(text: str, j: int) -> bool:
    """Is a `/` at text[j] the start of a regular-expression literal? Decided from the
    previous non-blank character (and word), like the scanner in `jsscan`."""
    k = j - 1
    while k >= 0 and text[k] in _WS_BACK:
        k -= 1
    if k < 0:
        return True
    c = text[k]
    if c in _REGEX_AFTER_PUNCT:
        return True
    if _is_id(c):
        e = k + 1
        while k >= 0 and _is_id(text[k]):
            k -= 1
        return text[k + 1:e] in _REGEX_AFTER_WORD
    return False                       # `)`, `]`, a string or template end: a division


def _skip_regex(text: str, i: int, n: int) -> int | None:
    j = i + 1
    in_class = False
    while j < n:
        c = text[j]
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
            while j < n and (text[j].isalnum() or text[j] in "_$"):
                j += 1
            return j
        j += 1
    return None


@dataclass
class Binding:
    """A top-level binding of a unit. `start`/`end`: the declaration (function/class) or the
    declarator's initializer; `name_pos`: where the name is written."""
    name: str
    start: int
    end: int
    name_pos: int
    type: str                    # function | class | object | array | string | number | expr
    exported: list[str] = field(default_factory=list)   # export aliases


@dataclass
class Unit:
    """A webpack module factory, or a whole ES module file."""
    id: str                      # webpack module id, or the file path
    start: int                   # body interior
    end: int
    params: tuple[str, ...] = ()
    bindings: list[Binding] = field(default_factory=list)
    exports_object: list[tuple[int, int]] = field(default_factory=list)   # `module.exports = {...}` spans
    exports_names: dict[str, list[str]] = field(default_factory=dict)     # local name -> aliases
    _starts: list[int] | None = None

    def binding_at(self, pos: int) -> Binding | None:
        if self._starts is None:
            self._starts = [b.start for b in self.bindings]
        i = bisect.bisect_right(self._starts, pos) - 1
        while i >= 0:
            b = self.bindings[i]
            if b.start <= pos < b.end:
                return b
            if b.end <= pos:
                # bindings do not overlap, except a declarator's own name preceding its start
                return None
            i -= 1
        return None


class JsFile:
    """Index of one file. Build with `JsFile(path, text, want_values, want_contains, want_idents)`."""

    def __init__(self, path: str, text: str, want_values: frozenset[str] = frozenset(),
                 want_contains: tuple[str, ...] = (), want_idents: frozenset[str] = frozenset()):
        self.path = path
        self.text = text
        self.opens = array("q")
        self.closes = array("q")
        self.lit_s = array("q")        # text spans of strings, template text segments and regex bodies
        self.lit_e = array("q")
        self.lit_kind = bytearray()    # b"s" string, b"t" template text, b"r" regex
        self.value_hits: dict[str, list[int]] = {}      # marker value -> literal start offsets
        self.contains_hits: dict[str, list[int]] = {}
        self.ident_hits: dict[str, list[int]] = {}
        self._comments: list[tuple[int, int]] = []
        self._nl: array | None = None
        self._scan(want_values, want_contains)
        self.masked = self._mask()
        del self._comments
        for name in want_idents:
            hits = self._find_ident(name)
            if hits:
                self.ident_hits[name] = hits
        self.units: list[Unit] | None = None

    # ------------------------------------------------------------------ lexing
    def _lit(self, a: int, b: int, kind: bytes, want_values, want_contains) -> None:
        self.lit_s.append(a)
        self.lit_e.append(b)
        self.lit_kind += kind
        if kind == b"r" or (not want_values and not want_contains):
            return
        raw = self.text[a:b]
        val = decode_string(raw) if "\\" in raw else raw
        if val in want_values:
            self.value_hits.setdefault(val, []).append(a)
        for c in want_contains:
            if c in val:
                self.contains_hits.setdefault(c, []).append(a)

    def _scan(self, want_values, want_contains) -> None:
        text = self.text
        n = len(text)
        opens, closes = self.opens, self.closes
        stack: list[int] = []            # indexes into opens; template `${` braces are stored as ~index
        search = _INTEREST.search
        i = 0
        while True:
            m = search(text, i)
            if m is None:
                break
            j = m.start()
            c = text[j]
            if c == '"' or c == "'":
                sm = _STR[c].match(text, j)
                self._lit(j + 1, sm.end(1), b"s", want_values, want_contains)
                i = sm.end()
            elif c == "`":
                i = self._template_text(j + 1, n, stack, want_values, want_contains)
            elif c == "/":
                nx = text[j + 1:j + 2]
                if nx == "/":
                    k = text.find("\n", j)
                    k = n if k < 0 else k
                    self._comments.append((j, k))
                    i = k
                elif nx == "*":
                    k = text.find("*/", j + 2)
                    k = n if k < 0 else k + 2
                    self._comments.append((j, k))
                    i = k
                elif _regex_allowed_before(text, j):
                    r = _skip_regex(text, j, n)
                    if r is None:
                        i = j + 1
                    else:
                        self._lit(j + 1, r, b"r", want_values, want_contains)
                        i = r
                else:
                    i = j + 1
            elif c in "{([":
                stack.append(len(opens))
                opens.append(j)
                closes.append(-1)
                i = j + 1
            else:  # one of })]
                if stack:
                    top = stack.pop()
                    if top < 0:                  # the `}` of a template `${`: back to template text
                        closes[~top] = j
                        i = self._template_text(j + 1, n, stack, want_values, want_contains)
                        continue
                    closes[top] = j
                i = j + 1

    def _template_text(self, p: int, n: int, stack: list[int], want_values, want_contains) -> int:
        text = self.text
        e = _TPL_TEXT.match(text, p).end()
        self._lit(p, e, b"t", want_values, want_contains)
        if e >= n:
            return n
        if text[e] == "`":
            return e + 1
        # `${`: the brace is a bracket whose close resumes the template
        stack.append(~len(self.opens))
        self.opens.append(e + 1)
        self.closes.append(-1)
        return e + 2

    def _mask(self) -> str:
        """The text with comments and literal contents replaced by spaces (newlines kept), so
        identifier searches only ever see code. Same length as the text."""
        spans = sorted(list(zip(self.lit_s, self.lit_e)) + self._comments)
        text = self.text
        out = []
        pos = 0
        for a, b in spans:
            if a < pos:
                continue
            out.append(text[pos:a])
            seg = text[a:b]
            out.append(" " * len(seg) if "\n" not in seg else re.sub(r"[^\n]", " ", seg))
            pos = b
        out.append(text[pos:])
        return "".join(out)

    def _find_ident(self, name: str) -> list[int]:
        s = self.masked
        out = []
        i = s.find(name)
        ln = len(name)
        while i >= 0:
            before = s[i - 1] if i > 0 else " "
            after = s[i + ln] if i + ln < len(s) else " "
            if not _is_id(before) and not _is_id(after):
                out.append(i)
            i = s.find(name, i + ln)
        return out

    # ------------------------------------------------------------------ helpers
    def close_of(self, open_pos: int) -> int:
        """The position of the bracket closing the one at `open_pos` (-1 if unmatched)."""
        i = bisect.bisect_left(self.opens, open_pos)
        if i < len(self.opens) and self.opens[i] == open_pos:
            return self.closes[i]
        return -1

    def line_col(self, pos: int) -> tuple[int, int]:
        if self._nl is None:
            self._nl = array("q", (m.start() for m in re.finditer("\n", self.text)))
        i = bisect.bisect_left(self._nl, pos)
        line_start = self._nl[i - 1] + 1 if i > 0 else 0
        return i + 1, pos - line_start + 1

    def literal_at(self, pos: int) -> tuple[int, int] | None:
        """The literal text span containing `pos`, if any."""
        i = bisect.bisect_right(self.lit_s, pos) - 1
        if i >= 0 and self.lit_s[i] <= pos < max(self.lit_e[i], self.lit_s[i] + 1):
            return self.lit_s[i], self.lit_e[i]
        return None

    def literal_value(self, start: int) -> str | None:
        i = bisect.bisect_left(self.lit_s, start)
        if i < len(self.lit_s) and self.lit_s[i] == start:
            raw = self.text[start:self.lit_e[i]]
            return decode_string(raw) if "\\" in raw else raw
        return None

    def literals_in(self, a: int, b: int):
        """(start, end, kind, value) of the string and template-text literals in [a, b)."""
        i = bisect.bisect_left(self.lit_s, a)
        while i < len(self.lit_s) and self.lit_s[i] < b:
            k = self.lit_kind[i]
            if k != ord("r"):
                raw = self.text[self.lit_s[i]:self.lit_e[i]]
                yield self.lit_s[i], self.lit_e[i], chr(k), (decode_string(raw) if "\\" in raw else raw)
            i += 1

    def idents_in(self, a: int, b: int):
        for m in IDENT.finditer(self.masked, a, b):
            if m.start() > 0 and _is_id(self.masked[m.start() - 1]):
                continue
            if m.group(0)[0].isdigit():
                continue
            yield m.start(), m.group(0)

    def snippet(self, pos: int, width: int = 120) -> str:
        """The source line around pos, trimmed to `width` characters around it."""
        text = self.text
        ls = text.rfind("\n", 0, pos) + 1
        le = text.find("\n", pos)
        le = len(text) if le < 0 else le
        a = max(ls, pos - width // 3)
        b = min(le, a + width)
        s = text[a:b].strip()
        return ("…" if a > ls else "") + s + ("…" if b < le else "")

    # ------------------------------------------------------------------ structure
    def structure(self, kind: str) -> list[Unit]:
        """Units of this file: `kind` is "webpack" (module factories) or "esm" (the file)."""
        if self.units is None:
            if kind == "webpack":
                self.units = self._webpack_units()
            else:
                u = Unit(id=self.path, start=0, end=len(self.text))
                self._bindings(u, esm=True)
                self.units = [u]
        return self.units

    _RE_WP_ARROW = re.compile(r"(\d+)\s*:\s*(\(([^()]*)\)|([A-Za-z_$][\w$]*))\s*=>\s*\{")
    _RE_WP_FUNC = re.compile(r"(\d+)\s*:\s*function\s*(?:[A-Za-z_$][\w$]*\s*)?\(([^()]*)\)\s*\{")

    def _webpack_units(self) -> list[Unit]:
        s = self.masked
        found = []
        for rx in (self._RE_WP_ARROW, self._RE_WP_FUNC):
            for m in rx.finditer(s):
                if m.start() > 0 and (_is_id(s[m.start() - 1]) or s[m.start() - 1] == "."):
                    continue
                # the entry must start an object member: preceded by `{` or `,`
                k = m.start() - 1
                while k >= 0 and s[k] in _WS_BACK:
                    k -= 1
                if k < 0 or s[k] not in "{,":
                    continue
                body = m.end() - 1
                close = self.close_of(body)
                if close < 0:
                    continue
                if rx is self._RE_WP_ARROW:
                    params = m.group(3) if m.group(3) is not None else m.group(4)
                else:
                    params = m.group(2)
                ps = tuple(p.strip() for p in (params or "").split(",") if p.strip())
                found.append((body, close, m.group(1), ps))
        found.sort()
        units = []
        last_end = -1
        for body, close, mid, ps in found:
            if body < last_end:
                continue                     # nested inside another module
            u = Unit(id=mid, start=body + 1, end=close, params=ps)
            self._bindings(u, esm=False)
            units.append(u)
            last_end = close
        return units

    _RE_STMT = re.compile(r"\s*(?:(async\s+)?(function)\b\s*\*?\s*([A-Za-z_$][\w$]*)?|(class)\b\s*([A-Za-z_$][\w$]*)?"
                          r"|(var|let|const)\b|(export)\b|(import)\b)")
    _RE_NAME = re.compile(r"\s*([A-Za-z_$\u0080-￿][\w$\u0080-￿]*)")

    def _skip_ws(self, i: int, end: int) -> int:
        s = self.masked
        while i < end and s[i] in " \t\r\n;":
            i += 1
        return i

    _RE_EXPR_STOP = re.compile(r"[,;{(\[]|\n(?=[ \t]*(?:function|var|let|const|class|export|import|async\s+function)\b)")

    def _expr_end(self, i: int, end: int, stop_at_comma: bool) -> int:
        """End of an expression starting at i at the unit's depth 0: the next `;` (or `,` when
        `stop_at_comma`), jumping over brackets."""
        s = self.masked
        search = self._RE_EXPR_STOP.search
        while i < end:
            m = search(s, i, end)
            if m is None:
                return end
            j = m.start()
            c = s[j]
            if c in "{([":
                k = self.close_of(j)
                if k < 0 or k >= end:
                    return end
                i = k + 1
            elif c == "," and not stop_at_comma:
                i = j + 1
            else:
                return j
        return end

    def _classify(self, i: int, end: int) -> str:
        s = self.masked
        i = self._skip_ws(i, end)
        if i >= end:
            return "expr"
        c = s[i]
        if s.startswith("function", i) or re.match(r"async\s+function\b", s[i:i + 30]):
            return "function"
        if s.startswith("class", i) and not _is_id(s[i + 5:i + 6] or " "):
            return "class"
        if c == "{":
            return "object"
        if c == "[":
            return "array"
        if c in "\"'`":
            return "string"
        if c.isdigit():
            return "number"
        if c == "(":
            k = self.close_of(i)
            if k > 0 and re.match(r"\s*=>", s[k + 1:k + 8]):
                return "function"
            return "expr"
        m = re.match(r"(?:async\s+)?[A-Za-z_$][\w$]*\s*=>", s[i:i + 80])
        if m:
            return "function"
        return "expr"

    def _bindings(self, u: Unit, *, esm: bool) -> None:
        s = self.masked
        text = self.text
        i, end = u.start, u.end
        stmt = self._RE_STMT
        req = u.params[2] if len(u.params) > 2 else None
        exp = u.params[1] if len(u.params) > 1 else None
        mod = u.params[0] if u.params else None
        guard = 0
        while i < end:
            guard += 1
            if guard > 5_000_000:
                break
            i = self._skip_ws(i, end)
            if i >= end:
                break
            m = stmt.match(s, i, end)
            if m and m.group(2):                          # function declaration
                name = m.group(3)
                p = s.find("(", m.end(), end)
                pc = self.close_of(p) if p >= 0 else -1
                bo = s.find("{", pc + 1, end) if pc >= 0 else -1
                bc = self.close_of(bo) if bo >= 0 else -1
                if bc < 0:
                    i = m.end()
                    continue
                if name:
                    u.bindings.append(Binding(name, i, bc + 1, m.start(3), "function"))
                i = bc + 1
                continue
            if m and m.group(4):                          # class declaration
                name = m.group(5)
                bo = self._class_body_open(m.end(), end)
                bc = self.close_of(bo) if bo >= 0 else -1
                if bc < 0:
                    i = m.end()
                    continue
                if name:
                    u.bindings.append(Binding(name, i, bc + 1, m.start(5), "class"))
                i = bc + 1
                continue
            if m and m.group(6):                          # var / let / const
                i = self._declarators(u, m.end(), end)
                continue
            if m and m.group(7):                          # export
                j = self._skip_ws(m.end(), end)
                if s.startswith("{", j):
                    k = self.close_of(j)
                    if k < 0:
                        break
                    for part in s[j + 1:k].split(","):
                        bits = part.split()
                        if not bits:
                            continue
                        local = bits[0]
                        alias = bits[2] if len(bits) >= 3 and bits[1] == "as" else local
                        if alias.startswith(('"', "'")):
                            alias = text[j + 1:k].split(",")[0].strip()  # quoted alias; rare
                        u.exports_names.setdefault(local, []).append(alias)
                    i = self._expr_end(k + 1, end, False)
                    continue
                if s.startswith("default", j):
                    i = self._expr_end(j + 7, end, False)
                    continue
                i = j                                     # export function/class/var: parse it
                before = len(u.bindings)
                i2 = self._statement_after_export(u, j, end)
                for b in u.bindings[before:]:
                    u.exports_names.setdefault(b.name, []).append(b.name)
                i = i2
                continue
            if m and m.group(8):                          # import
                i = self._expr_end(m.end(), end, False)
                continue
            # expression statement: look for webpack exports
            j = self._expr_end(i, end, False)
            if not esm:
                self._webpack_exports(u, i, j, req, exp, mod)
            i = j + 1 if j < end and s[j] == ";" else max(j, i + 1)
        # `let j = F` (an alias of another binding) exports F under j's aliases too
        by_name = {b.name: b for b in u.bindings}
        for b in u.bindings:
            if b.type == "expr" and b.end - b.start <= 64:
                m = re.fullmatch(r"\s*([A-Za-z_$][\w$]*)\s*", s[b.start:b.end])
                if m and m.group(1) in by_name and m.group(1) != b.name and b.name in u.exports_names:
                    u.exports_names.setdefault(m.group(1), []).extend(u.exports_names[b.name])
        for b in u.bindings:
            if b.name in u.exports_names:
                b.exported = u.exports_names[b.name]

    def _statement_after_export(self, u: Unit, j: int, end: int) -> int:
        s = self.masked
        m = self._RE_STMT.match(s, j, end)
        if not m:
            return self._expr_end(j, end, False)
        if m.group(6):
            return self._declarators(u, m.end(), end)
        if m.group(2) or m.group(4):
            # reuse the main loop for one statement
            sub = Unit(id=u.id, start=j, end=end)
            sub_b = sub.bindings
            if m.group(2):
                p = s.find("(", m.end(), end)
                pc = self.close_of(p) if p >= 0 else -1
                bo = s.find("{", pc + 1, end) if pc >= 0 else -1
            else:
                bo = self._class_body_open(m.end(), end)
            bc = self.close_of(bo) if bo >= 0 else -1
            name = m.group(3) or m.group(5)
            if bc >= 0 and name:
                sub_b.append(Binding(name, j, bc + 1, m.start(3) if m.group(2) else m.start(5),
                                     "function" if m.group(2) else "class"))
            u.bindings.extend(sub_b)
            return bc + 1 if bc >= 0 else m.end()
        return self._expr_end(j, end, False)

    def _class_body_open(self, i: int, end: int) -> int:
        """The `{` of a class body after `class [Name]`, skipping an `extends` expression."""
        s = self.masked
        while i < end:
            m = re.compile(r"[{(\[]").search(s, i, end)
            if m is None:
                return -1
            if s[m.start()] == "{":
                return m.start()
            k = self.close_of(m.start())
            if k < 0:
                return -1
            i = k + 1
        return -1

    def _declarators(self, u: Unit, i: int, end: int) -> int:
        s = self.masked
        while i < end:
            i = self._skip_ws_only(i, end)
            if i >= end:
                return end
            c = s[i]
            if c in "{[":                                  # destructuring: no single binding
                k = self.close_of(i)
                if k < 0:
                    return end
                j = self._expr_end(k + 1, end, True)
            else:
                nm = self._RE_NAME.match(s, i, end)
                if not nm:
                    return self._expr_end(i, end, False) + 1
                name, npos = nm.group(1), nm.start(1)
                j = nm.end()
                k = self._skip_ws_only(j, end)
                if k < end and s[k] == "=" and s[k + 1:k + 2] != "=":
                    init = k + 1
                    j = self._expr_end(init, end, True)
                    a = self._skip_ws_only(init, end)
                    b = j
                    while b > a and s[b - 1] in _WS_BACK:
                        b -= 1
                    u.bindings.append(Binding(name, a, b, npos, self._classify(a, b)))
                else:
                    j = self._expr_end(j, end, True)
            if j >= end:
                return end
            if s[j] == ",":
                i = j + 1
                continue
            return j + 1 if s[j] == ";" else j
        return end

    def _skip_ws_only(self, i: int, end: int) -> int:
        s = self.masked
        while i < end and s[i] in _WS_BACK:
            i += 1
        return i

    _RE_EXPORT_ENTRY = re.compile(r"([A-Za-z_$][\w$]*|\"[^\"]*\"|'[^']*')\s*:\s*(?:\(\s*\)\s*=>\s*|function\s*\(\s*\)\s*\{\s*return\s+)"
                                  r"([A-Za-z_$][\w$]*)(?![\w$]|\s*[.(\[])")

    def _webpack_exports(self, u: Unit, a: int, b: int, req, exp, mod) -> None:
        s = self.masked
        stmt = s[a:min(b, a + 200)]
        if req and exp:
            # `n.d(t, {...})`, or after webpack's ES-module flag: `(n.r(t), n.d(t, {...}))`
            r_ = re.escape(req) + r"\s*\.\s*"
            m = re.match(r"\s*\(?\s*(?:" + r_ + r"r\s*\(\s*" + re.escape(exp) + r"\s*\)\s*,\s*)?" + r_ + r"d\s*\(\s*" + re.escape(exp) + r"\s*,\s*\{", stmt)
            if m:
                o = a + m.end() - 1
                c = self.close_of(o)
                if c > 0:
                    body = self.text[o + 1:c]
                    for em in self._RE_EXPORT_ENTRY.finditer(body):
                        alias = em.group(1).strip("\"'")
                        u.exports_names.setdefault(em.group(2), []).append(alias)
                return
        if mod:
            m = re.match(r"\s*" + re.escape(mod) + r"\s*\.\s*exports\s*=\s*", stmt)
            if m:
                v = a + m.end()
                if s[v:v + 1] == "{":
                    c = self.close_of(v)
                    if c > 0:
                        u.exports_object.append((v, c + 1))
                else:
                    nm = self._RE_NAME.match(s, v, b)
                    if nm:
                        u.exports_names.setdefault(nm.group(1), []).append("module.exports")

    # ------------------------------------------------------------------ objects and classes
    _RE_KEY = re.compile(r"\s*(?:([A-Za-z_$][\w$]*)|\"((?:[^\"\\\n]|\\.)*)\"|'((?:[^'\\\n]|\\.)*)')\s*:")

    def object_entries(self, o: int) -> list[tuple[str, int, str | None]] | None:
        """The depth-0 entries of the object literal whose `{` is at `o`: (key, key position,
        string value or None). None if it is not a plain object literal."""
        c = self.close_of(o)
        if c < 0:
            return None
        s, text = self.masked, self.text
        out = []
        i = o + 1
        while i < c:
            km = self._RE_KEY.match(text, i, c)
            if not km:
                # spread, shorthand, method or computed key: skip the entry
                j = self._entry_end(i, c)
                i = j + 1
                continue
            key = km.group(1) if km.group(1) is not None else decode_string(km.group(2) or km.group(3) or "")
            kpos = km.start(1) if km.group(1) is not None else (km.start(2) if km.group(2) is not None else km.start(3))
            v = self._skip_ws_only(km.end(), c)
            j = self._entry_end(v, c)
            val = None
            if v < c and s[v] in "\"'`":
                q = s[v]
                close_q = s.find(q, v + 1, j + 1) if q != "`" else -1
                if q == "`":
                    m2 = re.match(r"`([^`$\\]*)`\s*$", text[v:j])
                    val = m2.group(1) if m2 else None
                elif close_q > 0 and s[close_q + 1:j].strip() == "":
                    raw = text[v + 1:close_q]
                    val = decode_string(raw) if "\\" in raw else raw
            out.append((key, kpos, val))
            i = j + 1
        return out

    def _entry_end(self, i: int, end: int) -> int:
        s = self.masked
        rx = re.compile(r"[,{(\[]")
        while i < end:
            m = rx.search(s, i, end)
            if m is None:
                return end
            j = m.start()
            if s[j] == ",":
                return j
            k = self.close_of(j)
            if k < 0 or k >= end:
                return end
            i = k + 1
        return end

    def class_members(self, b: Binding) -> set[str]:
        """Member names declared in a class body (methods, accessors, fields, static ones)."""
        s = self.masked
        if b.type == "class":
            bo = self._class_body_open(s.find("class", b.start, b.end) + 5, b.end)
        else:
            return set()
        bc = self.close_of(bo) if bo >= 0 else -1
        if bc < 0:
            return set()
        skel = self.skeleton(bo + 1, bc)
        # a member starts the body or follows `;` or a method body `}`; it is followed by `(`
        # (method), `=` (field), `;` or the end (field without initializer)
        rx = re.compile(r"(?:^|[;}])\s*(?:(?:static|get|set|async|accessor)\s+|\*\s*)*"
                        r"(#?[A-Za-z_$][\w$]*|\[\])\s*(?=[(=;]|$)")
        return {m.group(1) for m in rx.finditer(skel) if m.group(1) != "[]"}

    def skeleton(self, a: int, b: int) -> str:
        """The masked text of [a, b) with the inside of every nested bracket removed
        (`f(x) { y }` -> `f() {}`), i.e. only the depth-0 tokens."""
        s = self.masked
        out = []
        i = a
        rx = re.compile(r"[{(\[]")
        while i < b:
            m = rx.search(s, i, b)
            if m is None:
                out.append(s[i:b])
                break
            j = m.start()
            out.append(s[i:j + 1])
            k = self.close_of(j)
            if k < 0 or k >= b:
                break
            out.append(s[k])
            i = k + 1
        return "".join(out)
