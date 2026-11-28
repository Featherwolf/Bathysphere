# SPDX-License-Identifier: GPL-2.0-or-later
"""Shim lint: every Steam touchpoint in shim source must sit on the layer it belongs to.

Rules (SPEC §7):

L2-allowed (in `packages/shim`)
  * `SteamClient.<Namespace>.<Method>` for methods in the L2 contract, called through the
    adapter's `call(key, ...args)`: capability keys ("Apps.RunGame") are checked against the
    contract everywhere; touching `SteamClient` itself (static, dynamic, a namespace object,
    an alias) is allowed only in files marked `// @layer L2-adapter`, whose keys must be tied
    to the contract.
  * the 13 core window stores (members are probed at runtime), including
    `LocalizationManager` for localization keys;
  * `vgp_*` gamepad events and `GamepadButton` values from the contract, listen only.

L3-only (allowed only in files marked `// @layer L3`, which belong in `packages/shim-l3`)
  hashed class names, class maps, webpack/Vite module lookup, React internals (fiber
  fields, `_owner`, props/render patching) and Steam's focus-tree internals, `toString()`
  code matching, DOM queries on Steam's markup, dispatching vgp events, Steam globals
  outside the 13 core stores (as `window.X`, `window["X"]` or bare `XStore`/`g_X`),
  SteamClient members outside the contract, and computed or enumerating access to the
  global object (`window[k]`, `Reflect.get(window, k)`, `Object.keys(window)`), whose
  target the lint cannot see. In `@layer L2-adapter` files computed global access is
  allowed (it is the adapter's job) but ties the adapter to the contract like any dynamic
  SteamClient access.

On the lists (with `--host-internal` and `--plugin-callable`, SPEC §7.2)
  in L2 files, every contract key the shim names and every core store it reads must be on
  the host-internal list (packages/shim/src/host-internal.json) or the plugin-callable list
  (crates/bathys-steam/plugin-callable.json): a contract method or store on neither list is
  something the shim touches that no list accounts for. The generated contract module
  (byte-equal to `emit-ts` output) is data, not use, and is exempt.

Forbidden everywhere
  dynamic code (`eval` in any form, `Function(...)`, `.constructor(...)`, string timers,
  script elements, workers, `document.write`, `javascript:` URLs), escaped identifiers
  (`Steam\\u0043lient`), and putting the hostd token on `window`/storage (SPEC §7: the
  token stays in a closure).

How it reads code: comments are blanked first; identifier rules run on a copy whose string,
template-text and regex contents are blanked too (so `"SteamClient missing"` is not an
access), while key and lookup rules also look at the decoded value of every string literal
(so `"Steam\\x43lient"` and `"__re\\x61ctFiber"` are seen for what they are). It is a lexical
lint, not a type checker: aliasing through values it cannot follow (a function's return
value, an object property) is out of reach and left to code review. Simple aliases of the
global object (`const w = window as any`) are followed.
"""
from __future__ import annotations

import bisect
import json
import os
import re
from collections import Counter
from dataclasses import asdict, dataclass

from .facts import is_hashed_class
from .jsscan import Literal, blank_comments, literals, mask_literals

LAYERS = ("L2", "L2-adapter", "L3")
SOURCE_EXT = (".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs")
SKIP_DIRS = {"node_modules", "dist", "build", "coverage", ".git", "out"}
TEST_DIRS = {"test", "tests", "__tests__", "__mocks__"}
RE_TEST_FILE = re.compile(r"\.(test|spec)\.[cm]?[jt]sx?$")
RE_DTS = re.compile(r"\.d\.[cm]?ts$")
RE_LAYER = re.compile(r"@layer\s+([A-Za-z0-9-]+)")


@dataclass
class Finding:
    file: str
    line: int
    col: int
    rule: str
    kind: str      # "L2" | "L3" | "forbidden" | "unknown" | "dynamic" | "layer"
    verdict: str   # "ok-L2" | "ok-L3" | "error"
    what: str
    why: str


L3_HINT = " (L3 only: move it to a // @layer L3 file in packages/shim-l3)"

# (rule id, kind, regex, message). kind "L3" = L3-only, "forbidden" = everywhere.
# These run over the comment-blanked source with strings kept (so string-based lookups such as
# `k.startsWith("__react")` are seen) and over the decoded value of escaped string literals.
PATTERN_RULES: list[tuple[str, str, re.Pattern, str]] = [
    ("dynamic-code", "forbidden", re.compile(
        r"\b(?:setTimeout|setInterval|setImmediate|execScript)\s*\(\s*[\"'`]"
        r"|\bcreateElement(?:NS)?\s*\(\s*(?:[^,()]*,\s*)?[\"'`]\s*script\s*[\"'`]"
        r"|\bdocument\s*\.\s*write(?:ln)?\s*\(|\bnew\s+(?:Shared)?Worker\s*\(|\bimportScripts\s*\("
        r"|\bserviceWorker\s*\.\s*register\s*\(|\bsetAttribute(?:NS)?\s*\(\s*(?:[^,()]*,\s*)?[\"'`]on[a-z]"
        r"|\bimport\s*\(\s*[\"'`]\s*(?:data|blob|javascript):", re.I),
     "dynamic code is never allowed in Steam's context"),
    ("module-lookup", "L3", re.compile(
        r"webpackChunk\w*|__webpack\w*|webpackJsonp\w*|__vite__\w*|__vitePreload\w*|\[\[Scopes\]\]"
        r"|\bfind(?:Module|ModuleChild|ModuleExport|ModuleByExport|ModuleDetailsByExport|SP)\w*\s*\("
        r"|\b(?:findModuleScope|moduleScopes|createVarMapping)\b|steamloopback\.host/[^\"'`\s]*\.js"
        r"|(?<![\w$.])import\s*\("), "webpack/Vite module lookup"),
    ("class-map", "L3", re.compile(
        r"\b[A-Za-z_$][\w$]*Classes\b|\bfindClass\w*\s*\(|\b(?:classMap|classModuleMap|unminifyClass)\b"),
     "class map / class-name lookup"),
    ("react-internals", "L3", re.compile(
        r"__react\w*|_reactRootContainer|_reactInternal\w*"
        r"|\._owner\b|\b(?:memoizedProps|memoizedState|pendingProps|stateNode)\b"
        r"|\.return\b(?=\s*(?:[;,)\]]|\?\?|\?\.|\.))|\bfind(?:InReactTree|InTree)\s*\("
        r"|__SECRET_INTERNALS\w*|__CLIENT_INTERNALS\w*|\bSP_(?:REACT|REACTDOM|JSX)\b"),
     "React internals"),
    ("props-patching", "L3", re.compile(
        r"\b(?:afterPatch|beforePatch|replacePatch|injectFCTrampoline|wrapReactType|wrapReactClass)\s*\("
        r"|\brouterHook\s*\.\s*\w+|\baddGlobalComponent\b|\.prototype\s*\.\s*[\w$]+\s*=(?![=>])"),
     "props/render patching"),
    ("focus-tree-internals", "L3", re.compile(
        r"\bm_(?:rgChildren|Parent|element|bMounted|ActiveChild|FocusRing|node|Tree)\b|\bAddChild\s*\("),
     "Steam focus-tree (FocusNavNode) internals"),
    ("tostring-matching", "L3", re.compile(
        r"\.toString\s*\(\s*\)\s*\.\s*(?:includes|match|matchAll|indexOf|lastIndexOf|search|startsWith|endsWith"
        r"|replace|split)\s*\(|Function\s*\.\s*prototype\s*\.\s*toString"
        r"|\.test\s*\(\s*[\w$.\[\]]+\.toString\s*\(\s*\)\s*\)"), "toString() code matching"),
    ("dom-query", "L3", re.compile(
        r"\b(?:querySelector|querySelectorAll|getElementsByClassName|getElementsByTagName|getElementsByTagNameNS"
        r"|getElementsByName|getElementById|createTreeWalker|createNodeIterator|elementFromPoint|elementsFromPoint"
        r"|MutationObserver)\b|\.\s*closest\b|\bclosest\s*\(|\bdocument\s*\.\s*(?:evaluate|all)\b"),
     "DOM query on Steam's markup"),
    ("vgp-dispatch", "L3", re.compile(
        r"new\s+(?:Custom)?Event\s*\(\s*[\"'`]vgp_|dispatchEvent\s*\([^)\n]*vgp_"),
     "vgp events are listen-only in L2"),
]

# Run over the masked source (identifiers only): forbidden dynamic-code forms.
RE_EVAL = re.compile(r"(?<![\w$])eval(?![\w$])")
RE_FUNCTION = re.compile(r"\bnew\s+Function\b|(?<![\w$.])Function\s*\(")
RE_CONSTRUCTOR = re.compile(r"\.\s*constructor\b(?!\s*(?:===?|!==?|\.\s*name\b))")
RE_ID_ESCAPE = re.compile(r"\\u")

RE_SC_IDENT = re.compile(r"(?<![\w$])SteamClient(?![\w$])")
RE_SC_STATIC = re.compile(r"(?<![\w$])SteamClient\s*\??\.\s*([A-Za-z_$][\w$]*)\s*\??\.\s*([A-Za-z_$][\w$]*)")
RE_SC_NS = re.compile(r"\s*\??\.\s*([A-Za-z_$][\w$]*)")
RE_COMPUTED_OPEN = re.compile(r"\s*(?:\?\.\s*)?\[")
RE_MEMBER_BEFORE = re.compile(r"(?:\?\.|\.)\s*$")
RE_STEAM_GLOBAL = re.compile(r"^(?:g_[A-Za-z]\w*|[A-Za-z]\w*(?:Store|Manager|Cache|Controller|NavTree)|SP_\w+)$")
RE_BARE_GLOBAL = re.compile(r"(?<![\w$.])(g_[A-Za-z][\w$]*|[A-Z][\w$]*(?:Store|Manager|Cache|Controller|NavTree))(?![\w$])")
# Web-platform globals whose names look like Steam's.
WEB_GLOBALS = {"AbortController", "ReadableStreamDefaultController", "ReadableByteStreamController",
               "TransformStreamDefaultController", "WritableStreamDefaultController", "IDBObjectStore",
               "CookieStore", "PushManager", "StorageManager", "LockManager", "BackgroundFetchManager",
               "NavigationPreloadManager", "PaymentManager", "MediaController"}
RE_VGP = re.compile(r"(?<![\w$])vgp_[a-z][a-z0-9_]*")
RE_GP = re.compile(r"(?<![\w$])GamepadButton\s*\??\.\s*([A-Za-z_$][\w$]*)")
RE_CONTRACT_IMPORT = re.compile(r"""(?:from|import)\s*\(?\s*["'][^"']*contract\.generated(?:\.[jt]s)?["']""")

# `SteamClient` (or a Steam global) as a type, not a value: `x: SteamClient`, `<SteamClient>`,
# `as SteamClient`, `typeof SteamClient`. (Only unambiguous type positions: `cond ? a : SteamClient`,
# `{ c: SteamClient }` and `a || SteamClient` are values and stay flagged.)
RE_TYPE_BEFORE = re.compile(r"(?:\b(?:let|const|var)\s+[\w$]+\s*:|\(\s*[\w$]+\??\s*:|<|\bas|\bextends"
                            r"|\bimplements|\btype\s+[\w$]+\s*=|(?<!\|)\||\btypeof|\bkeyof|\bdeclare\s+(?:const|let|var)"
                            r")\s*$")
RE_RETURN_TYPE_BEFORE = re.compile(r"\)\s*:\s*$")

GLOBAL_OBJECTS = ("window", "globalThis", "self", "top", "parent", "frames")
_TYPE = r"[\w$.]+(?:<(?:[^<>;()\n]|<[^<>;()\n]*>)*>)?(?:\[\])*"
RE_AFTER_GLOBAL = re.compile(r"(?:\s+as\s+" + _TYPE + r")*\s*((?:\)\s*)*)(\?\.\s*\[|\[|\??\.\s*([A-Za-z_$][\w$]*))")
RE_ALIAS = re.compile(r"\b(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=;\n]*)?=\s*(?:\(\s*)*(?:<[^<>;()\n]*>\s*)?"
                      r"(" + "|".join(GLOBAL_OBJECTS) + r")(?![\w$])(?:\s+as\s+" + _TYPE + r")*\s*(?:\)\s*)*(?=[;,\n}]|$)")
RE_DESTRUCTURE = re.compile(r"\b(?:const|let|var)\s*\{([^{}]*)\}\s*(?::[^=;\n]*)?=\s*([^;\n]*)")
RE_DECLARED = re.compile(r"(?<![\w$])(?<!declare )(?:const|let|var|class|enum|interface|type|namespace|function\s*\*?)"
                         r"\s+([A-Za-z_$][\w$]*)")
RE_IMPORT_STMT = re.compile(
    r"\bimport\s+(?:type\s+)?(?:([\w$]+)\s*,?\s*)?(?:\*\s*as\s+([\w$]+)|\{([^}]*)\})?\s*from\s*[\"'][^\"'\n]*[\"']"
    r"|\bexport\s+(?:type\s+)?(?:\*(?:\s*as\s+[\w$]+)?|\{[^}]*\})(?:\s*from\s*[\"'][^\"'\n]*[\"'])?")
RE_TYPE_BLOCK = re.compile(r"\b(?:interface\s+[\w$]+[^{;]*|declare\s+(?:global|module\s+[\"'][^\"'\n]*[\"']|module\s+[\w$.]+"
                           r"|namespace\s+[\w$.]+))\s*\{")
RE_TYPE_ALIAS = re.compile(r"\btype\s+[\w$]+\s*(?:<[^=;\n]*>)?\s*=")
RE_GLOBAL_API = re.compile(r"\b(Reflect|Object)\s*\.\s*(get|has|set|getOwnPropertyDescriptors?|defineProperty|defineProperties"
                           r"|deleteProperty|ownKeys|keys|values|entries|getOwnPropertyNames|assign)\s*\(")
RE_FOR_IN = re.compile(r"\bfor\s*\(\s*(?:const|let|var)?\s*[\w$]+\s+in\s+(?:\(\s*)*([\w$]+)")
RE_STORAGE_WRITE = re.compile(r"\b(?:localStorage|sessionStorage)\s*(?:\.\s*setItem\s*\(|(?:\.\s*[\w$]+|\[)"
                              r"|\bdocument\s*\.\s*cookie\s*=(?![=>]))")
RE_TOKEN = re.compile(r"token", re.I)
# Values that end up as code: javascript: URLs, data:/blob: script URLs, JavaScript MIME types.
RE_JS_URL_OR_MIME = re.compile(r"\s*(?:javascript:|data:\s*(?:text|application)/(?:x-)?(?:java|ecma)script"
                               r"|(?:text|application)/(?:x-)?(?:java|ecma)script\s*(?:;|$))", re.I)
# Calls that hand their arguments to other code in Steam's windows: the token must not be among them.
RE_TOKEN_SINK_CALL = re.compile(r"\.\s*(?:postMessage|dispatchEvent|setAttribute(?:NS)?)\s*\(")


class Allowlist:
    def __init__(self, contract: dict):
        self.methods = set(contract["methods"])
        self.stores = set(contract["stores"])
        self.vgp = set(contract["vgp_events"])
        self.gamepad = set(contract["gamepad_button"])
        self.namespaces = set(contract.get("namespaces") or []) | {k.split(".")[0] for k in self.methods}
        self.store_re = re.compile(r"(?<![\w$])(" + "|".join(sorted(map(re.escape, self.stores), key=len, reverse=True))
                                   + r")(?![\w$])") if self.stores else None


LIST_SCHEMAS = {"host-internal": "bathysphere.shim-host-internal/1", "plugin-callable": "bathysphere.plugin-callable/1"}


class ListError(ValueError):
    pass


class Lists:
    """The methods and stores the shim may touch (SPEC §7.2): the union of the host-internal
    list and the plugin-callable list."""

    def __init__(self, docs: dict[str, dict]):
        self.methods: dict[str, str] = {}
        self.stores: dict[str, str] = {}
        for which, doc in docs.items():
            where = f"the {which} list"
            if not isinstance(doc, dict) or doc.get("schema") != LIST_SCHEMAS[which]:
                raise ListError(f"{where}: schema must be {LIST_SCHEMAS[which]!r}")
            methods, stores = doc.get("methods"), doc.get("stores")
            if not isinstance(methods, dict) or not isinstance(stores, dict):
                raise ListError(f"{where}: methods and stores must be objects")
            for k in methods:
                if not re.fullmatch(r"[A-Za-z_$][\w$]*\.[A-Za-z_$][\w$]*", k, re.ASCII):
                    raise ListError(f"{where}: {k!r} is not a Namespace.Method key")
                self.methods.setdefault(k, which)
            for k, members in stores.items():
                if not re.fullmatch(r"[A-Za-z_$][\w$]*", k, re.ASCII) or not isinstance(members, dict):
                    raise ListError(f"{where}: store {k!r} must be a name with an object of members")
                self.stores.setdefault(k, which)

    @classmethod
    def load(cls, host_internal: str, plugin_callable: str) -> "Lists":
        docs = {}
        for which, path in (("host-internal", host_internal), ("plugin-callable", plugin_callable)):
            try:
                with open(path, encoding="utf-8") as f:
                    docs[which] = json.load(f)
            except (OSError, ValueError) as e:
                raise ListError(f"{path}: {e}") from None
        return cls(docs)


LIST_HINT = ("on neither the host-internal nor the plugin-callable list (SPEC §7.2): add it, with "
             "its use, to packages/shim/src/host-internal.json, or stop using it")


def _hashed_in_source(tok: str) -> bool:
    """A bundler-hashed class name in shim source. Stricter than the CSS heuristic: generated
    names start with `_`/`-` (a CSS class cannot start with a digit) or carry a `___hash`
    suffix, so identifiers like `SetStreamingP2PScope` are not mistaken for one."""
    return is_hashed_class(tok) and (tok[0] in "_-" or "___" in tok)


def file_layer(src: str, default: str) -> tuple[str, list[tuple[int, str]]]:
    """The layer marker from the file's leading comments (before any code).
    Returns (layer, problems as (line, message))."""
    problems = []
    header_layer = None
    i, n = 0, len(src)
    while i < n:
        while i < n and src[i] in " \t\r\n﻿":
            i += 1
        if src.startswith("#!", i) and i == 0:
            i = src.find("\n", i) + 1 or n
            continue
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
        elif src.startswith("/*", i):
            j = src.find("*/", i + 2)
            j = n if j < 0 else j + 2
        else:
            break
        m = RE_LAYER.search(src, i, j)
        if m and header_layer is None:
            header_layer = m.group(1)
            if header_layer not in LAYERS:
                problems.append((src.count("\n", 0, m.start()) + 1,
                                 f"unknown layer {header_layer!r} (use one of {', '.join(LAYERS)})"))
                header_layer = None
        i = j
    header_end = i
    for m in RE_LAYER.finditer(src, header_end):
        line = src.count("\n", 0, m.start()) + 1
        problems.append((line, "@layer marker after code is ignored; put it in the file's leading comment"))
        break
    return (header_layer or default), problems


# ---------------------------------------------------------------------------- source model
class _Source:
    """One file prepared for the rules: comment-blanked code, a masked copy (literal text
    blanked), its literals, type-only spans, the global object's aliases and declared names."""

    def __init__(self, src: str):
        self.code = blank_comments(src)
        self.lits = literals(self.code)
        self.masked = mask_literals(self.code, self.lits)
        self.lit_at = {x.start: x for x in self.lits}
        self._starts = [x.start for x in self.lits]
        self.line_starts = [0] + [m.end() for m in re.finditer(r"\n", self.code)]
        self.type_spans = self._type_spans()
        self.import_spans = [(m.start(), m.end()) for m in RE_IMPORT_STMT.finditer(self.masked)]
        self.globals = set(GLOBAL_OBJECTS) | {m.group(1) for m in RE_ALIAS.finditer(self.masked)}
        self.declared = self._declared()

    def loc(self, pos: int) -> tuple[int, int]:
        ln = bisect.bisect_right(self.line_starts, pos)
        return ln, pos - self.line_starts[ln - 1] + 1

    def literal_in(self, a: int, b: int) -> Literal | None:
        """The literal that makes up exactly code[a:b] (whitespace and parens around it allowed)."""
        text = self.code[a:b]
        lead = len(text) - len(text.lstrip(" \t\r\n("))
        start = a + lead
        lit = self.lit_at.get(start)
        if lit and self.code[lit.end:b].strip(" \t\r\n)") == "":
            return lit
        return None

    def lits_between(self, a: int, b: int) -> list[Literal]:
        return self.lits[bisect.bisect_left(self._starts, a):bisect.bisect_left(self._starts, b)]

    def in_spans(self, pos: int, spans) -> bool:
        return any(a <= pos < b for a, b in spans)

    def _type_spans(self) -> list[tuple[int, int]]:
        out = []
        for m in RE_TYPE_BLOCK.finditer(self.masked):
            close = _match(self.masked, m.end() - 1)
            out.append((m.start(), close))
        for m in RE_TYPE_ALIAS.finditer(self.masked):
            out.append((m.start(), _type_alias_end(self.masked, m.end())))
        return out

    def _declared(self) -> set[str]:
        names = {m.group(1) for m in RE_DECLARED.finditer(self.masked)}
        for m in RE_IMPORT_STMT.finditer(self.masked):
            if m.group(1):
                names.add(m.group(1))
            if m.group(2):
                names.add(m.group(2))
            for part in (m.group(3) or "").split(","):
                part = re.sub(r"^\s*type\s+", "", part).strip()
                if part:
                    names.add(part.split(" as ")[-1].strip())
        for m in RE_DESTRUCTURE.finditer(self.masked):
            if _strip_global(m.group(2), self.globals | {"SteamClient"}):
                continue      # destructuring a global object: the names are globals, not locals
            for part in m.group(1).split(","):
                local = part.split("=")[0].split(":")[-1].strip().lstrip(".")
                if local:
                    names.add(local)
        return names


def _match(s: str, i: int) -> int:
    """s[i] is an opening bracket; index after its match (or len(s)). Literals are masked."""
    depth = 0
    for j in range(i, len(s)):
        c = s[j]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth == 0:
                return j + 1
    return len(s)


def _type_alias_end(s: str, i: int) -> int:
    depth = 0
    j = i
    while j < len(s):
        c = s[j]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth < 0:
                return j
        elif depth == 0 and c == ";":
            return j
        elif depth == 0 and c == "\n":
            before = s[i:j].rstrip()
            after = s[j:].lstrip()
            if before and before[-1] not in "|&=,:(<[{?" and (not after or after[0] not in "|&=?:.,)]}>"):
                return j
        j += 1
    return len(s)


def _strip_global(expr: str, names) -> str | None:
    """If expr is just a global object (optionally parenthesised / cast with `as`), its name."""
    e = expr.strip().rstrip(";,")
    for _ in range(4):
        e = re.sub(r"\s+as\s+" + _TYPE + r"\s*$", "", e.strip())
        e = re.sub(r"^<[^<>;()\n]*>\s*", "", e)
        while e.startswith("(") and e.endswith(")") and _match(e, 0) == len(e):
            e = e[1:-1].strip()
    return e if e in names else None


def _key_position(s: str, start: int, end: int) -> bool:
    """Is the identifier at s[start:end] a property key (`{ X: v }`, `{ X?: T }`), not a value?"""
    if not re.match(r"\s*\??:(?!:)", s[end:end + 4]):
        return False
    before = s[:start].rstrip()
    return not before or before[-1] in "{,;"


def _opens_before(s: str, p: int) -> int:
    """How many `(` directly precede position p (whitespace and one `<T>` cast skipped), so
    `(window as any).X` is a member of window but `f(window).X` is not."""
    def back(k: int) -> int:
        while k >= 0 and s[k] in " \t\r\n":
            k -= 1
        return k
    k = back(p - 1)
    if k >= 0 and s[k] == ">":
        lt = s.rfind("<", max(0, k - 60), k)
        if lt >= 0 and re.fullmatch(r"<[^<>;()\n]*>", s[lt:k + 1]):
            k = back(lt - 1)
    n = 0
    while k >= 0 and s[k] == "(":
        n += 1
        k = back(k - 1)
    return n


def _ternary_colon(s: str, colon: int) -> bool:
    """Is s[colon] (a `:` after `)`) the `:` of a conditional expression `a ? (b) : c`?"""
    depth = 0
    k = colon - 1
    lo = max(0, colon - 2000)
    while k >= lo:
        c = s[k]
        if c in ")]}":
            depth += 1
        elif c in "([{":
            if depth == 0:
                return False
            depth -= 1
        elif depth == 0:
            if c == ";":
                return False
            if c == "?" and s[k + 1:k + 2] not in (".", "?", ":") and s[k - 1:k] != "?":
                return True
        k -= 1
    return False


def _type_position(s: str, pos: int) -> bool:
    line_start = s.rfind("\n", 0, pos) + 1
    lo = max(line_start, pos - 80)
    if RE_TYPE_BEFORE.search(s, lo, pos):
        return True
    m = RE_RETURN_TYPE_BEFORE.search(s, lo, pos)
    if m:
        return not _ternary_colon(s, s.rfind(":", m.start(), pos))
    return False


def _expr_end(s: str, i: int, limit: int = 2000) -> int:
    """End of the expression starting at i (masked code): a depth-0 `;`/`,`, an unmatched
    closing bracket, or a newline at depth 0 once something was read."""
    depth = 0
    j = i
    end = min(len(s), i + limit)
    seen = False
    while j < end:
        c = s[j]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            if depth == 0:
                return j
            depth -= 1
        elif depth == 0 and c in ";,":
            return j
        elif depth == 0 and c == "\n" and seen:
            rest = s[j:].lstrip()
            if not rest or rest[0] not in ".?:+-*/%&|^=<>,([{`'\"":
                return j
        if not c.isspace():
            seen = True
        j += 1
    return end


# ---------------------------------------------------------------------------- the lint
def lint_source(src: str, rel: str, allow: Allowlist, *, default_layer: str = "L2",
                max_layer: str = "L3", lists: Lists | None = None) -> list[Finding]:
    """Lint one file. With `lists`, contract keys and core stores in L2 files must also be on
    the host-internal or plugin-callable list."""
    try:
        out = _lint_source(src, rel, allow, default_layer=default_layer, max_layer=max_layer)
    except RecursionError:
        # Only absurd nesting (thousands of nested template literals) gets here. Fail closed.
        return [Finding(rel, 1, 1, "unparseable", "unknown", "error", rel[-80:],
                        "nested too deeply for the lint to read; it cannot be checked, so it is refused")]
    if lists is None or file_layer(src, default_layer)[0] == "L3":
        return out
    extra = []
    for f in out:
        if f.verdict != "ok-L2":
            continue
        if f.rule in ("steamclient-key", "steamclient"):
            key = f.what.removeprefix("SteamClient.")
            if key not in lists.methods:
                extra.append(Finding(f.file, f.line, f.col, "unlisted-method", "L2", "error", key,
                                     "contract method " + LIST_HINT))
        elif f.rule == "store" and f.what not in lists.stores:
            extra.append(Finding(f.file, f.line, f.col, "unlisted-store", "L2", "error", f.what,
                                 "core store " + LIST_HINT))
    return sorted(out + extra, key=lambda f: (f.line, f.col, f.rule))


def _lint_source(src: str, rel: str, allow: Allowlist, *, default_layer: str = "L2",
                 max_layer: str = "L3") -> list[Finding]:
    layer, problems = file_layer(src, default_layer)
    out: list[Finding] = []
    for line, msg in problems:
        out.append(Finding(rel, line, 1, "layer-marker", "layer", "error", "@layer", msg))
    if layer == "L3" and max_layer != "L3":
        out.append(Finding(rel, 1, 1, "layer-not-allowed", "layer", "error", "@layer L3",
                           "L3 code does not belong in this package (SPEC §7: packages/shim-l3 only)"))
    l3 = layer == "L3"
    adapter = layer == "L2-adapter"
    dts = bool(RE_DTS.search(rel))
    S = _Source(src)
    code, masked = S.code, S.masked
    seen: set[tuple[int, str]] = set()

    def add(pos, rule, kind, verdict, what, why):
        if (pos, rule) in seen:
            return
        seen.add((pos, rule))
        ln, col = S.loc(pos)
        out.append(Finding(rel, ln, col, rule, kind, verdict, what[:80], why))

    def l3_only(pos, rule, what, why):
        add(pos, rule, "L3", "ok-L3" if l3 else "error", what, why + ("" if l3 else L3_HINT))

    def forbidden(pos, rule, what, why="dynamic code is never allowed in Steam's context"):
        add(pos, rule, "forbidden", "error", what, why)

    dynamic_in_adapter: list[int] = []

    def sc_dynamic(pos, what):
        if dts:
            return
        if adapter:
            dynamic_in_adapter.append(pos)
            add(pos, "steamclient-dynamic", "dynamic", "ok-L2", what,
                "dynamic SteamClient access in the adapter (keys checked against the contract)")
        elif l3:
            add(pos, "steamclient-dynamic", "dynamic", "ok-L3", what, "dynamic SteamClient access (L3, quarantined)")
        else:
            add(pos, "steamclient-dynamic", "dynamic", "error", what,
                "SteamClient accessed outside the adapter; use the adapter's call(key, ...args)")

    def sc_static(pos, key):
        known = key in allow.methods
        if l3:
            verdict, kind = ("ok-L2", "L2") if known else ("ok-L3", "L3")
            why = "in the L2 contract" if known else "SteamClient member outside the L2 contract (L3, quarantined)"
        elif adapter:
            verdict, kind = ("ok-L2", "L2") if known else ("error", "unknown")
            why = "in the L2 contract" if known else "not in the L2 contract (add it, with a probe, or move to L3)"
        else:
            verdict = "error"
            kind = "L2" if known else "unknown"
            why = (f"call it through the adapter: call(\"{key}\", ...args)" if known else
                   "not in the L2 contract (add it, with a probe, or move to L3)")
        add(pos, "steamclient", kind, verdict, "SteamClient." + key, why)

    def global_dynamic(pos, what, why):
        # Allowed (silently) in the adapter, where it ties the file to the contract, and in L3.
        if adapter:
            dynamic_in_adapter.append(pos)
        elif not l3:
            add(pos, "global-dynamic", "L3", "error", what, why + L3_HINT)

    def global_name(pos, name, via, member=False):
        """`name` read from the global object (window.X, window["X"], Reflect.get(window, "X")).
        `eval` in any form and the strings "eval"/"Function" have their own rules."""
        if name == "SteamClient":
            sc_dynamic(pos, via)
        elif name == "eval" or (name == "Function" and not member):
            pass
        elif name == "Function":
            forbidden(pos, "dynamic-code", via)
        elif name in allow.stores:
            pass                                        # reported by the store rule (it sees strings too)
        elif RE_STEAM_GLOBAL.match(name):
            l3_only(pos, "steam-global", name, "Steam global outside the 13 core stores")

    def token_write(pos, target_end, what, end=None):
        """A write to the global object or web storage starting at pos (its value runs from
        target_end to the end of the expression, or to `end`): flag it if the token (an
        identifier or key containing `token`) ends up there."""
        end = _expr_end(masked, target_end) if end is None else end
        if RE_TOKEN.search(masked, pos, end) or any(
                x.value and RE_TOKEN.search(x.value) for x in S.lits_between(pos, end)):
            forbidden(pos, "token-exposed", what,
                      "the hostd token must stay in a closure, never on window or in storage (SPEC §7)")

    # ------------------------------------------------ pattern rules (L3-only / forbidden)
    for rule, kind, rx, msg in PATTERN_RULES:
        for m in rx.finditer(code):
            if kind == "forbidden":
                forbidden(m.start(), rule, m.group(0), msg)
            else:
                l3_only(m.start(), rule, m.group(0), msg)
        for lit in S.lits:          # escaped strings: "__re\x61ctFiber", "webpackChunk..."
            if lit.value is not None and "\\" in code[lit.start:lit.end]:
                for m in rx.finditer(lit.value):
                    if kind == "forbidden":
                        forbidden(lit.start, rule, m.group(0), msg)
                    else:
                        l3_only(lit.start, rule, m.group(0), msg)
                    break

    # ------------------------------------------------ dynamic code (identifiers)
    for m in RE_EVAL.finditer(masked):
        before = masked[max(0, m.start() - 2):m.start()].rstrip()
        if re.match(r"\s*\??:", masked[m.end():m.end() + 3]) and (not before or before[-1] in "{,"):
            continue                                    # an object key / type member named eval
        forbidden(m.start(), "dynamic-code", "eval")
    for m in RE_FUNCTION.finditer(masked):
        if not _type_position(masked, m.start()):
            forbidden(m.start(), "dynamic-code", m.group(0))
    for m in RE_CONSTRUCTOR.finditer(masked):
        forbidden(m.start(), "dynamic-code", m.group(0).strip(),
                  "reaching a constructor (e.g. Function through `(() => {}).constructor`) is dynamic code")
    for m in RE_ID_ESCAPE.finditer(masked):
        forbidden(m.start(), "escaped-identifier", masked[m.start():m.start() + 12].strip(),
                  "unicode escapes in identifiers hide what the code touches")

    # ------------------------------------------------ string literal values
    for lit in S.lits:
        v = lit.value
        if v is None:
            continue
        if v == "SteamClient" or re.fullmatch(r"SteamClient(?:\.[A-Za-z_$][\w$]*)+", v):
            sc_dynamic(lit.start, code[lit.start:lit.end])
        elif v in ("eval", "Function", "constructor"):
            forbidden(lit.start, "dynamic-code", code[lit.start:lit.end])
        elif RE_JS_URL_OR_MIME.match(v):
            forbidden(lit.start, "dynamic-code", code[lit.start:lit.end],
                      "script URLs and JavaScript MIME types build code at runtime; dynamic code is never allowed")
        km = re.fullmatch(r"([A-Za-z_$][\w$]*)\.([A-Za-z_$][\w$]*)", v)
        if km and km.group(1) in allow.namespaces:
            key = v
            if key in allow.methods:
                add(lit.start, "steamclient-key", "L2", "ok-L2", key, "contract key")
            else:
                add(lit.start, "steamclient-key", "L3" if l3 else "unknown", "ok-L3" if l3 else "error", key,
                    "capability key outside the L2 contract" + (" (L3, quarantined)" if l3 else ""))
        if lit.kind == "str" or lit.kind == "tpl":
            for tok in re.split(r"[\s.,>+~#:()\[\]=\"']+", v):
                if tok and _hashed_in_source(tok):
                    l3_only(lit.start, "hashed-class", tok, "hashed class name")
                    break
    keys = sum(1 for f in out if f.rule == "steamclient-key")

    # ------------------------------------------------ SteamClient
    for m in RE_SC_IDENT.finditer(masked):
        p = m.start()
        if dts or S.in_spans(p, S.import_spans) or S.in_spans(p, S.type_spans):
            continue
        member_of = RE_MEMBER_BEFORE.search(masked, max(0, p - 4), p)
        st = RE_SC_STATIC.match(masked, p)
        if member_of:
            sc_dynamic(p, ".SteamClient")              # window.SteamClient, w.SteamClient, x?.SteamClient
        if st:
            sc_static(p, f"{st.group(1)}.{st.group(2)}")
            continue
        if member_of:
            continue
        if _key_position(masked, p, m.end()):
            continue                                    # { SteamClient: ... } key / type member (destructuring below)
        if RE_COMPUTED_OPEN.match(masked, m.end()):
            sc_dynamic(p, "SteamClient[")
            continue
        ns = RE_SC_NS.match(masked, m.end())
        if ns:
            if _type_position(masked, p):
                continue
            br = RE_COMPUTED_OPEN.match(masked, ns.end())
            if br:
                close = _match(masked, br.end() - 1)
                lit = S.literal_in(br.end(), close - 1)
                if lit is not None and lit.value is not None and re.fullmatch(r"[A-Za-z_$][\w$]*", lit.value):
                    sc_static(p, f"{ns.group(1)}.{lit.value}")
                else:
                    sc_dynamic(p, f"SteamClient.{ns.group(1)}[")
            else:
                sc_dynamic(p, f"SteamClient.{ns.group(1)}")
            continue
        if _type_position(masked, p):
            continue
        sc_dynamic(p, "SteamClient")

    # ------------------------------------------------ the global object
    gname_re = re.compile(r"(?<![\w$.])(" + "|".join(sorted(map(re.escape, S.globals), key=len, reverse=True))
                          + r")(?![\w$])")
    for m in gname_re.finditer(masked):
        if S.in_spans(m.start(), S.import_spans) or S.in_spans(m.start(), S.type_spans):
            continue
        a = RE_AFTER_GLOBAL.match(masked, m.end())
        if not a or a.group(1).count(")") > _opens_before(masked, m.start()):
            continue
        p = m.start()
        if a.group(3):                                  # window.X
            name = a.group(3)
            after = masked[a.end():a.end() + 3]
            if re.match(r"\s*=(?![=>])", after):
                token_write(p, a.end(), f"{m.group(1)}.{name}")
            if RE_TOKEN.search(name) and re.match(r"\s*=(?![=>])", after):
                forbidden(p, "token-exposed", f"{m.group(1)}.{name}",
                          "the hostd token must stay in a closure, never on window or in storage (SPEC §7)")
            if name != "SteamClient":                   # .SteamClient is reported by the SteamClient rule
                global_name(p, name, f"{m.group(1)}.{name}", member=True)
        else:                                           # window[...]
            close = _match(masked, a.end() - 1)
            lit = S.literal_in(a.end(), close - 1)
            after = masked[close:close + 3]
            if re.match(r"\s*=(?![=>])", after):
                token_write(p, close, f"{m.group(1)}[...]")
            if lit is not None and lit.value is not None:
                if lit.value != "SteamClient":          # "SteamClient" is reported by the string rule
                    global_name(p, lit.value, f"{m.group(1)}[{code[lit.start:lit.end][:40]}]")
            else:
                global_dynamic(p, f"{m.group(1)}[{code[a.end():close - 1].strip()[:40]}]",
                               "computed access to the global object: the lint cannot see which Steam global it reaches")
    for m in RE_GLOBAL_API.finditer(masked):
        open_i = m.end() - 1
        close = _match(masked, open_i)
        first_end = _expr_end(masked, m.end())
        target = _strip_global(masked[m.end():first_end], S.globals)
        if target is None:
            if m.group(2) in ("get", "has", "getOwnPropertyDescriptor") and \
                    _strip_global(masked[m.end():first_end], {"SteamClient"}):
                sc_dynamic(m.start(), m.group(0) + "SteamClient")
            continue
        fn = f"{m.group(1)}.{m.group(2)}({target}"
        if m.group(2) in ("set", "defineProperty", "defineProperties", "assign"):
            token_write(m.start(), first_end, fn + ", ...)", end=close)
        if m.group(2) in ("get", "has", "getOwnPropertyDescriptor", "deleteProperty", "set", "defineProperty"):
            second = first_end + 1 if masked[first_end:first_end + 1] == "," else None
            lit = S.literal_in(second, _expr_end(masked, second)) if second else None
            if lit is not None and lit.value is not None:
                if lit.value != "SteamClient":
                    global_name(m.start(), lit.value, f"{fn}, {code[lit.start:lit.end][:40]})")
                continue
        if m.group(2) in ("assign", "defineProperties"):
            continue
        global_dynamic(m.start(), fn + (")" if masked[first_end:first_end + 1] == ")" else ", ...)"),
                       "reading or enumerating the global object dynamically: the lint cannot see which Steam global it reaches")
    for m in RE_FOR_IN.finditer(masked):
        if m.group(1) in S.globals:
            global_dynamic(m.start(), f"for (... in {m.group(1)})", "enumerating the global object")
    for m in RE_STORAGE_WRITE.finditer(masked):
        if "setItem" in m.group(0):
            close = _match(masked, m.end() - 1)
            if RE_TOKEN.search(masked, m.end(), close) or any(
                    x.value and RE_TOKEN.search(x.value) for x in S.lits_between(m.end(), close)):
                forbidden(m.start(), "token-exposed", m.group(0).strip(),
                          "the hostd token must stay in a closure, never on window or in storage (SPEC §7)")
            continue
        tail = m.end()
        if m.group(0).rstrip().endswith("["):
            tail = _match(masked, m.end() - 1)
        if re.match(r"\s*=(?![=>])", masked[tail:tail + 3]) or "cookie" in m.group(0):
            token_write(m.start(), tail, m.group(0).strip())

    for m in RE_TOKEN_SINK_CALL.finditer(masked):
        close = _match(masked, m.end() - 1)
        if RE_TOKEN.search(masked, m.end(), close) or any(
                x.value and RE_TOKEN.search(x.value) for x in S.lits_between(m.end(), close)):
            forbidden(m.start(), "token-exposed", m.group(0).strip(" .("),
                      "the hostd token must stay in a closure: never post, dispatch or attach it where Steam's "
                      "pages can read it (SPEC §7)")

    # destructuring the global object: const { SteamClient: sc, NotificationStore } = window
    for m in RE_DESTRUCTURE.finditer(masked):
        if not _strip_global(m.group(2), S.globals):
            continue
        base = m.start(1)
        for part in re.finditer(r"[^,]+", m.group(1)):
            text = part.group(0)
            key = text.split(":")[0].split("=")[0].strip().lstrip(".")
            if key:
                global_name(base + part.start() + len(text) - len(text.lstrip()), key,
                            f"{{ {key} }} = {m.group(2).strip()[:30]}")

    # ------------------------------------------------ bare Steam globals (NotificationStore.x, g_FriendsUIApp)
    if not dts:
        for m in RE_BARE_GLOBAL.finditer(masked):
            name = m.group(1)
            p = m.start()
            if name in allow.stores or name in WEB_GLOBALS or name in S.declared:
                continue
            if S.in_spans(p, S.import_spans) or S.in_spans(p, S.type_spans) or _type_position(masked, p):
                continue
            if _key_position(masked, p, m.end()):
                continue                                # object key / type member
            l3_only(p, "steam-global", name, "Steam global outside the 13 core stores")

    if dynamic_in_adapter and not keys and not RE_CONTRACT_IMPORT.search(code):
        add(min(dynamic_in_adapter), "adapter-unchecked", "dynamic", "error", "@layer L2-adapter",
            "the adapter accesses SteamClient dynamically but its keys are not tied to the contract "
            "(import CONTRACT from contract.generated or list the keys)")

    # ------------------------------------------------ stores
    if allow.store_re:
        for m in allow.store_re.finditer(code):
            add(m.start(), "store", "L2", "ok-L2", m.group(1), "core store (probe members at runtime)")

    # ------------------------------------------------ gamepad contract
    for m in RE_VGP.finditer(code):
        ok = m.group(0) in allow.vgp
        add(m.start(), "vgp", "L2" if ok else "unknown", "ok-L2" if ok else ("ok-L3" if l3 else "error"),
            m.group(0), "gamepad contract" if ok else "vgp event not in the contract")
    for m in RE_GP.finditer(masked):
        ok = m.group(1) in allow.gamepad
        add(m.start(), "gamepad-button", "L2" if ok else "unknown", "ok-L2" if ok else ("ok-L3" if l3 else "error"),
            "GamepadButton." + m.group(1), "gamepad contract" if ok else "GamepadButton value not in the contract")
    out.sort(key=lambda f: (f.line, f.col, f.rule))
    return out


def iter_sources(paths: list[str], *, include_tests: bool = False):
    """(absolute path, display path) for every source file under the given files/dirs."""
    for p in paths:
        if os.path.isfile(p):
            yield os.path.abspath(p), p
            continue
        if not os.path.isdir(p):
            raise FileNotFoundError(f"{p}: no such file or directory")
        for d, dirs, files in os.walk(p):
            dirs[:] = sorted(x for x in dirs if x not in SKIP_DIRS and not x.startswith(".")
                             and (include_tests or x not in TEST_DIRS))
            for f in sorted(files):
                if not f.endswith(SOURCE_EXT):
                    continue
                if not include_tests and RE_TEST_FILE.search(f):
                    continue
                full = os.path.join(d, f)
                yield os.path.abspath(full), os.path.normpath(os.path.join(p, os.path.relpath(full, p)))


def lint_paths(paths: list[str], contract: dict, *, default_layer: str = "L2", max_layer: str = "L3",
               include_tests: bool = False, lists: Lists | None = None) -> dict:
    allow = Allowlist(contract)
    generated = None
    if lists is not None:
        from .emit_ts import render
        generated = render(contract)
    findings: list[Finding] = []
    nfiles = 0
    layers: Counter = Counter()
    for full, rel in iter_sources(paths, include_tests=include_tests):
        nfiles += 1
        with open(full, encoding="utf-8", errors="replace") as f:
            src = f.read()
        layers[file_layer(src, default_layer)[0]] += 1
        # the generated contract module lists every contract key: data, not use
        use_lists = lists if src != generated else None
        findings += lint_source(src, rel, allow, default_layer=default_layer, max_layer=max_layer, lists=use_lists)
    c = Counter(f.verdict for f in findings)
    return {
        "schema": "bathysphere.shim-lint/1",
        "paths": paths,
        "contract": {"steam_build": contract.get("steam_build"), "methods": len(contract["methods"])},
        "options": {"default_layer": default_layer, "max_layer": max_layer, "include_tests": include_tests,
                    "lists": lists is not None},
        "files": nfiles,
        "files_by_layer": dict(layers),
        "summary": {"touchpoints": len(findings), "ok-L2": c["ok-L2"], "ok-L3": c["ok-L3"], "errors": c["error"]},
        "findings": [asdict(f) for f in findings],
    }


def to_text(rep: dict, *, verbose: bool = False) -> str:
    s = rep["summary"]
    out = [f"shim lint: {rep['files']} file(s), {s['touchpoints']} Steam touchpoint(s): "
           f"ok-L2 {s['ok-L2']}, ok-L3 {s['ok-L3']}, errors {s['errors']}"]
    for f in rep["findings"]:
        if f["verdict"] == "error" or verbose:
            tag = "error" if f["verdict"] == "error" else f["verdict"]
            out.append(f"{f['file']}:{f['line']}:{f['col']}: {tag} [{f['rule']}] {f['what']}: {f['why']}")
    if s["errors"]:
        why = Counter(f["rule"] for f in rep["findings"] if f["verdict"] == "error")
        out.append("errors by rule: " + ", ".join(f"{k} {n}" for k, n in why.most_common()))
    return "\n".join(out) + "\n"


def to_json(rep: dict) -> str:
    return json.dumps(rep, indent=1) + "\n"
