# SPDX-License-Identifier: GPL-2.0-or-later
"""Facts about one Steam client UI build, read statically from its `steamui` files.

Everything here is regexes plus the lexical scanner in `jsscan`; nothing from the build
is executed. The extraction rules follow the seam-stability study (Prototype C) with
these fixes:

* argument counting ignores a formatter's trailing comma (`f(\\n  a,\\n)` has 1 argument),
  and is string/template/comment/regex aware;
* call sites written with optional chaining (`SteamClient?.Apps?.RunGame?.(x)`), split
  across lines (`SteamClient.Window\\n  .SetWindowIcon(x)`) or inside a template literal's
  `${}` (`` `secret=${await SteamClient.OpenVR.GetWebSecret()}` ``) are counted;
* spread calls (`f(...args)`) are recorded separately and never count as an arity;
* the CSS class parser handles backslash escapes outside strings (`[title=\\"x\\"]`).
"""
from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import Iterable

from .jsscan import count_call_args, in_literal

FACTS_VERSION = 6  # bump when extraction changes, to invalidate caches

# Every pattern that runs over whole bundles starts with a literal, so the regex engine can
# skip ahead quickly (a leading look-behind or alternation makes it 20-100x slower on 40 MB
# of JS); the "not preceded by an identifier character" check is done by hand (_bounded).
_ID_CHARS = frozenset("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_$")


def _bounded(js: str, pos: int, also: str = "") -> bool:
    return pos == 0 or (js[pos - 1] not in _ID_CHARS and js[pos - 1] not in also)


# `SteamClient.Ns.Member`, `SteamClient?.Ns?.Member`, whitespace/newlines allowed.
RE_SC = re.compile(r"SteamClient\s*\??\.\s*([A-Z][A-Za-z0-9_]*)\s*\??\.\s*([A-Za-z_$][\w$]*)")
RE_SC_NS = re.compile(r"SteamClient\s*\??\.\s*([A-Z][A-Za-z0-9_]*)")
RE_CALL_OPEN = re.compile(r"\s*(?:\?\.\s*)?\(")
# window.X = / globalThis.X = / window["X"] = / Object.defineProperty(window, "X", ...)
RE_GLOBALS = [
    (re.compile(r"window\s*\.\s*([A-Za-z_$][\w$]*)\s*=(?![=>])"), True),
    (re.compile(r"globalThis\s*\.\s*([A-Za-z_$][\w$]*)\s*=(?![=>])"), True),
    (re.compile(r"window\s*\[\s*[\"'`]([A-Za-z_$][\w$]*)[\"'`]\s*\]\s*=(?![=>])"), True),
    (re.compile(r"Object\.defineProperty\(\s*(?:window|globalThis)\s*,\s*[\"'`]([A-Za-z_$][\w$]*)[\"'`]"), False),
]
RE_VGP = re.compile(r"vgp_[a-z][a-z0-9_]*")
# A compiled TypeScript enum member: e[(e.NAME = 3)] = "NAME"  (minified: e[e.NAME=3]="NAME")
RE_ENUM = re.compile(r"([A-Za-z_$][\w$]*)\[\s*\(?\s*\1\s*\.\s*([A-Z][A-Z0-9_]*)\s*=\s*(-?\d+)\s*\)?\s*\]\s*=\s*"
                     r"[\"'`]\2[\"'`]")
RE_ENUM_GAP = re.compile(r"[\s,;()]*")
GAMEPAD_MARKERS = {"OK", "CANCEL", "BUMPER_LEFT", "DIR_UP"}

# Class maps (only needed for the L3 comparison set).
# `Key: "value"` entries, found from the colon (literal-first) with the key read backwards.
RE_MAPVALUE = re.compile(r":\s*[\"'`]([_A-Za-z0-9-]{5,40})[\"'`]\s*([,}])")
RE_MAPKEY = re.compile(r"(?:([A-Za-z_$][\w$]*)|\"([^\"\n]{1,80})\")\s*$")
RE_CSS_TOKEN = re.compile(r"/\*.*?\*/|\"(?:[^\"\\\n]|\\.)*\"|'(?:[^'\\\n]|\\.)*'|\\.|[{};]", re.S)
RE_CSS_CLASS = re.compile(r"\.(-?[_a-zA-Z][_a-zA-Z0-9-]*)")
HASHED_WEBPACK = re.compile(r"^_?[A-Za-z0-9_-]{19,24}$")
HASHED_VITE = re.compile(r"^_?[A-Za-z0-9_-]{11}-$")
HYBRID = re.compile(r"___[A-Za-z0-9_-]{5}$")


def is_hashed_class(c: str) -> bool:
    """Heuristic from the seam study: does this CSS class name look bundler-generated?"""
    if HASHED_VITE.match(c) or HYBRID.search(c):
        return True
    return bool(HASHED_WEBPACK.match(c) and (re.search(r"\d", c) or c[0] in "-_")
                and re.search(r"[A-Z]", c) and re.search(r"[a-z]", c))


@dataclass
class BuildFacts:
    steamclient: set[str] = field(default_factory=set)       # "Ns.Member" referenced anywhere
    namespaces: set[str] = field(default_factory=set)
    arity: dict[str, set[int]] = field(default_factory=dict)  # fixed-arity call sites
    spread: set[str] = field(default_factory=set)            # members called with a spread argument
    call_sites: dict[str, int] = field(default_factory=dict)
    globals: set[str] = field(default_factory=set)
    vgp: set[str] = field(default_factory=set)
    gamepad_defs: list[dict[str, int]] = field(default_factory=list)
    bundler: str = "unknown"
    js_files: int = 0
    js_bytes: int = 0
    classmaps: list[frozenset[str]] | None = None             # key sets, when L3 facts were requested

    # ----------------------------------------------------------- derived
    def gamepad_button(self) -> dict[str, int]:
        """The GamepadButton enum. Several identical or prefix-compatible definitions are
        merged; contradicting ones raise ValueError (fail closed)."""
        merged: dict[str, int] = {}
        for d in self.gamepad_defs:
            for k, v in d.items():
                if k in merged and merged[k] != v:
                    raise ValueError(f"conflicting GamepadButton definitions: {k}={merged[k]} vs {k}={v}")
                merged[k] = v
        return dict(sorted(merged.items(), key=lambda kv: (kv[1], kv[0])))

    # ----------------------------------------------------------- (de)serialisation for caches
    def to_json(self) -> dict:
        return {
            "facts_version": FACTS_VERSION,
            "steamclient": sorted(self.steamclient), "namespaces": sorted(self.namespaces),
            "arity": {k: sorted(v) for k, v in sorted(self.arity.items())},
            "spread": sorted(self.spread), "call_sites": dict(sorted(self.call_sites.items())),
            "globals": sorted(self.globals), "vgp": sorted(self.vgp), "gamepad_defs": self.gamepad_defs,
            "bundler": self.bundler, "js_files": self.js_files, "js_bytes": self.js_bytes,
            "classmaps": None if self.classmaps is None else sorted("|".join(sorted(m)) for m in self.classmaps),
        }

    @classmethod
    def from_json(cls, d: dict) -> "BuildFacts":
        if d.get("facts_version") != FACTS_VERSION:
            raise ValueError("stale facts cache entry")
        return cls(
            steamclient=set(d["steamclient"]), namespaces=set(d["namespaces"]),
            arity={k: set(v) for k, v in d["arity"].items()}, spread=set(d["spread"]),
            call_sites=dict(d["call_sites"]), globals=set(d["globals"]), vgp=set(d["vgp"]),
            gamepad_defs=[dict(x) for x in d["gamepad_defs"]], bundler=d["bundler"],
            js_files=d["js_files"], js_bytes=d["js_bytes"],
            classmaps=None if d["classmaps"] is None else [frozenset(k.split("|")) for k in d["classmaps"]],
        )


def is_ui_js(rel: str) -> bool:
    """Which files under steamui/ count as Valve's UI code."""
    if not (rel.endswith(".js") or rel.endswith(".mjs")):
        return False
    if rel.startswith("localization/") or "/localization/" in rel:
        return False
    return rel.rsplit("/", 1)[-1] != "licenses.js"


def is_ui_css(rel: str) -> bool:
    return rel.endswith(".css")


def scan_steamclient(js: str, facts: BuildFacts) -> None:
    for m in RE_SC_NS.finditer(js):
        if _bounded(js, m.start()):
            facts.namespaces.add(m.group(1))
    for m in RE_SC.finditer(js):
        if not _bounded(js, m.start()):
            continue
        key = f"{m.group(1)}.{m.group(2)}"
        facts.steamclient.add(key)
        call = RE_CALL_OPEN.match(js, m.end())
        if not call:
            continue
        if in_literal(js, m.start()):
            # e.g. a log message "SteamClient.Apps.ContinueGameAction( " + id + ...: the name
            # counts as referenced, but this is not a call site.
            continue
        n, spread = count_call_args(js, call.end() - 1)
        facts.call_sites[key] = facts.call_sites.get(key, 0) + 1
        if spread:
            facts.spread.add(key)
        elif n is not None:
            facts.arity.setdefault(key, set()).add(n)


def scan_globals(js: str, facts: BuildFacts) -> None:
    for rx, check in RE_GLOBALS:
        for m in rx.finditer(js):
            if not check or _bounded(js, m.start(), "."):
                facts.globals.add(m.group(1))


def scan_vgp(js: str, facts: BuildFacts) -> None:
    facts.vgp.update(m.group(0) for m in RE_VGP.finditer(js) if _bounded(js, m.start()))


def _enum_windows(js: str, marker: str = "BUMPER_LEFT", before: int = 4000, after: int = 8000):
    """Text windows around each marker occurrence (merged), so the slow enum regex only runs
    where a GamepadButton definition can be."""
    spans: list[list[int]] = []
    i = js.find(marker)
    while i >= 0:
        lo, hi = max(0, i - before), min(len(js), i + after)
        if spans and lo <= spans[-1][1]:
            spans[-1][1] = max(spans[-1][1], hi)
        else:
            spans.append([lo, hi])
        i = js.find(marker, i + 1)
    return spans


def gamepad_enum_defs(js: str) -> list[dict[str, int]]:
    """Find compiled TS enums that look like GamepadButton (consecutive members of one
    enum variable that include OK, CANCEL, BUMPER_LEFT and DIR_UP)."""
    out: list[dict[str, int]] = []
    for lo, hi in _enum_windows(js):
        groups: list[dict] = []
        cur: dict | None = None
        for m in RE_ENUM.finditer(js, lo, hi):
            var, name, val = m.group(1), m.group(2), int(m.group(3))
            # Members of one enum are separated only by `,`/`;`/parens/whitespace; anything
            # else (`return e})({}), ge = function(e){...`) starts a new enum, even when the
            # next one reuses the same parameter name.
            if cur and cur["var"] == var and m.start() - cur["end"] < 200 and \
                    RE_ENUM_GAP.fullmatch(js, cur["end"], m.start()):
                cur["items"].append((name, val))
                cur["end"] = m.end()
            else:
                if cur:
                    groups.append(cur)
                cur = {"var": var, "items": [(name, val)], "end": m.end()}
        if cur:
            groups.append(cur)
        for g in groups:
            if GAMEPAD_MARKERS <= {n for n, _ in g["items"]}:
                d = dict(g["items"])
                if d not in out:
                    out.append(d)
    return out


def css_classes(text: str) -> set[str]:
    """Class names used in selectors of a stylesheet (comments, strings and escapes skipped)."""
    out: set[str] = set()
    prelude: list[str] = []
    pos = 0
    for m in RE_CSS_TOKEN.finditer(text):
        tok = m.group(0)
        prelude.append(text[pos:m.start()])
        pos = m.end()
        if tok == "{":
            sel = "".join(prelude)
            if "url(" in sel:
                sel = re.sub(r"url\([^)]*\)", "", sel)
            if not sel.lstrip().startswith("@"):
                out.update(RE_CSS_CLASS.findall(sel))
            prelude = []
        elif tok in ("}", ";"):
            prelude = []
        elif tok[0] in "\"'" or tok.startswith("/*") or tok[0] == "\\":
            prelude.append(" ")  # strings, comments and escapes never contribute class names
    return out


def class_maps(js: str, hashed: set[str]) -> set[frozenset[str]]:
    """Runs of >= 2 consecutive `Key: "<hashed class>"` entries in object literals."""
    maps: list[list[str]] = []
    run: list[str] = []
    last_end = -1
    for m in RE_MAPVALUE.finditer(js):
        k = RE_MAPKEY.search(js, max(0, m.start() - 100), m.start())
        if not k:
            continue                      # not a `key: "value"` entry
        key = k.group(1) or k.group(2)
        start = k.start()
        val = m.group(1)
        if val not in hashed:
            if len(run) >= 2:
                maps.append(run)
            run, last_end = [], -1
            continue
        if last_end >= 0:
            gap = js[last_end:start]
            if len(gap) > 40 or gap.strip(" \n\t\r,") != "":
                if len(run) >= 2:
                    maps.append(run)
                run = []
        run.append(key)
        last_end = m.end() - 1 if m.group(2) == "," else m.end()
        if m.group(2) == "}":
            if len(run) >= 2:
                maps.append(run)
            run, last_end = [], -1
    if len(run) >= 2:
        maps.append(run)
    return {frozenset(r) for r in maps}


VITE_MARKERS = ("__vite__mapDeps", "__vitePreload")


def detect_bundler(names: Iterable[str], webpack: bool, vite: bool) -> str:
    """"webpack" (webpackChunksteamui runtime), "vite" (Vite/rolldown preload helpers or a
    rolldown runtime file), else "unknown"."""
    if webpack:
        return "webpack"
    if vite or any(n.rsplit("/", 1)[-1].startswith("rolldown-runtime") for n in names):
        return "vite"
    return "unknown"


def extract_facts(files: Iterable[tuple[str, bytes]], *, l3: bool = False) -> BuildFacts:
    """Facts for one build from (path relative to steamui/, content) pairs."""
    facts = BuildFacts()
    js_texts: list[str] = []
    names: list[str] = []
    css: set[str] = set()
    webpack = vite = False
    for rel, data in files:
        names.append(rel)
        if is_ui_js(rel):
            js = data.decode("utf-8", "replace")
            facts.js_files += 1
            facts.js_bytes += len(data)
            scan_steamclient(js, facts)
            scan_globals(js, facts)
            scan_vgp(js, facts)
            for d in gamepad_enum_defs(js):
                if d not in facts.gamepad_defs:
                    facts.gamepad_defs.append(d)
            if not webpack and "webpackChunksteamui" in js:
                webpack = True
            if not vite and any(mk in js for mk in VITE_MARKERS):
                vite = True
            if l3:
                js_texts.append(js)
        elif l3 and is_ui_css(rel):
            css |= css_classes(data.decode("utf-8", "replace"))
    facts.bundler = detect_bundler(names, webpack, vite)
    if l3:
        hashed = {c for c in css if is_hashed_class(c)}
        keysets: set[frozenset[str]] = set()
        for js in js_texts:
            keysets |= class_maps(js, hashed)
        facts.classmaps = sorted(keysets, key=lambda s: sorted(s))
    return facts
