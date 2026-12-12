# SPDX-License-Identifier: GPL-2.0-or-later
"""L3 anchor packs (`bathysphere.l3-anchors/1`): loading and strict validation.

An anchor pack is data, never code: it lists the L3 points (Quick Access tab, game-page
section, library context menu, themes, ...) and, for each, the lookups into Steam's UI code
it depends on. `packages/shim-l3` resolves the same pack at runtime over the live page and
compat-ci (`anchors_check`) resolves it statically over a build's files. The format is
documented in packages/shim-l3/anchors/README.md and schema.json; this module enforces the
same rules (a test keeps them in step), because compat-ci must not depend on a JSON Schema
library.

Nothing in a pack is ever evaluated: markers are compared with string and identifier
values, never compiled into regular expressions or code.
"""
from __future__ import annotations

import json
import os
import re

SCHEMA = "bathysphere.l3-anchors/1"
ERAS = ("webpack", "vite")
KINDS = ("module", "component", "export", "cssClass", "route", "domAnchor")
STANDARD_POINTS = ("quickAccessTab", "gamePageSection", "libraryContextMenu", "themes")
ANCHORS_DIR = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(
    os.path.abspath(__file__))))), "packages", "shim-l3", "anchors")

# Every pattern is matched with fullmatch and re.ASCII, as the shim's JavaScript port does:
# Python's `$` would also match before a final newline, and its `\w` and `[0-9]`-free classes
# would otherwise accept non-ASCII letters.
_RE_ID = re.compile(r"[a-z][A-Za-z0-9]*(?:\.[a-z][A-Za-z0-9]*)*", re.ASCII)
_RE_PACK_ID = re.compile(r"[a-z0-9][a-z0-9.-]{0,63}", re.ASCII)
_RE_POINT = re.compile(r"[a-z][A-Za-z0-9]{0,63}", re.ASCII)
_RE_IDENT = re.compile(r"[A-Za-z_$][\w$]{0,199}", re.ASCII)
_RE_CLSTAMP = re.compile(r"[0-9]{1,12}", re.ASCII)
_RE_STYLE = re.compile(r"(?:\.\./)?[A-Za-z0-9_.~-]+(?:/[A-Za-z0-9_.~-]+)*\.module\.scss", re.ASCII)
_RE_CLASS = re.compile(r"-?[_A-Za-z][_A-Za-z0-9-]{0,199}", re.ASCII)
_RE_ROUTE = re.compile(r"/[\x21-\x7e]{0,199}", re.ASCII)
_RE_COMMIT = re.compile(r"[0-9a-f]{40}", re.ASCII)


def _ok(rx: re.Pattern, v) -> bool:
    """Is `v` a string the whole of which `rx` matches?"""
    return isinstance(v, str) and rx.fullmatch(v) is not None

TOP_KEYS = {"$schema", "schema", "id", "version", "appliesTo", "description", "verified", "points", "lookups"}
TOP_REQUIRED = {"schema", "id", "version", "appliesTo", "description", "points", "lookups"}
LOOKUP_KEYS = {"id", "description", "kind", "eras", "cardinality", "reach", "find"}
LOOKUP_REQUIRED = {"id", "description", "kind", "eras", "cardinality", "find"}
MARKER_KEYS = {"strings", "contains", "props", "notStrings", "notProps"}
FIND_KEYS = {
    "module": MARKER_KEYS,
    "component": MARKER_KEYS | {"in", "types"},
    "export": {"in", "type", "members", "notMembers", "strings", "props"},
    "cssClass:classMap": {"via", "keys", "notKeys", "key"},
    "cssClass:cssModule": {"via", "file", "name", "value"},
    "cssClass:global": {"via", "name"},
    "route": {"path"},
    "domAnchor": {"component", "prop", "place"},
}
REACH = {"module": None, "component": ("module", "live"), "export": ("module", "live"), "cssClass": None,
         "route": None, "domAnchor": None}
COMPONENT_TYPES = ("function", "class", "expr")


class PackError(ValueError):
    """The pack is not a valid bathysphere.l3-anchors/1 document."""


def _str(v, where: str, *, max_len: int = 200, min_len: int = 1) -> str:
    if not isinstance(v, str) or not (min_len <= len(v) <= max_len):
        raise PackError(f"{where}: must be a string of {min_len}..{max_len} characters")
    if any(0xD800 <= ord(c) <= 0xDFFF for c in v):
        raise PackError(f"{where}: lone surrogate")
    return v


def _str_list(v, where: str, *, rx: re.Pattern | None = None, min_items: int = 0, max_len: int = 200) -> list[str]:
    if not isinstance(v, list) or len(v) < min_items or len(v) > 64:
        raise PackError(f"{where}: must be a list of {min_items}..64 strings")
    out = []
    for i, x in enumerate(v):
        _str(x, f"{where}[{i}]", max_len=max_len)
        if rx and not _ok(rx, x):
            raise PackError(f"{where}[{i}]: {x!r} is not allowed here")
        out.append(x)
    if len(set(out)) != len(out):
        raise PackError(f"{where}: duplicate entries")
    return out


def _keys(obj, allowed: set, required: set, where: str) -> None:
    if not isinstance(obj, dict):
        raise PackError(f"{where}: must be an object")
    extra = set(obj) - allowed
    if extra:
        raise PackError(f"{where}: unknown field(s) {', '.join(sorted(extra))}")
    missing = required - set(obj)
    if missing:
        raise PackError(f"{where}: missing field(s) {', '.join(sorted(missing))}")


def find_shape(lookup: dict) -> str:
    """The FIND_KEYS entry a lookup's `find` must follow."""
    k = lookup.get("kind")
    if k == "cssClass":
        f = lookup.get("find")
        return f"cssClass:{f.get('via') if isinstance(f, dict) else None}"
    return k


def _validate_find(lk: dict, where: str) -> None:
    kind = lk["kind"]
    f = lk["find"]
    shape = find_shape(lk)
    if shape not in FIND_KEYS:
        raise PackError(f"{where}.find.via: must be classMap, cssModule or global")
    _keys(f, FIND_KEYS[shape], set(), f"{where}.find")
    if kind in ("module", "component"):
        pos = 0
        for key in ("strings", "contains", "notStrings", "props", "notProps"):
            if key in f:
                rx = _RE_IDENT if key in ("props", "notProps") else None
                n = len(_str_list(f[key], f"{where}.find.{key}", rx=rx, min_items=1))
                pos += n if key in ("strings", "contains", "props") else 0
        if "in" in f:
            _str(f["in"], f"{where}.find.in", max_len=80)
        if pos == 0:
            raise PackError(f"{where}.find: needs at least one of strings, contains, props")
        if kind == "component" and "types" in f:
            _str_list(f["types"], f"{where}.find.types", min_items=1)
            for t in f["types"]:
                if t not in COMPONENT_TYPES:
                    raise PackError(f"{where}.find.types: {t!r} is not one of {', '.join(COMPONENT_TYPES)}")
    elif kind == "export":
        if f.get("type") not in ("class", "object"):
            raise PackError(f"{where}.find.type: must be class or object")
        _str_list(f.get("members"), f"{where}.find.members", rx=_RE_IDENT, min_items=1)
        for key in ("notMembers", "props"):
            if key in f:
                _str_list(f[key], f"{where}.find.{key}", rx=_RE_IDENT, min_items=1)
        if "strings" in f:
            _str_list(f["strings"], f"{where}.find.strings", min_items=1)
        if "in" in f:
            _str(f["in"], f"{where}.find.in", max_len=80)
    elif kind == "cssClass":
        via = f["via"]
        if via == "classMap":
            keys = _str_list(f.get("keys"), f"{where}.find.keys", min_items=1)
            if "notKeys" in f:
                _str_list(f["notKeys"], f"{where}.find.notKeys", min_items=1)
            if "key" in f and _str(f["key"], f"{where}.find.key") not in keys:
                raise PackError(f"{where}.find.key: must be one of find.keys")
            # only a `classes.<map>` lookup yields a whole map; any other gives one class
            if "key" not in f and not str(lk.get("id")).startswith("classes."):
                raise PackError(f"{where}.find: missing field key")
        elif via == "cssModule":
            for key in ("file", "name", "value"):
                if key not in f:
                    raise PackError(f"{where}.find: missing field {key}")
            if not _ok(_RE_STYLE, _str(f["file"], f"{where}.find.file")) or "/../" in f["file"] or "/./" in f["file"]:
                raise PackError(f"{where}.find.file: must be a .module.scss path relative to the client's project folder")
            if not _ok(_RE_IDENT, _str(f["name"], f"{where}.find.name")) and not _ok(_RE_CLASS, f["name"]):
                raise PackError(f"{where}.find.name: not a class name")
            if not _ok(_RE_CLASS, _str(f["value"], f"{where}.find.value")):
                raise PackError(f"{where}.find.value: not a class name")
            from .xxh import css_module_class
            want = css_module_class(f["file"], f["name"])
            if f["value"] != want:
                raise PackError(f"{where}.find.value: {f['value']!r} is not the class name of {f['name']!r} in "
                                f"{f['file']} (that is {want!r})")
        else:
            if "name" not in f:
                raise PackError(f"{where}.find: missing field name")
            if not _ok(_RE_CLASS, _str(f["name"], f"{where}.find.name")):
                raise PackError(f"{where}.find.name: not a class name")
    elif kind == "route":
        if "path" not in f or not _ok(_RE_ROUTE, _str(f["path"], f"{where}.find.path")):
            raise PackError(f"{where}.find.path: must be a route path starting with /")
    elif kind == "domAnchor":
        for key in ("component", "prop", "place"):
            if key not in f:
                raise PackError(f"{where}.find: missing field {key}")
        if not _ok(_RE_IDENT, _str(f["prop"], f"{where}.find.prop")):
            raise PackError(f"{where}.find.prop: not a property name")
        if f["place"] not in ("before", "after", "prepend", "append"):
            raise PackError(f"{where}.find.place: must be before, after, prepend or append")


def dependencies(lk: dict) -> list[str]:
    f = lk.get("find") or {}
    deps = []
    if lk.get("kind") in ("component", "export") and "in" in f:
        deps.append(f["in"])
    if lk.get("kind") == "domAnchor":
        deps.append(f["component"])
    return deps


def validate(pack, where: str = "pack") -> dict:
    """Validate a parsed pack; return it. Raises PackError with the first problem."""
    _keys(pack, TOP_KEYS, TOP_REQUIRED, where)
    if pack["schema"] != SCHEMA:
        raise PackError(f"{where}.schema: must be {SCHEMA!r}")
    if not _ok(_RE_PACK_ID, pack["id"]):
        raise PackError(f"{where}.id: must match ^{_RE_PACK_ID.pattern}$")
    if not isinstance(pack["version"], int) or isinstance(pack["version"], bool) or not 1 <= pack["version"] <= 2**31:
        raise PackError(f"{where}.version: must be a positive integer")
    _str(pack["description"], f"{where}.description", max_len=2000)
    at = pack["appliesTo"]
    _keys(at, {"bundler", "minClstamp", "maxClstamp"}, {"bundler"}, f"{where}.appliesTo")
    if at["bundler"] not in ERAS:
        raise PackError(f"{where}.appliesTo.bundler: must be one of {', '.join(ERAS)}")
    for k in ("minClstamp", "maxClstamp"):
        if k in at and not _ok(_RE_CLSTAMP, at[k]):
            raise PackError(f"{where}.appliesTo.{k}: must be a CLSTAMP (digits)")
    if "minClstamp" in at and "maxClstamp" in at and int(at["minClstamp"]) > int(at["maxClstamp"]):
        raise PackError(f"{where}.appliesTo: minClstamp is above maxClstamp")
    if "verified" in pack:
        if not isinstance(pack["verified"], list) or len(pack["verified"]) > 64:
            raise PackError(f"{where}.verified: must be a list (at most 64)")
        for i, v in enumerate(pack["verified"]):
            _keys(v, {"clstamp", "commit", "date"}, {"clstamp", "commit", "date"}, f"{where}.verified[{i}]")
            if not _ok(_RE_CLSTAMP, v["clstamp"]):
                raise PackError(f"{where}.verified[{i}].clstamp: must be digits")
            if not _ok(_RE_COMMIT, v["commit"]):
                raise PackError(f"{where}.verified[{i}].commit: must be a full commit id")
            _str(v["date"], f"{where}.verified[{i}].date", max_len=40)
    lookups = pack["lookups"]
    if not isinstance(lookups, list) or not 1 <= len(lookups) <= 512:
        raise PackError(f"{where}.lookups: must be a list of 1..512 lookups")
    ids: dict[str, dict] = {}
    for i, lk in enumerate(lookups):
        w = f"{where}.lookups[{i}]"
        _keys(lk, LOOKUP_KEYS, LOOKUP_REQUIRED, w)
        if not _ok(_RE_ID, lk["id"]) or len(lk["id"]) > 80:
            raise PackError(f"{w}.id: must match ^{_RE_ID.pattern}$")
        w = f"{where}.lookups[{lk['id']}]"
        if lk["id"] in ids:
            raise PackError(f"{w}: duplicate id")
        _str(lk["description"], f"{w}.description", max_len=2000, min_len=10)
        if lk["kind"] not in KINDS:
            raise PackError(f"{w}.kind: must be one of {', '.join(KINDS)}")
        eras = _str_list(lk["eras"], f"{w}.eras", min_items=1)
        for e in eras:
            if e not in ERAS:
                raise PackError(f"{w}.eras: {e!r} is not one of {', '.join(ERAS)}")
        if lk["cardinality"] != "one":
            raise PackError(f"{w}.cardinality: must be \"one\"")
        allowed = REACH[lk["kind"]]
        if "reach" in lk:
            if allowed is None or lk["reach"] not in allowed:
                raise PackError(f"{w}.reach: not allowed for kind {lk['kind']}"
                                + (f" (one of {', '.join(allowed)})" if allowed else ""))
        elif allowed is not None:
            raise PackError(f"{w}.reach: required for kind {lk['kind']} ({', '.join(allowed)})")
        _validate_find(lk, w)
        ids[lk["id"]] = lk
    for lk in lookups:
        for d in dependencies(lk):
            if not isinstance(d, str) or d not in ids:
                raise PackError(f"{where}.lookups[{lk['id']}]: depends on unknown lookup {d!r}")
            want = {"component": ("module",), "export": ("module",), "domAnchor": ("component",)}[lk["kind"]]
            if ids[d]["kind"] not in want:
                raise PackError(f"{where}.lookups[{lk['id']}]: {d!r} must be a {' or '.join(want)} lookup")
    order(lookups)   # raises on a cycle
    points = pack["points"]
    if not isinstance(points, dict) or not points:
        raise PackError(f"{where}.points: must be a non-empty object")
    for p in STANDARD_POINTS:
        if p not in points:
            raise PackError(f"{where}.points: missing standard point {p}")
    used = set()
    for name, pt in points.items():
        if not _ok(_RE_POINT, name):
            raise PackError(f"{where}.points: bad point name {name!r}")
        _keys(pt, {"description", "lookups"}, {"description", "lookups"}, f"{where}.points.{name}")
        _str(pt["description"], f"{where}.points.{name}.description", max_len=2000)
        for x in _str_list(pt["lookups"], f"{where}.points.{name}.lookups", min_items=1, max_len=80):
            if x not in ids:
                raise PackError(f"{where}.points.{name}: unknown lookup {x!r}")
            used.add(x)
            # a point needs every lookup its lookups depend on
            for d in closure(x, ids):
                if d not in pt["lookups"]:
                    raise PackError(f"{where}.points.{name}: needs {d!r} (a dependency of {x!r}) in its lookups")
    unused = set(ids) - used
    if unused:
        raise PackError(f"{where}: lookups not used by any point: {', '.join(sorted(unused))}")
    return pack


def closure(lid: str, ids: dict[str, dict]) -> list[str]:
    out, todo = [], list(dependencies(ids[lid]))
    while todo:
        d = todo.pop()
        if d not in out:
            out.append(d)
            todo.extend(dependencies(ids[d]))
    return out


def order(lookups: list[dict]) -> list[dict]:
    """Lookups in dependency order (dependencies first). Raises PackError on a cycle."""
    ids = {lk["id"]: lk for lk in lookups}
    done: list[dict] = []
    state: dict[str, int] = {}

    def visit(lid: str, path: list[str]) -> None:
        st = state.get(lid)
        if st == 2:
            return
        if st == 1:
            raise PackError(f"dependency cycle: {' -> '.join(path + [lid])}")
        state[lid] = 1
        for d in dependencies(ids[lid]):
            if d in ids:
                visit(d, path + [lid])
        state[lid] = 2
        done.append(ids[lid])

    for lk in lookups:
        visit(lk["id"], [])
    return done


def load(path: str) -> dict:
    """Read and validate a pack file. Files over 4 MiB are refused."""
    try:
        size = os.path.getsize(path)
    except OSError as e:
        raise PackError(f"{path}: {e.strerror}") from None
    if size > 4 * 1024 * 1024:
        raise PackError(f"{path}: larger than 4 MiB")
    with open(path, "rb") as f:
        raw = f.read()
    try:
        data = json.loads(raw.decode("utf-8"))
    except UnicodeDecodeError:
        raise PackError(f"{path}: not UTF-8") from None
    except ValueError as e:
        raise PackError(f"{path}: not JSON ({e})") from None
    return validate(data, where=os.path.basename(path))


def markers(pack: dict) -> tuple[set[str], set[str], set[str]]:
    """(string values, `contains` substrings, identifier names) the pack's lookups look for."""
    values, contains, idents = set(), set(), set()
    for lk in pack["lookups"]:
        f = lk["find"]
        k = lk["kind"]
        if k in ("module", "component", "export"):
            values |= set(f.get("strings", [])) | set(f.get("notStrings", []))
            contains |= set(f.get("contains", []))
            idents |= set(f.get("props", [])) | set(f.get("notProps", []))
            idents |= set(f.get("members", [])) | set(f.get("notMembers", []))
        elif k == "cssClass":
            if f["via"] == "classMap":
                idents |= set(f["keys"]) | set(f.get("notKeys", []))
                values |= set(f["keys"]) | set(f.get("notKeys", []))     # quoted keys ("QuickAccess-Menu")
            elif f["via"] == "cssModule":
                values.add(f["value"])
            else:
                values.add(f["name"])
        elif k == "route":
            values.add(f["path"])
        elif k == "domAnchor":
            idents.add(f["prop"])
    return values, contains, idents


def applies(pack: dict, bundler: str, clstamp: str | None) -> tuple[bool, str]:
    at = pack["appliesTo"]
    if bundler != at["bundler"]:
        return False, f"pack is for {at['bundler']} builds, this build is {bundler}"
    if clstamp and clstamp.isdigit():
        c = int(clstamp)
        if "minClstamp" in at and c < int(at["minClstamp"]):
            return False, f"CLSTAMP {clstamp} is below the pack's minClstamp {at['minClstamp']}"
        if "maxClstamp" in at and c > int(at["maxClstamp"]):
            return False, f"CLSTAMP {clstamp} is above the pack's maxClstamp {at['maxClstamp']}"
    elif "minClstamp" in at or "maxClstamp" in at:
        return False, "the build's CLSTAMP is unknown, so the pack's CLSTAMP range cannot be checked"
    return True, "bundler and CLSTAMP range match"
