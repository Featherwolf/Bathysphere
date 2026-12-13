# SPDX-License-Identifier: GPL-2.0-or-later
"""Resolve an L3 anchor pack (`anchors`) statically against one Steam build.

For every lookup the result is `resolved` (exactly one match, with evidence: file, line,
offset, snippet), `ambiguous` (all matches listed), `missing`, or `blocked` (a lookup it
depends on did not resolve). For ambiguous and missing lookups it proposes ranked
candidates a maintainer can check quickly: the same markers now in another module or
binding, a class map with a renamed key, the same class name hashed from another style
file, a readable class with a similar name, a route with a similar shape.

Static resolution here and runtime resolution in packages/shim-l3 follow the same rules
(packages/shim-l3/anchors/README.md); a lookup that resolves here resolves on a device
running the same build, as far as static analysis can tell.
"""
from __future__ import annotations

import bisect
import difflib
import json
import re
import unicodedata
from dataclasses import dataclass

from . import anchors as anchors_mod
from . import mdsafe
from .builds import Build
from .facts import detect_bundler, is_hashed_class, is_ui_css, is_ui_js
from .jsindex import JsFile, Unit, Binding, _is_id
from .jsscan import decode_string
from .xxh import css_module_class

REPORT_SCHEMA = "bathysphere.l3-check/1"
MAX_FILE_BYTES = 256 * 1024 * 1024
MAX_BUILD_BYTES = 1024 * 1024 * 1024
MAX_CANDIDATES = 5
MAX_MATCHES = 20
VITE_MARKERS = ("__vite__mapDeps", "__vitePreload")


class LimitError(ValueError):
    """The build is too large to check safely (a check that cannot run)."""


# ---------------------------------------------------------------------------- output hygiene
_BIDI = set("‪‫‬‭‮⁦⁧⁨⁩‎‏؜")


def clean(s: str, limit: int = 200) -> str:
    """A string from Steam's files made safe for reports: lone surrogates become U+FFFD,
    control and bidi characters become \\u escapes, and it is cut to `limit` characters."""
    if s is None:
        return s
    out = []
    for ch in s[:limit * 2]:
        o = ord(ch)
        if 0xD800 <= o <= 0xDFFF:
            out.append("�")
        elif ch in _BIDI or (o < 0x20 and ch not in "\t") or o == 0x7F or unicodedata.category(ch) in ("Cc", "Cf", "Zl", "Zp"):
            out.append(f"\\u{o:04x}")
        else:
            out.append(ch)
    r = "".join(out)
    return r if len(r) <= limit else r[:limit - 1] + "…"


def _clean_tree(x):
    if isinstance(x, str):
        return clean(x, 10_000)
    if isinstance(x, list):
        return [_clean_tree(v) for v in x]
    if isinstance(x, dict):
        return {clean(k, 200): _clean_tree(v) for k, v in x.items()}
    return x


# ---------------------------------------------------------------------------- CSS
_RE_CSS_TOKEN = re.compile(r"/\*.*?\*/|\"(?:[^\"\\\n]|\\.)*\"|'(?:[^'\\\n]|\\.)*'|\\.|[{};]", re.S)
_RE_CSS_CLASS = re.compile(r"\.(-?[_a-zA-Z][_a-zA-Z0-9-]*)")


class CssFile:
    """Class names used in a stylesheet's selectors, with the offset of their first use."""

    def __init__(self, path: str, text: str):
        self.path = path
        self.text = text
        self.classes: dict[str, int] = {}
        prelude_start = 0
        for m in _RE_CSS_TOKEN.finditer(text):
            tok = m.group(0)
            if tok == "{":
                sel_start = prelude_start
                sel = text[sel_start:m.start()]
                # blank strings, comments and escapes inside the selector, keeping offsets
                sel_b = _RE_CSS_TOKEN.sub(lambda t: " " * len(t.group(0)) if t.group(0) not in "{};" else t.group(0), sel)
                sel_b = re.sub(r"url\([^)]*\)", lambda t: " " * len(t.group(0)), sel_b)
                if not sel_b.lstrip().startswith("@"):
                    for cm in _RE_CSS_CLASS.finditer(sel_b):
                        self.classes.setdefault(cm.group(1), sel_start + cm.start())
                prelude_start = m.end()
            elif tok in ("}", ";"):
                prelude_start = m.end()

    def rules(self):
        """(selector, [(property, value)], selector offset) for every style rule, at any @-nesting."""
        text = self.text
        stack: list[str | None] = []
        prelude_start = 0
        for m in _RE_CSS_TOKEN.finditer(text):
            tok = m.group(0)
            if tok == "{":
                sel = text[prelude_start:m.start()]
                if sel.lstrip().startswith("@") or not sel.strip():
                    stack.append(None)
                else:
                    stack.append(sel)
                    body_start = m.end()
                    # the body ends at the matching `}` (style rules hold declarations only)
                    j = body_start
                    k = text.find("}", j)
                    if k < 0:
                        return
                    body = text[body_start:k]
                    decls = []
                    for d in re.sub(r"/\*.*?\*/", "", body, flags=re.S).split(";"):
                        if ":" in d and "{" not in d:
                            prop, _, val = d.partition(":")
                            decls.append((prop.strip().lower(), " ".join(val.split()).lower()))
                    yield sel.strip(), decls, prelude_start
                prelude_start = m.end()
            elif tok == "}":
                if stack:
                    stack.pop()
                prelude_start = m.end()
            elif tok == ";":
                prelude_start = m.end()

    def line_col(self, pos: int) -> tuple[int, int]:
        line = self.text.count("\n", 0, pos) + 1
        return line, pos - (self.text.rfind("\n", 0, pos) + 1) + 1

    def snippet(self, pos: int, width: int = 120) -> str:
        ls = self.text.rfind("\n", 0, pos) + 1
        le = self.text.find("\n", pos)
        le = len(self.text) if le < 0 else le
        a = max(ls, pos - width // 3)
        return self.text[a:min(le, a + width)].strip()


def _split_selectors(sel: str) -> list[str]:
    out, depth, cur = [], 0, []
    for ch in sel:
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        if ch == "," and depth == 0:
            out.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    out.append("".join(cur).strip())
    return [x for x in out if x]


# Two classes whose CSS signatures are at least this alike are taken to be the same class renamed.
CSS_ALIKE = 0.3


def _jaccard(a: frozenset | set, b: frozenset | set) -> float:
    if not a or not b:
        return 0.0
    i = len(a & b)
    return i / (len(a) + len(b) - i)


# ---------------------------------------------------------------------------- the build index
@dataclass
class Want:
    values: frozenset
    contains: tuple
    idents: frozenset

    @classmethod
    def for_packs(cls, packs: list[dict]) -> "Want":
        v, c, i = set(), set(), set()
        for p in packs:
            a, b, d = anchors_mod.markers(p)
            v |= a
            c |= b
            i |= d
        # route pieces are matched by folding templates; collect their literal pieces too
        return cls(frozenset(v), tuple(sorted(c)), frozenset(i))


class BuildIndex:
    """Every UI JS and CSS file of one build, indexed for the lookups in `want`."""

    def __init__(self, build: Build, files, want: Want, *, style_paths: list[str] | None = None):
        self.build = build
        self.js: list[JsFile] = []
        self.css: list[CssFile] = []
        self.style_paths = style_paths or []
        total = 0
        names = []
        webpack = vite = False
        for rel, data in files:
            names.append(rel)
            if rel == "changelist.txt":
                if not build.clstamp:
                    t = data.decode("utf-8", "replace").strip().split()
                    build.clstamp = t[0] if t else None
                continue
            if len(data) > MAX_FILE_BYTES:
                raise LimitError(f"{rel}: {len(data)} bytes, over the {MAX_FILE_BYTES} byte limit per file")
            total += len(data)
            if total > MAX_BUILD_BYTES:
                raise LimitError(f"build {build.id}: over {MAX_BUILD_BYTES} bytes of JS and CSS")
            text = data.decode("utf-8", "replace")
            if is_ui_js(rel):
                if not webpack and "webpackChunksteamui" in text:
                    webpack = True
                if not vite and any(mk in text for mk in VITE_MARKERS):
                    vite = True
                self.js.append(JsFile(rel, text, want.values, want.contains, want.idents))
            elif is_ui_css(rel):
                self.css.append(CssFile(rel, text))
        self.bundler = detect_bundler(names, webpack, vite)
        self.era = "webpack" if self.bundler == "webpack" else "vite"
        self.css_classes: dict[str, tuple[CssFile, int]] = {}
        for c in self.css:
            for k, off in c.classes.items():
                self.css_classes.setdefault(k, (c, off))
        self._units: dict[str, list[Unit]] = {}
        self._unit_starts: dict[str, list[int]] = {}
        seen_ids: set[str] = set()
        for f in self.js:
            us = f.structure("webpack" if self.era == "webpack" else "esm")
            if self.era == "webpack":
                keep = []
                for u in us:
                    if u.id in seen_ids:
                        continue          # the runtime registry has one factory per id
                    seen_ids.add(u.id)
                    keep.append(u)
                us = keep
            self._units[f.path] = us
            self._unit_starts[f.path] = [u.start for u in us]
        self.files = {f.path: f for f in self.js}
        self._ref_cache: dict[tuple, bool] = {}
        self._folders: dict[str, "_TemplateFolder"] = {}

    # ------------------------------------------------------------------ positions
    def unit_at(self, f: JsFile, pos: int) -> Unit | None:
        us = self._units.get(f.path) or []
        i = bisect.bisect_right(self._unit_starts[f.path], pos) - 1
        if i >= 0 and us[i].start <= pos < us[i].end:
            return us[i]
        return None

    def locate(self, f: JsFile, pos: int) -> tuple[Unit | None, Binding | None]:
        u = self.unit_at(f, pos)
        return u, (u.binding_at(pos) if u else None)

    def units(self):
        for f in self.js:
            for u in self._units.get(f.path) or []:
                yield f, u

    def hits(self, kind: str, marker: str):
        """(file, position) of a marker: kind "s" literal value, "c" literal containing, "p" identifier."""
        for f in self.js:
            d = f.value_hits if kind == "s" else f.contains_hits if kind == "c" else f.ident_hits
            for p in d.get(marker, ()):
                yield f, p

    def evidence(self, f: JsFile | CssFile, pos: int, note: str | None = None) -> dict:
        line, col = f.line_col(pos)
        ev = {"file": f.path, "line": line, "column": col, "offset": pos, "snippet": clean(f.snippet(pos), 160)}
        if note:
            ev["note"] = note
        return ev

    _sigs: dict[str, frozenset] | None = None

    def css_signatures(self) -> dict[str, frozenset]:
        """For every hashed class: what its CSS rules look like without the class names
        (selector shapes with readable classes kept, property names, normalized values).
        Bundler switches rename hashed classes but mostly keep their rules."""
        if self._sigs is None:
            sigs: dict[str, set] = {}
            for c in self.css:
                for sel, decls, _ in c.rules():
                    for one in _split_selectors(sel):
                        names = _RE_CSS_CLASS.findall(one)
                        hashed = [n for n in names if is_hashed_class(n)]
                        for h in set(hashed):
                            shape = _RE_CSS_CLASS.sub(lambda mm: "." + ("@" if mm.group(1) == h else
                                                      "*" if is_hashed_class(mm.group(1)) else mm.group(1)), one)
                            shape = " ".join(shape.split())
                            t = sigs.setdefault(h, set())
                            t.add("s|" + shape)
                            for prop, val in decls:
                                t.add(f"p|{shape}|{prop}")
                                t.add(f"v|{shape}|{prop}:{val}")
            self._sigs = {k: frozenset(v) for k, v in sigs.items()}
        return self._sigs

    def literal_fingerprint(self, f: JsFile, a: int, b: int, limit: int = 3000) -> set[str]:
        """Distinctive literal values in [a, b): what a component 'says', which survives
        renames and re-bundling far better than its code."""
        out: set[str] = set()
        for _, _, _, v in f.literals_in(a, min(b, a + 2_000_000)):
            if 4 <= len(v) <= 80 and re.search(r"[A-Za-z]{3}", v) and v.isprintable() and not is_hashed_class(v):
                out.add(v)
                if len(out) >= limit:
                    break
        return out

    def meta(self) -> dict:
        b = self.build
        return {"id": b.id, "commit": b.commit, "date": b.date, "clstamp": b.clstamp, "source": b.source,
                "bundler": self.bundler, "js_files": len(self.js), "css_files": len(self.css),
                "js_bytes": sum(len(f.text) for f in self.js)}

    # ------------------------------------------------------------------ reachability
    def referenced(self, f: JsFile, b: Binding) -> bool:
        """Is the binding's name used anywhere else in its file? (Then V8 keeps it in the
        module's context, so it is not tree-shaken; page code still cannot read it.)"""
        key = (f.path, b.name, b.name_pos)
        hit = self._ref_cache.get(key)
        if hit is None:
            # literal first (a leading look-behind makes the regex engine try every position)
            rx = re.compile(re.escape(b.name) + r"(?![\w$\u0080-\uffff])")
            ms = f.masked
            hit = False
            for m in rx.finditer(ms):
                i = m.start()
                if i == b.name_pos or (i > 0 and (_is_id(ms[i - 1]) or ms[i - 1] == ".")):
                    continue
                hit = True
                break
            self._ref_cache[key] = hit
        return hit

    def reach_of(self, f: JsFile, u: Unit, b: Binding) -> str | None:
        """How a top-level binding is held by the module system: "export" (webpack export
        getter / ES export) or "scope" (a Vite module-scope variable used elsewhere in its chunk);
        None if neither. Page code cannot read module scope: shim-l3 reaches a "scope" binding
        only through an exported CommonJS wrapper (React, react-dom) or, for `reach: live`
        lookups, in the live page."""
        if b.exported:
            return "export"
        if self.era == "vite" and self.referenced(f, b):
            return "scope"
        return None


# ---------------------------------------------------------------------------- identities
def _bind_ident(f: JsFile, u: Unit, b: Binding, reach: str | None) -> dict:
    d = {"file": f.path, "unit": u.id, "binding": b.name, "type": b.type, "line": f.line_col(b.start)[0]}
    if b.exported:
        d["exports"] = list(b.exported)
    if reach:
        d["reach"] = reach
    return d


def identity_key(ident: dict | None) -> str | None:
    if not ident:
        return None
    if "class" in ident:
        return "class:" + ident["class"]
    if "path" in ident and "file" not in ident:
        return "route:" + ident["path"]
    if "component" in ident:
        return "anchor:" + (identity_key(ident["component"]) or "") + ":" + ident.get("prop", "")
    parts = [ident.get("file", ""), str(ident.get("unit", ""))]
    if "binding" in ident:
        parts.append(ident["binding"])
    if "object" in ident:
        parts.append("@" + str(ident["object"]))
    return "#".join(parts)


# ---------------------------------------------------------------------------- resolution
def pack_style_paths(pack: dict) -> list[str]:
    """The `.module.scss` files a pack's own cssModule lookups name."""
    out = [lk["find"]["file"] for lk in pack["lookups"]
           if lk["kind"] == "cssClass" and lk["find"].get("via") == "cssModule" and isinstance(lk["find"].get("file"), str)]
    return list(dict.fromkeys(out))


class Resolver:
    def __init__(self, index: BuildIndex, pack: dict, baseline: "Baseline | None" = None):
        self.ix = index
        self.pack = pack
        self.baseline = baseline
        # Style files whose CSS-module names candidates may propose: the build-independent list
        # (SteamTracking's tools/chunk_names.ts, or --style-paths) plus this pack's own. Never
        # another pack's: a pack's candidates must not depend on which packs are checked with it
        # (the daily job checks each pack alone), and in a replay another era's pack would hand
        # the answer to the pack it is meant to test.
        self.style_paths = list(dict.fromkeys(list(index.style_paths) + pack_style_paths(pack)))
        self.results: dict[str, dict] = {}
        self._bindings_cache: dict[str, dict] = {}
        self._member_names = sorted({m for lk in pack["lookups"] if lk["kind"] == "export"
                                     for m in lk["find"]["members"] + lk["find"].get("notMembers", [])})

    def run(self) -> dict[str, dict]:
        for lk in anchors_mod.order(self.pack["lookups"]):
            deps = anchors_mod.dependencies(lk)
            bad = [d for d in deps if self.results.get(d, {}).get("status") != "resolved"]
            base = {"id": lk["id"], "kind": lk["kind"], "description": lk["description"], "eras": lk["eras"],
                    "era_ok": self.ix.era in lk["eras"]}
            if bad:
                self.results[lk["id"]] = {**base, "status": "blocked", "blocked_by": bad, "result": None,
                                          "evidence": [], "matches": [], "candidates": []}
                continue
            fn = getattr(self, "_" + lk["kind"])
            r = fn(lk)
            if r["status"] != "resolved":
                extra = []
                if self.baseline is not None:
                    extra = self._from_baseline(lk)
                    self._corroborate(lk, r.get("candidates", []))
                if extra or r.get("candidates"):
                    r["candidates"] = _merge_candidates(extra, r.get("candidates", []))
            self.results[lk["id"]] = {**base, **r}
        return self.results

    # -------------------------------------------------------------- the last good build
    def _from_baseline(self, lk: dict) -> list[dict]:
        """Candidates found by comparing with the last build where this lookup resolved:
        bindings that say the same strings, classes whose CSS rules look the same."""
        bl = self.baseline
        old = bl.results.get(lk["id"])
        if not old or old.get("status") != "resolved":
            return []
        ident = old["result"]
        where = f"{bl.index.build.id} ({(bl.index.build.date or '')[:10]})"
        if "class" in ident:
            return self._css_successors(ident["class"], bl, where)
        if lk["kind"] in ("module", "component", "export") and "file" in ident:
            return self._fingerprint_successors(lk, ident, bl, where)
        return []

    def _corroborate(self, lk: dict, cands: list[dict]) -> None:
        """Class candidates found by name (a style file hashing to the class) get a better score
        when their CSS rules also look like the old class's: a common name such as `Container`
        hashes into many files, the rules tell which one it was."""
        old = self.baseline.results.get(lk["id"])
        if not old or old.get("status") != "resolved" or "class" not in (old.get("result") or {}):
            return
        old_sig = self.baseline.index.css_signatures().get(old["result"]["class"])
        if not old_sig:
            return
        sigs = self.ix.css_signatures()
        for c in cands:
            k = (c.get("identity") or {}).get("class")
            if k and k in sigs:
                j = _jaccard(old_sig, sigs[k])
                # Name and rules agree: the best evidence there is. The rules disagree: the name alone
                # says little (`Container` is a class in hundreds of style files), so the candidate
                # ranks below a class found by its rules alone (those have a score of at least CSS_ALIKE).
                c["score"] = round(0.5 + 0.5 * j, 2) if j >= CSS_ALIKE else round(0.1 + j, 2)
                c["why"] = c.get("why", "") + f"; its CSS rules are {round(j * 100)}% like the old class's"

    def _css_successors(self, cls: str, bl: "Baseline", where: str) -> list[dict]:
        old_sig = bl.index.css_signatures().get(cls)
        if not old_sig:
            return []
        scored = []
        for k, sig in self.ix.css_signatures().items():
            j = _jaccard(old_sig, sig)
            if j >= CSS_ALIKE:
                scored.append((j, k))
        scored.sort(key=lambda x: (-x[0], x[1]))
        out = []
        for j, k in scored[:MAX_CANDIDATES]:
            c, off = self.ix.css_classes.get(k, (None, 0))
            out.append({"identity": {"class": k}, "score": round(j, 2),
                        "evidence": [self.ix.evidence(c, off, "selector")] if c else [],
                        "why": f"its CSS rules match those of {cls} in the last good build {where} "
                               f"({round(j * 100)}% alike)",
                        "suggest": self._class_suggestion(k)})
        return out

    def _class_suggestion(self, cls: str) -> dict:
        """How a pack would name this class: a CSS-module class when a known style file hashes
        to it, else a readable class, else just the observed value."""
        for path in self.style_paths:
            for name in self._known_class_names():
                if css_module_class(path, name) == cls:
                    return {"kind": "cssClass", "find": {"via": "cssModule", "file": path, "name": name, "value": cls}}
        if not is_hashed_class(cls):
            return {"kind": "cssClass", "find": {"via": "global", "name": cls}}
        return {"observedClass": cls, "note": "find the .module.scss file and class name that hash to it "
                                              "(see packages/shim-l3/anchors/README.md, cssModule)"}

    def _known_class_names(self) -> list[str]:
        names = []
        for lk in self.pack["lookups"]:
            f = lk["find"]
            if lk["kind"] == "cssClass":
                names += f.get("keys", []) + [f.get("name") or f.get("key")]
        return [n for n in dict.fromkeys(names) if n]

    def _fingerprint_successors(self, lk: dict, ident: dict, bl: "Baseline", where: str) -> list[dict]:
        bf = bl.index.files.get(ident["file"])
        if bf is None:
            return []
        span = None
        for u in bl.index._units.get(bf.path, []):
            if u.id != ident.get("unit"):
                continue
            if "binding" in ident:
                for b in u.bindings:
                    if b.name == ident["binding"] and bf.line_col(b.start)[0] == ident.get("line"):
                        span = (b.start, b.end)
                        break
            else:
                span = (u.start, u.end)
            break
        if span is None:
            return []
        fp = bl.index.literal_fingerprint(bf, *span)
        if len(fp) < 3:
            return []
        unit_level = lk["kind"] == "module" or ("binding" not in ident)
        shared: dict[tuple, dict] = {}
        for f in self.ix.js:
            for a, _, _, v in f.literals_in(0, len(f.text)):
                if v not in fp:
                    continue
                u, b = self.ix.locate(f, a)
                if u is None or (not unit_level and b is None):
                    continue
                key = (f.path, u.id) if unit_level else (f.path, u.id, b.start)
                e = shared.setdefault(key, {"f": f, "u": u, "b": b, "vals": set(), "first": a})
                e["vals"].add(v)
        rows = []
        for e in shared.values():
            n = len(e["vals"])
            if n < max(2, len(fp) // 5):
                continue
            f, u, b = e["f"], e["u"], e["b"]
            own = self.ix.literal_fingerprint(f, *( (u.start, u.end) if unit_level else (b.start, b.end)))
            j = _jaccard(fp, own)
            ident2 = ({"file": f.path, "unit": u.id, "line": f.line_col(u.start)[0]} if unit_level
                      else _bind_ident(f, u, b, self.ix.reach_of(f, u, b) if lk.get("reach") != "live" else "live"))
            rows.append((j, n, ident2, f, e["first"]))
        rows.sort(key=lambda r: (-r[0], -r[1]))
        out = []
        for j, n, ident2, f, first in rows[:MAX_CANDIDATES]:
            out.append({"identity": ident2, "score": round(min(0.95, j + 0.1 * (n / len(fp))), 2),
                        "evidence": [self.ix.evidence(f, first, "a shared string")],
                        "why": f"says {n} of the {len(fp)} strings of {ident.get('binding') or ident.get('unit')} "
                               f"({ident['file']}:{ident.get('line')}) in the last good build {where}",
                        "suggest": {"note": "pick markers from the strings this candidate shares, and check them "
                                            "with l3-check"}})
        return out

    # -------------------------------------------------------------- marker kinds
    @staticmethod
    def _markers(f: dict) -> tuple[list[tuple[str, str]], list[tuple[str, str]]]:
        pos = [("s", v) for v in f.get("strings", [])] + [("c", v) for v in f.get("contains", [])] + \
              [("p", v) for v in f.get("props", [])]
        neg = [("s", v) for v in f.get("notStrings", [])] + [("p", v) for v in f.get("notProps", [])]
        return pos, neg

    @staticmethod
    def _mlabel(m: tuple[str, str]) -> str:
        return {"s": "string", "c": "contains", "p": "prop"}[m[0]] + " " + json.dumps(m[1], ensure_ascii=False)

    def _module(self, lk: dict) -> dict:
        pos, neg = self._markers(lk["find"])
        found: dict[tuple, dict] = {}
        for m in pos + neg:
            for f, p in self.ix.hits(*m):
                u = self.ix.unit_at(f, p)
                if u is None:
                    continue
                e = found.setdefault((f.path, u.id), {"f": f, "u": u, "m": set(), "first": {}})
                e["m"].add(m)
                e["first"].setdefault(m, p)
        full, partial = [], []
        for e in found.values():
            have_pos = [m for m in pos if m in e["m"]]
            have_neg = [m for m in neg if m in e["m"]]
            ident = {"file": e["f"].path, "unit": e["u"].id, "line": e["f"].line_col(e["u"].start)[0]}
            ev = [self.ix.evidence(e["f"], e["first"][m], self._mlabel(m)) for m in have_pos[:3]]
            row = {"identity": ident, "evidence": ev, "score": len(have_pos) / len(pos),
                   "matched": [self._mlabel(m) for m in have_pos], "lacking": [self._mlabel(m) for m in pos if m not in e["m"]],
                   "excluded_by": [self._mlabel(m) for m in have_neg]}
            if len(have_pos) == len(pos) and not have_neg:
                full.append(row)
            elif have_pos:
                partial.append(row)
        return self._finish(lk, full, partial)

    def _component(self, lk: dict) -> dict:
        f_ = lk["find"]
        pos, neg = self._markers(f_)
        types = f_.get("types", list(anchors_mod.COMPONENT_TYPES))
        in_unit = self.results[f_["in"]]["result"] if "in" in f_ else None
        found = self._binding_hits(pos + neg, in_unit)
        full, partial = [], []
        for e in found.values():
            f, u, b = e["f"], e["u"], e["b"]
            have_pos = [m for m in pos if m in e["m"]]
            have_neg = [m for m in neg if m in e["m"]]
            if not have_pos:
                continue
            reach = "live" if lk["reach"] == "live" else self.ix.reach_of(f, u, b)
            problems = []
            if b.type not in types:
                problems.append(f"is a {b.type}, not a {'/'.join(types)}")
            if reach is None:
                problems.append("not reachable at runtime (" + ("not exported by its webpack module" if self.ix.era == "webpack"
                                                              else "neither exported nor used elsewhere in its chunk") + ")")
            row = {"identity": _bind_ident(f, u, b, reach),
                   "evidence": [self.ix.evidence(f, e["first"][m], self._mlabel(m)) for m in have_pos[:3]],
                   "score": len(have_pos) / len(pos), "matched": [self._mlabel(m) for m in have_pos],
                   "lacking": [self._mlabel(m) for m in pos if m not in e["m"]],
                   "excluded_by": [self._mlabel(m) for m in have_neg], "problems": problems, "_span": (f, b)}
            if len(have_pos) == len(pos) and not have_neg and not problems:
                full.append(row)
            else:
                partial.append(row)
        return self._finish(lk, full, partial)

    def _binding_hits(self, markers: list, in_unit: dict | None) -> dict:
        found: dict[tuple, dict] = {}
        for m in markers:
            for f, p in self.ix.hits(*m):
                u, b = self.ix.locate(f, p)
                if b is None:
                    continue
                if in_unit and (f.path != in_unit["file"] or u.id != in_unit["unit"]):
                    continue
                e = found.setdefault((f.path, u.id, b.start), {"f": f, "u": u, "b": b, "m": set(), "first": {}})
                e["m"].add(m)
                e["first"].setdefault(m, p)
        return found

    # -------------------------------------------------------------- export (shape)
    def _export(self, lk: dict) -> dict:
        f_ = lk["find"]
        members = f_["members"]
        not_members = set(f_.get("notMembers", []))
        extra_pos, _ = self._markers({k: f_[k] for k in ("strings", "props") if k in f_})
        in_unit = self.results[f_["in"]]["result"] if "in" in f_ else None
        cands: dict[tuple, dict] = {}
        # every place a member name occurs proposes its binding / object / CJS module
        for name in members:
            for f, p in self.ix.hits("p", name):
                u, b = self.ix.locate(f, p)
                if u is None:
                    continue
                if in_unit and (f.path != in_unit["file"] or u.id != in_unit["unit"]):
                    continue
                for c in self._shape_candidates(f, u, b, p, f_["type"]):
                    cands.setdefault(c["key"], c)
        full, partial = [], []
        for c in cands.values():
            keys = c["keys"]
            have = [m for m in members if m in keys]
            if not have:
                continue
            bad = sorted(not_members & keys)
            f, u = c["f"], c["u"]
            span = c["span"]
            extra_have = []
            for m in extra_pos:
                if any(span[0] <= p < span[1] for ff, p in self.ix.hits(*m) if ff is f):
                    extra_have.append(m)
            problems = []
            reach = "live" if lk["reach"] == "live" else c["reach"]
            if reach is None:
                problems.append("not reachable at runtime (not exported" + (")" if self.ix.era == "webpack" else
                                                                           " and not used elsewhere in its chunk)"))
            ident = {**c["ident"]}
            if reach:
                ident["reach"] = reach
            total = len(members) + len(extra_pos)
            row = {"identity": ident, "evidence": [self.ix.evidence(f, c["at"], c["what"])],
                   "score": (len(have) + len(extra_have)) / total,
                   "matched": [f"member {m}" for m in have] + [self._mlabel(m) for m in extra_have],
                   "lacking": [f"member {m}" for m in members if m not in keys] +
                              [self._mlabel(m) for m in extra_pos if m not in extra_have],
                   "excluded_by": [f"member {m}" for m in bad], "problems": problems, "_span": (f, c.get("b"))}
            if len(have) == len(members) and len(extra_have) == len(extra_pos) and not bad and not problems:
                full.append(row)
            else:
                partial.append(row)
        return self._finish(lk, full, partial)

    def _shape_candidates(self, f: JsFile, u: Unit, b: Binding | None, p: int, typ: str):
        ix = self.ix
        if typ == "class":
            if b is not None and b.type == "class":
                key = ("class", f.path, u.id, b.start)
                if key not in self._bindings_cache:
                    self._bindings_cache[key] = f.class_members(b)
                yield {"key": key, "keys": self._bindings_cache[key], "f": f, "u": u, "b": b, "span": (b.start, b.end),
                       "reach": ix.reach_of(f, u, b), "ident": _bind_ident(f, u, b, None), "at": b.name_pos,
                       "what": f"class {b.name}"}
            return
        # object: an object literal holding the member as a key ...
        o = self._enclosing_object_of_key(f, p)
        if o is not None:
            key = ("obj", f.path, o)
            if key not in self._bindings_cache:
                ents = f.object_entries(o) or []
                self._bindings_cache[key] = {k for k, _, _ in ents}
            reach = self._object_reach(f, u, o)
            ident = {"file": f.path, "unit": u.id, "object": f.line_col(o)[0]}
            if b is not None and b.start == o:
                ident["binding"] = b.name
            yield {"key": key, "keys": self._bindings_cache[key], "f": f, "u": u, "b": b,
                   "span": (o, f.close_of(o) + 1), "reach": reach, "ident": ident, "at": o, "what": "object literal"}
        # ... or a CommonJS module assigning `exports.member = ...`
        cjs = self._cjs_of(f, u, b)
        if cjs is not None:
            key, names, span, reach, ident, at = cjs
            yield {"key": key, "keys": names, "f": f, "u": u, "b": b, "span": span, "reach": reach, "ident": ident,
                   "at": at, "what": "CommonJS exports"}

    def _enclosing_object_of_key(self, f: JsFile, p: int) -> int | None:
        s = f.masked
        # a key is followed by `:` (identifier keys) or is a quoted key (handled by value hits)
        j = p
        while j < len(s) and _is_id(s[j]):
            j += 1
        while j < len(s) and s[j] in " \t\r\n":
            j += 1
        if j >= len(s) or s[j] != ":":
            return None
        return self._enclosing_brace(f, p)

    @staticmethod
    def _enclosing_brace(f: JsFile, p: int) -> int | None:
        i = bisect.bisect_left(f.opens, p) - 1
        steps = 0
        while i >= 0 and steps < 20000:
            o, c = f.opens[i], f.closes[i]
            if (c > p or c < 0) and f.text[o] == "{":
                return o if c > p else None
            if c > p and f.text[o] in "([":
                return None                      # inside a call or array, not directly in an object
            i -= 1
            steps += 1
        return None

    def _object_reach(self, f: JsFile, u: Unit, o: int) -> str | None:
        if any(a == o for a, _ in u.exports_object):
            return "export"
        b = u.binding_at(o)
        if b is not None and b.start == o:
            return self.ix.reach_of(f, u, b)
        return None

    _RE_CJS_WRAP = re.compile(r"\s*[A-Za-z_$][\w$]*\s*\(\s*(?:function\s*[\w$]*\s*\(\s*([A-Za-z_$][\w$]*)|\(\s*([A-Za-z_$][\w$]*)"
                              r"|([A-Za-z_$][\w$]*)\s*=>)")

    def _cjs_of(self, f: JsFile, u: Unit, b: Binding | None):
        """The CommonJS module around a position: a webpack module factory (exports = its 2nd
        parameter or `module.exports`), or in an ES chunk a top-level `x = wrap((exports) => ...)`."""
        if self.ix.era == "webpack":
            if len(u.params) < 2:
                return None
            key = ("cjs", f.path, u.id)
            if key not in self._bindings_cache:
                names = self._assigned(f, u.start, u.end, [u.params[1], u.params[0] + ".exports"])
                self._bindings_cache[key] = names
            names = self._bindings_cache[key]
            if not names:
                return None
            return key, names, (u.start, u.end), "export", {"file": f.path, "unit": u.id}, u.start
        if b is None or b.type != "expr":
            return None
        m = self._RE_CJS_WRAP.match(f.masked, b.start, b.end)
        if not m:
            return None
        param = m.group(1) or m.group(2) or m.group(3)
        key = ("cjs", f.path, u.id, b.start)
        if key not in self._bindings_cache:
            self._bindings_cache[key] = self._assigned(f, b.start, b.end, [param])
        names = self._bindings_cache[key]
        if not names:
            return None
        reach = self.ix.reach_of(f, u, b)
        return key, names, (b.start, b.end), reach, _bind_ident(f, u, b, None), b.name_pos

    def _assigned(self, f: JsFile, a: int, b: int, targets: list[str]) -> set[str]:
        """Which of the pack's member names the CommonJS module in [a, b) assigns to its
        exports (`exports.name = ...`, `module.exports.name = ...`)."""
        out: set[str] = set()
        tg = [re.compile(r"(?:^|[^\w$.])" + re.escape(t).replace(r"\.", r"\s*\.\s*") + r"\s*$") for t in targets]
        for name in self._member_names:
            rx = re.compile(r"\.\s*" + re.escape(name) + r"\s*=(?![=>])")
            for m in rx.finditer(f.masked, a, b):
                before = f.masked[max(a, m.start() - 40):m.start()]
                if any(t.search(before) for t in tg):
                    out.add(name)
                    break
        return out

    # -------------------------------------------------------------- CSS classes
    def _cssClass(self, lk: dict) -> dict:
        f_ = lk["find"]
        return {"classMap": self._class_map, "cssModule": self._css_module, "global": self._css_global}[f_["via"]](lk)

    def _class_maps_with(self, keys: list[str]) -> dict[tuple, dict]:
        maps: dict[tuple, dict] = {}
        for k in keys:
            hits = [(f, p, "p") for f, p in self.ix.hits("p", k)] + [(f, p, "s") for f, p in self.ix.hits("s", k)]
            for f, p, kind in hits:
                if kind == "s":
                    # a quoted key: the literal must be followed by `:`
                    e = p + len(k)
                    while e < len(f.text) and f.text[e] != f.text[p - 1]:
                        e += 1
                    j = e + 1
                    while j < len(f.masked) and f.masked[j] in " \t\r\n":
                        j += 1
                    if j >= len(f.masked) or f.masked[j] != ":":
                        continue
                    o = self._enclosing_brace(f, p - 1)
                else:
                    o = self._enclosing_object_of_key(f, p)
                if o is None or (f.path, o) in maps:
                    continue
                ents = f.object_entries(o)
                if not ents:
                    continue
                d = {}
                for key, kpos, val in ents:
                    d.setdefault(key, (val, kpos))
                strings = sum(1 for v, _ in d.values() if isinstance(v, str))
                if strings < 2 or strings < len(d) / 2:
                    continue                      # not a class map
                u = self.ix.unit_at(f, o)
                maps[(f.path, o)] = {"f": f, "o": o, "u": u, "entries": d}
        return maps

    def _class_map(self, lk: dict) -> dict:
        f_ = lk["find"]
        keys, key = f_["keys"], f_.get("key")     # without `key`, the whole map
        not_keys = set(f_.get("notKeys", []))
        maps = self._class_maps_with(keys)
        full, partial = [], []
        for m in maps.values():
            f, o, u, ents = m["f"], m["o"], m["u"], m["entries"]
            have = [k for k in keys if k in ents]
            bad = sorted(not_keys & set(ents))
            reach = self._object_reach(f, u, o) if u else None
            val = ents.get(key, (None, None))[0] if key else None
            problems = []
            if reach is None:
                problems.append("class map not reachable at runtime (not a module export)")
            if key in ents and not isinstance(val, str):
                problems.append(f"{key} is not a string")
            ident = {"class": val} if isinstance(val, str) else {"file": f.path, "unit": u.id if u else None,
                                                                   "object": f.line_col(o)[0]}
            ev = [self.ix.evidence(f, ents[key][1] if key in ents else o, f"class map key {key}" if key in ents
                                   else "class map")]
            row = {"identity": ident, "evidence": ev, "score": len(have) / len(keys),
                   "matched": [f"key {k}" for k in have], "lacking": [f"key {k}" for k in keys if k not in ents],
                   "excluded_by": [f"key {k}" for k in bad], "problems": problems,
                   "map": {"file": f.path, "line": f.line_col(o)[0], "keys": len(ents)},
                   # without `key` the runtime gets the whole map: maps with the same entries are one
                   "_value": val if key else json.dumps({k: v for k, (v, _) in sorted(ents.items())})}
            if key and key not in ents:
                close = difflib.get_close_matches(key, [k for k in ents if k not in keys], n=3, cutoff=0.6)
                if close:
                    row["suggest"] = {"renamedKey": close, "why": f"{key} is gone from a map that has "
                                                                  f"{len(have)}/{len(keys)} of the keys; similar keys there"}
            if len(have) == len(keys) and not bad and not problems:
                full.append(row)
            elif have:
                row.pop("_value")
                partial.append(row)
        # several maps may carry the same key with the same value (a CSS module bundled
        # twice): what the runtime gets is the value, so count distinct values
        by_val: dict[str, dict] = {}
        for r in full:
            v = r.pop("_value")
            if v in by_val:
                by_val[v].setdefault("duplicates", []).append(r["evidence"][0])
            else:
                by_val[v] = r
        if not key and len(by_val) > 1:
            # a whole map that several modules bundle: the runtime merges them (resolver.ts mergeMaps),
            # so it resolves; the first map in the order of their sorted entries stands for them
            first, *rest = [by_val[v] for v in sorted(by_val)]
            first["merged"] = [r["evidence"][0] for r in rest]
            by_val = {"": first}
        res = self._finish(lk, list(by_val.values()), partial)
        if res["status"] == "missing" and key:
            res["candidates"] = res["candidates"] + self._class_successors(key)     # ranked in run()
        return res

    def _class_successors(self, name: str) -> list[dict]:
        """Where a class named `name` went: the Vite CSS-module hash of `name` in a known style
        file, or a readable class of the same name."""
        out = []
        for path in self.style_paths:
            cls = css_module_class(path, name)
            if cls in self.ix.css_classes:
                c, off = self.ix.css_classes[cls]
                out.append({"identity": {"class": cls}, "score": 0.6,
                            "evidence": [self.ix.evidence(c, off, f"{name} hashed from {path}")],
                            "why": f"the Vite CSS-module name of {name} in {path} is in this build's CSS",
                            "suggest": {"kind": "cssClass", "find": {"via": "cssModule", "file": path, "name": name,
                                                                     "value": cls}}})
        if name in self.ix.css_classes and not is_hashed_class(name):
            c, off = self.ix.css_classes[name]
            out.append({"identity": {"class": name}, "score": 0.6, "evidence": [self.ix.evidence(c, off, "readable class")],
                        "why": f"a readable (global) class named {name} exists",
                        "suggest": {"kind": "cssClass", "find": {"via": "global", "name": name}}})
        return out

    def _css_module(self, lk: dict) -> dict:
        f_ = lk["find"]
        val = f_["value"]
        if val in self.ix.css_classes:
            c, off = self.ix.css_classes[val]
            ev = [self.ix.evidence(c, off, "selector")]
            for f, p in list(self.ix.hits("s", val))[:2]:
                ev.append(self.ix.evidence(f, p, "used in code"))
            return {"status": "resolved", "result": {"class": val}, "evidence": ev, "matches": [], "candidates": []}
        cands = [c for c in self._class_successors(f_["name"]) if c["identity"]["class"] != val]
        code = list(self.ix.hits("s", val))[:2]
        if code:
            # in code but without a style: the element exists but nothing styles it
            ev = [self.ix.evidence(f, p, "used in code, but no selector uses it") for f, p in code]
            return {"status": "resolved", "result": {"class": val}, "evidence": ev, "matches": [], "candidates": [],
                    "warning": "the class is used in code but no stylesheet selects it"}
        return {"status": "missing", "result": None, "evidence": [], "matches": [], "candidates": cands[:MAX_CANDIDATES],
                "hint": f"{f_['name']} hashed from {f_['file']} ({val}) is in no stylesheet or code of this build"}

    def _css_global(self, lk: dict) -> dict:
        name = lk["find"]["name"]
        if name in self.ix.css_classes:
            c, off = self.ix.css_classes[name]
            return {"status": "resolved", "result": {"class": name}, "evidence": [self.ix.evidence(c, off, "selector")],
                    "matches": [], "candidates": []}
        readable = [k for k in self.ix.css_classes if not is_hashed_class(k)]
        close = difflib.get_close_matches(name, readable, n=MAX_CANDIDATES, cutoff=0.7)
        cands = []
        for i, k in enumerate(close):
            c, off = self.ix.css_classes[k]
            cands.append({"rank": i + 1, "identity": {"class": k}, "score": round(difflib.SequenceMatcher(None, name, k).ratio(), 2),
                          "evidence": [self.ix.evidence(c, off, "selector")], "why": "readable class with a similar name",
                          "suggest": {"kind": "cssClass", "find": {"via": "global", "name": k}}})
        return {"status": "missing", "result": None, "evidence": [], "matches": [], "candidates": cands}

    # -------------------------------------------------------------- routes
    def _route(self, lk: dict) -> dict:
        path = lk["find"]["path"]
        sites = []
        near = []
        for f in self.ix.js:
            folder = self.ix._folders.get(f.path)
            if folder is None:
                folder = self.ix._folders[f.path] = _TemplateFolder(f, self._unit_bounds(f))
            for start, parts in folder.templates():
                quasis = [f.text[a:b] for a, b in parts]
                if not any(q for q in quasis):
                    continue
                if not all(q in path for q in quasis if q):
                    if any("/" in q for q in quasis):
                        v = folder.fold(start, parts)
                        if v and v.startswith("/"):
                            near.append((f, start, v))
                    continue
                v = folder.fold(start, parts)
                if v == path:
                    sites.append((f, start))
                elif v and v.startswith("/"):
                    near.append((f, start, v))
            for p in f.value_hits.get(path, ()):
                sites.append((f, p))
        if len(sites) == 1:
            f, p = sites[0]
            return {"status": "resolved", "result": {"path": path}, "evidence": [self.ix.evidence(f, p, "route built here")],
                    "matches": [], "candidates": []}
        if sites:
            return {"status": "ambiguous", "result": None, "evidence": [],
                    "matches": [{"identity": {"path": path, "file": f.path, "line": f.line_col(p)[0]},
                                 "evidence": [self.ix.evidence(f, p, "route built here")]} for f, p in sites[:MAX_MATCHES]],
                    "candidates": []}
        scored = sorted({(round(difflib.SequenceMatcher(None, path, v).ratio(), 2), v, f.path, p): (f, p)
                         for f, p, v in near}.items(), key=lambda kv: -kv[0][0])
        cands = []
        seen = set()
        for (score, v, _, p), (f, _) in scored:
            if v in seen or score < 0.6:
                continue
            seen.add(v)
            cands.append({"rank": len(cands) + 1, "identity": {"path": v}, "score": score,
                          "evidence": [self.ix.evidence(f, p, f"builds {v}")], "why": "a route with a similar shape",
                          "suggest": {"kind": "route", "find": {"path": v}}})
            if len(cands) >= MAX_CANDIDATES:
                break
        return {"status": "missing", "result": None, "evidence": [], "matches": [], "candidates": cands}

    def _unit_bounds(self, f: JsFile):
        def bounds(pos: int):
            u = self.ix.unit_at(f, pos)
            return (u.start, u.end) if u else None
        return bounds

    # -------------------------------------------------------------- DOM anchors
    def _domAnchor(self, lk: dict) -> dict:
        f_ = lk["find"]
        comp = self.results[f_["component"]]
        ident = comp["result"]
        f = self.ix.files[ident["file"]]
        u = next(x for x in self.ix._units[f.path] if x.id == ident["unit"])
        b = next(x for x in u.bindings if x.name == ident["binding"] and f.line_col(x.start)[0] == ident["line"])
        prop = f_["prop"]
        sites = []
        for p in f.ident_hits.get(prop, ()):
            if b.start <= p < b.end and self._enclosing_object_of_key(f, p) is not None:
                sites.append(p)
        if len(sites) == 1:
            return {"status": "resolved", "result": {"component": ident, "prop": prop, "place": f_["place"]},
                    "evidence": [self.ix.evidence(f, sites[0], f"element whose child gets {prop}")],
                    "matches": [], "candidates": []}
        if sites:
            return {"status": "ambiguous", "result": None, "evidence": [],
                    "matches": [{"identity": {"component": ident, "prop": prop, "line": f.line_col(p)[0]},
                                 "evidence": [self.ix.evidence(f, p, prop)]} for p in sites[:MAX_MATCHES]],
                    "candidates": []}
        keys = {}
        for p, name in f.idents_in(b.start, b.end):
            if name not in keys and self._enclosing_object_of_key(f, p) is not None:
                keys[name] = p
        close = difflib.get_close_matches(prop, list(keys), n=MAX_CANDIDATES, cutoff=0.6)
        cands = [{"rank": i + 1, "identity": {"component": ident, "prop": k},
                  "score": round(difflib.SequenceMatcher(None, prop, k).ratio(), 2),
                  "evidence": [self.ix.evidence(f, keys[k], f"prop {k}")], "why": "a prop with a similar name in the component",
                  "suggest": {"kind": "domAnchor", "find": {**f_, "prop": k}}} for i, k in enumerate(close)]
        return {"status": "missing", "result": None, "evidence": [], "matches": [], "candidates": cands,
                "hint": f"{prop} is no longer passed anywhere in {ident['binding']} ({ident['file']}:{ident['line']})"}

    # -------------------------------------------------------------- shared
    def _finish(self, lk: dict, full: list[dict], partial: list[dict]) -> dict:
        for r in full + partial:
            r["score"] = round(r["score"], 2)
        if len(full) == 1:
            r = full[0]
            return {"status": "resolved", "result": r["identity"], "evidence": r["evidence"], "matches": [],
                    "candidates": [], **{k: r[k] for k in ("duplicates", "merged") if r.get(k)}}
        if len(full) > 1:
            matches = [{k: v for k, v in r.items() if not k.startswith("_") and k not in ("score",)}
                       for r in full[:MAX_MATCHES]]
            return {"status": "ambiguous", "result": None, "evidence": [], "matches": matches,
                    "match_count": len(full), "candidates": self._disambiguate(full)}
        partial.sort(key=lambda r: (-r["score"], len(r.get("problems", [])) + len(r.get("excluded_by", [])),
                                    identity_key(r["identity"]) or ""))
        cands = []
        for r in partial[:MAX_CANDIDATES]:
            c = {k: v for k, v in r.items() if not k.startswith("_")}
            c["rank"] = len(cands) + 1
            why = []
            if r.get("lacking"):
                why.append("lacks " + ", ".join(r["lacking"]))
            if r.get("excluded_by"):
                why.append("has excluded " + ", ".join(r["excluded_by"]))
            why += r.get("problems", [])
            c["why"] = "; ".join(why) or "partial match"
            cands.append(c)
        return {"status": "missing", "result": None, "evidence": [], "matches": [], "candidates": cands}

    def _disambiguate(self, full: list[dict]) -> list[dict]:
        """For ambiguous lookups: per match, literal values found only in it, to add as markers."""
        per = []
        for r in full[:MAX_MATCHES]:
            span = r.get("_span")
            vals = set()
            if span and span[1] is not None:
                f, b = span
                n = 0
                for _, _, _, v in f.literals_in(b.start, min(b.end, b.start + 400_000)):
                    if 4 <= len(v) <= 60 and re.search(r"[A-Za-z]{3}", v) and v.isprintable():
                        vals.add(v)
                        n += 1
                        if n > 3000:
                            break
            per.append((r, vals))
        counts: dict[str, int] = {}
        for _, vals in per:
            for v in vals:
                counts[v] = counts.get(v, 0) + 1
        out = []
        for r, vals in per:
            uniq = sorted((v for v in vals if counts[v] == 1), key=lambda v: (-len(v) if len(v) <= 40 else 0, v))[:3]
            if uniq:
                out.append({"rank": len(out) + 1, "identity": r["identity"], "score": 1.0, "evidence": r["evidence"],
                            "why": "one of the matches; these strings occur in it and in no other match",
                            "suggest": {"addStrings": uniq}})
        return out


class _TemplateFolder:
    """Folds route-building template literals to strings, statically (nothing is run).

    Only these forms are folded; anything else makes a template unfoldable: template text,
    `${x ?? "lit"}` / `${x || "lit"}` (the default), `${NAME}` for a name bound to a string
    literal, and `${fn(x)}` for a name bound to `(x) => `template`` (up to 3 levels). A name
    means its nearest definition before the use in the same unit (webpack module or chunk):
    minified names repeat across modules, and route tables declare their parts just before
    using them."""

    def __init__(self, f: JsFile, unit_of):
        self.f = f
        self.unit_of = unit_of               # position -> (start, end) of its unit, or None
        self._consts: dict[str, list[tuple[int, str]]] | None = None
        self._fns: dict[str, list[tuple[int, int]]] = {}

    def templates(self):
        """(backtick position, [(text start, end) ...]) for every template literal."""
        f = self.f
        text = f.text
        n = len(f.lit_s)
        for i in range(n):
            a = f.lit_s[i]
            if f.lit_kind[i] == ord("t") and a > 0 and text[a - 1] == "`":
                parts = self._parts_from(i)
                if parts:
                    yield a - 1, parts

    def _parts_from(self, i: int):
        f = self.f
        parts = [(f.lit_s[i], f.lit_e[i])]
        e = f.lit_e[i]
        j = i
        while e < len(f.text) and f.text[e:e + 2] == "${":
            c = f.close_of(e + 1)
            if c < 0:
                return None
            k = bisect.bisect_left(f.lit_s, c + 1, j + 1)
            if k >= len(f.lit_s) or f.lit_s[k] != c + 1 or f.lit_kind[k] != ord("t"):
                return None
            parts.append((f.lit_s[k], f.lit_e[k]))
            e = f.lit_e[k]
            j = k
        return parts

    _RE_EQ_QUOTE = re.compile(r"=\s*([\"'`])")
    _RE_NAME_BEFORE = re.compile(r"([A-Za-z_$][\w$]*)\s*$")
    _RE_ARROW_TPL = re.compile(r"=>\s*`")
    _RE_FN_BEFORE = re.compile(r"([A-Za-z_$][\w$]*)\s*=\s*(?:\(\s*[A-Za-z_$][\w$]*\s*(?:=[^,)]*)?\)|[A-Za-z_$][\w$]*)\s*$")

    def _load(self):
        f = self.f
        s = f.masked
        consts: dict[str, list[tuple[int, str]]] = {}
        for m in self._RE_EQ_QUOTE.finditer(s):
            e = m.start()
            if e > 0 and s[e - 1] in "=!<>+-*/%&|^?":
                continue                           # ==, !=, <=, +=, ...
            nm = self._RE_NAME_BEFORE.search(s, max(0, e - 80), e)
            if not nm or (nm.start() > 0 and (_is_id(s[nm.start() - 1]) or s[nm.start() - 1] == ".")):
                continue
            q = m.start(1)
            v = f.literal_value(q + 1)
            if v is None:
                continue
            if m.group(1) == "`":
                k = bisect.bisect_left(f.lit_s, q + 1)
                end = f.lit_e[k] if k < len(f.lit_s) else -1
                if end < 0 or f.text[end:end + 1] != "`":
                    continue                       # a template with substitutions is not a constant
            consts.setdefault(nm.group(1), []).append((nm.start(), v))
        fns: dict[str, list[tuple[int, int]]] = {}
        for m in self._RE_ARROW_TPL.finditer(s):
            fm = self._RE_FN_BEFORE.search(s, max(0, m.start() - 120), m.start())
            if not fm or (fm.start() > 0 and (_is_id(s[fm.start() - 1]) or s[fm.start() - 1] == ".")):
                continue
            fns.setdefault(fm.group(1), []).append((fm.start(), m.end() - 1))
        for d in (consts, fns):
            for v in d.values():
                v.sort()
        self._consts, self._fns = consts, fns

    def _nearest(self, defs, pos: int):
        if not defs:
            return None
        i = bisect.bisect_left(defs, (pos,)) - 1
        if i < 0:
            return None
        dpos, val = defs[i]
        bounds = self.unit_of(pos)
        if bounds is not None and not bounds[0] <= dpos < bounds[1]:
            return None
        return val

    def fold(self, start: int, parts: list[tuple[int, int]], depth: int = 0) -> str | None:
        if self._consts is None:
            self._load()
        f = self.f
        out = []
        for i, (a, b) in enumerate(parts):
            raw = f.text[a:b]
            out.append(decode_string(raw) if "\\" in raw else raw)
            if i + 1 < len(parts):
                v = self._expr(b + 2, parts[i + 1][0] - 1, start, depth)
                if v is None:
                    return None
                out.append(v)
        return "".join(out)

    _RE_DEFAULT = re.compile(r"\s*[A-Za-z_$][\w$.]*\s*(?:\?\?|\|\|)\s*([\"'`])")
    _RE_NAMEONLY = re.compile(r"\s*([A-Za-z_$][\w$]*)\s*$")
    _RE_CALL1 = re.compile(r"\s*([A-Za-z_$][\w$]*)\s*\(\s*[A-Za-z_$][\w$.]*\s*\)\s*$")

    def _expr(self, a: int, b: int, at: int, depth: int) -> str | None:
        f = self.f
        s = f.masked[a:b]
        m = self._RE_DEFAULT.match(s)
        if m:
            return f.literal_value(a + m.start(1) + 1)
        m = self._RE_NAMEONLY.match(s)
        if m:
            return self._nearest(self._consts.get(m.group(1)), at)
        m = self._RE_CALL1.match(s)
        if m and depth < 3:
            bt = self._nearest(self._fns.get(m.group(1)), at)
            if bt is None:
                return None
            k = bisect.bisect_left(f.lit_s, bt + 1)
            if k >= len(f.lit_s) or f.lit_s[k] != bt + 1:
                return None
            parts = self._parts_from(k)
            return self.fold(bt, parts, depth + 1) if parts else None
        return None


# ---------------------------------------------------------------------------- the check
def _merge_candidates(first: list[dict], rest: list[dict]) -> list[dict]:
    """Ranked candidates from several sources, best score first, one per identity."""
    seen: dict[str, dict] = {}
    out = []
    for c in sorted(first + rest, key=lambda c: -(c.get("score") or 0)):
        k = identity_key(c.get("identity"))
        if k in seen:
            kept = seen[k]
            if c.get("suggest") and (not kept.get("suggest") or "observedClass" in kept["suggest"]):
                kept["suggest"] = c["suggest"]
            kept["why"] = kept.get("why", "") + "; also: " + c.get("why", "")
            continue
        seen[k] = c
        out.append(c)
    for i, c in enumerate(out[:MAX_CANDIDATES]):
        c["rank"] = i + 1
    return out[:MAX_CANDIDATES]


@dataclass
class Baseline:
    """The last build where a pack resolved (its `verified` build, or the previous build in a
    replay), with that pack's results there."""
    index: BuildIndex
    results: dict[str, dict]


def baseline_for(index: BuildIndex, pack: dict) -> Baseline:
    return Baseline(index, Resolver(index, pack).run())


def check_pack(index: BuildIndex, pack: dict, path: str | None = None, baseline: Baseline | None = None) -> dict:
    ok_applies, why = anchors_mod.applies(pack, index.bundler, index.build.clstamp)
    res = Resolver(index, pack, baseline).run()
    lookups = [res[lk["id"]] for lk in pack["lookups"]]
    for r in lookups:
        for c in r.get("candidates", []):
            c.pop("_span", None)
        for c in r.get("matches", []):
            c.pop("_span", None)
    counts = {s: sum(1 for r in lookups if r["status"] == s) for s in ("resolved", "ambiguous", "missing", "blocked")}
    points = {}
    for name, pt in pack["points"].items():
        broken = [x for x in pt["lookups"] if res[x]["status"] != "resolved"]
        points[name] = {"ok": not broken, "lookups": pt["lookups"], "broken": broken, "description": pt["description"]}
    out = {"path": path, "id": pack["id"], "version": pack["version"], "appliesTo": pack["appliesTo"],
           "applies": ok_applies, "applies_reason": why, "ok": counts["resolved"] == len(lookups),
           "summary": counts, "points": points, "lookups": lookups}
    if baseline is not None:
        out["baseline"] = baseline.index.meta()
    return out


def run(index: BuildIndex, packs: list[tuple[str, dict]], baselines: dict[str, Baseline] | None = None,
        notes: list[str] | None = None) -> dict:
    baselines = baselines or {}
    out = [check_pack(index, p, path, baselines.get(p["id"])) for path, p in packs]
    applicable = [p for p in out if p["applies"]]
    ok = bool(applicable) and all(p["ok"] for p in applicable)
    rep = {"schema": REPORT_SCHEMA, "build": index.meta(), "packs": out, "ok": ok,
           "applicable_packs": [p["id"] for p in applicable]}
    if not applicable:
        rep["problem"] = f"no anchor pack applies to this build ({index.bundler}, CLSTAMP {index.build.clstamp})"
    if notes:
        rep["notes"] = notes
    return _clean_tree(rep)


# ---------------------------------------------------------------------------- reports
def _md_code(s: str) -> str:
    """Inline code for untrusted text, safe inside a markdown table (mdsafe, as in the issue)."""
    return mdsafe.code(clean(str(s), 160), 160, table=True)


def _md_text(s: str) -> str:
    """Plain text from untrusted input: no markdown, HTML, links, mentions or references can be
    formed (mdsafe, as in the issue: the report is the run's job summary)."""
    return mdsafe.text(clean(str(s), 300), 300)


def _ev(ev: dict) -> str:
    return f"{_md_text(ev['file'])}:{ev['line']}" + (f" ({_md_text(ev['note'])})" if ev.get("note") else "")


def _ident(i: dict | None) -> str:
    if not i:
        return "?"
    if "class" in i and i["class"]:
        return _md_code(i["class"])
    if "component" in i:
        return f"{_ident(i['component'])} prop {_md_code(i.get('prop', ''))}"
    if "path" in i and "file" not in i:
        return _md_code(i["path"])
    bits = [_md_text(i.get("file", ""))]
    if i.get("unit") is not None and i.get("unit") != i.get("file"):
        bits.append(f"module {_md_text(str(i['unit']))}")
    if "binding" in i:
        bits.append(_md_code(i["binding"]))
    if "object" in i:
        bits.append(f"object at line {i['object']}")
    if i.get("exports"):
        bits.append("exported as " + ", ".join(_md_text(x) for x in i["exports"][:3]))
    if i.get("reach"):
        bits.append(f"reach {i['reach']}")
    return " ".join(bits)


def _build_line(b: dict) -> str:
    return (f"CLSTAMP {b.get('clstamp') or '?'} ({(b.get('commit') or b.get('id') or '')[:8]}, "
            f"{(b.get('date') or '?')[:10]}, {b.get('bundler')})")


def to_text(rep: dict) -> str:
    out = [f"L3 anchor check: {_build_line(rep['build'])}"]
    if rep.get("problem"):
        out.append(f"FAIL: {rep['problem']}")
    for p in rep["packs"]:
        s = p["summary"]
        state = "OK" if p["ok"] else "BROKEN"
        out.append(f"{p['id']} v{p['version']} ({'applies' if p['applies'] else 'does not apply: ' + p['applies_reason']}): "
                   f"{state}, {s['resolved']} resolved, {s['ambiguous']} ambiguous, {s['missing']} missing, "
                   f"{s['blocked']} blocked")
        for name, pt in p["points"].items():
            out.append(f"  point {name}: {'ok' if pt['ok'] else 'PAUSED, broken: ' + ', '.join(pt['broken'])}")
        for r in p["lookups"]:
            if r["status"] == "resolved":
                continue
            out.append(f"  {r['status']:9} {r['id']} ({r['kind']})")
            for m in r.get("matches", [])[:5]:
                e = (m.get("evidence") or [{}])[0]
                out.append(f"      match   {e.get('file')}:{e.get('line')}  {e.get('snippet', '')}")
            for c in r.get("candidates", [])[:3]:
                e = (c.get("evidence") or [{}])[0]
                out.append(f"      cand #{c.get('rank', '?')} score {c.get('score')}: {e.get('file')}:{e.get('line')}  "
                           f"{c.get('why', '')}")
    out.append("PASS" if rep["ok"] else "FAIL")
    return "\n".join(out) + "\n"


def to_markdown(rep: dict) -> str:
    b = rep["build"]
    out = ["## L3 anchor check", "", f"Build: {_build_line(b)}, {b['js_files']} JS / {b['css_files']} CSS files", ""]
    if rep.get("problem"):
        out += [f"**FAIL**: {_md_text(rep['problem'])}", ""]
    for p in rep["packs"]:
        s = p["summary"]
        head = "**OK**" if p["ok"] else "**BROKEN**"
        out += [f"### `{p['id']}` v{p['version']}: {head}" + ("" if p["applies"] else " (does not apply to this build)"), "",
                f"{_md_text(p['applies_reason'])}. {s['resolved']} resolved, {s['ambiguous']} ambiguous, "
                f"{s['missing']} missing, {s['blocked']} blocked.", "",
                "| point | state | broken lookups |", "|---|---|---|"]
        for name, pt in p["points"].items():
            out.append(f"| {name} | {'ok' if pt['ok'] else 'paused'} | {', '.join(_md_code(x) for x in pt['broken'])} |")
        bad = [r for r in p["lookups"] if r["status"] != "resolved"]
        if bad:
            out += ["", "What to fix (edit the lookup's `find` in the pack, then run `l3-check` against this build "
                        "until it resolves):", ""]
        for r in bad:
            out.append(f"#### `{r['id']}`: {r['status']}")
            out.append("")
            out.append(_md_text(r["description"]))
            out.append("")
            if r["status"] == "blocked":
                out.append("Blocked by: " + ", ".join(_md_code(x) for x in r["blocked_by"]))
            if r.get("hint"):
                out.append(_md_text(r["hint"]))
            if r.get("matches"):
                out += [f"{r.get('match_count', len(r['matches']))} matches (exactly one is required):", "",
                        "| match | where | snippet |", "|---|---|---|"]
                for m in r["matches"]:
                    e = (m.get("evidence") or [{}])[0]
                    out.append(f"| {_ident(m['identity'])} | {_ev(e) if e else ''} | {_md_code(e.get('snippet', ''))} |")
                out.append("")
            if r.get("candidates"):
                out += ["Candidates (best first):", "", "| # | score | candidate | where | why | suggested change |",
                        "|---|---|---|---|---|---|"]
                for c in r["candidates"]:
                    e = (c.get("evidence") or [{}])[0]
                    sug = _md_code(json.dumps(c["suggest"], ensure_ascii=False)) if c.get("suggest") else ""
                    out.append(f"| {c.get('rank', '')} | {c.get('score', '')} | {_ident(c['identity'])} | "
                               f"{_ev(e) if e else ''} | {_md_text(c.get('why', ''))} | {sug} |")
                out.append("")
            elif r["status"] != "blocked":
                out += ["No candidates found.", ""]
        out.append("")
    out.append("**PASS**" if rep["ok"] else "**FAIL**")
    return "\n".join(out) + "\n"


def to_json(rep: dict) -> str:
    return json.dumps(rep, indent=1, ensure_ascii=False) + "\n"
