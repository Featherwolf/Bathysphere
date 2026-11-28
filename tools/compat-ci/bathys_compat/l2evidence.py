# SPDX-License-Identifier: GPL-2.0-or-later
"""Evidence for the breaking items of an L2 contract check, read from the new build's files.

`check` compares two contract.json files, which hold only names and argument counts. For a
maintainer who has to adapt the shim, the useful part is where Valve's UI now does it: the call
sites of a method whose arity changed (file, line, column, argument count, snippet), where a
removed method went (the same member under another namespace, similar names), similar names for
a removed store or vgp event, and the GamepadButton definition. `collect` reads the build once
(the same lexical scanner the contract builder uses; nothing is executed) and returns that, keyed
by item, for check.json and the notifier.
"""
from __future__ import annotations

import bisect
import difflib
import re
from typing import Iterable

from .facts import RE_CALL_OPEN, RE_ENUM, RE_GLOBALS, RE_SC, RE_VGP, _bounded, is_ui_js
from .jsscan import count_call_args, in_literal

MAX_SITES = 3          # per (method, argument count)
SNIPPET = 160


class _Lines:
    def __init__(self, text: str):
        self.text = text
        self._nl = None

    def at(self, pos: int) -> tuple[int, int]:
        if self._nl is None:
            self._nl = [m.start() for m in re.finditer("\n", self.text)]
        i = bisect.bisect_left(self._nl, pos)
        start = self._nl[i - 1] + 1 if i else 0
        return i + 1, pos - start + 1

    def snippet(self, start: int, end: int) -> str:
        t = self.text
        ls = t.rfind("\n", 0, start) + 1
        le = t.find("\n", end)
        le = len(t) if le < 0 else le
        lo = max(ls, start - 40)
        hi = min(le, max(end, lo + SNIPPET))
        s = t[lo:hi].strip()
        return s[:SNIPPET]


def _site(rel: str, lines: _Lines, start: int, end: int, **extra) -> dict:
    line, col = lines.at(start)
    return {"file": rel, "line": line, "column": col, "offset": start, "snippet": lines.snippet(start, end), **extra}


def wanted(report: dict) -> bool:
    br = report.get("breaking") or {}
    w = report.get("warnings") or {}
    return any(br.get(k) for k in br) or bool(w.get("arity_unobservable"))


def collect(files: Iterable[tuple[str, bytes]], report: dict, new_contract: dict | None = None) -> dict:
    """Evidence for `report` (a `check.compare` result) from the new build's (path, bytes) files."""
    br = report["breaking"]
    arity_keys = {a["method"] for a in br["arity_changed"]}
    unobs = {a["method"] for a in (report.get("warnings") or {}).get("arity_unobservable", [])}
    removed = set(br["methods_removed"])
    removed_members = {k.split(".", 1)[1]: k for k in removed}
    stores = set(br["stores_removed"])
    vgp_removed = set(br["vgp_events_removed"])
    gp_names = set(br["gamepad_button_removed"]) | {g["name"] for g in br["gamepad_button_renumbered"]}

    calls: dict[str, dict[int | str, dict]] = {}      # method -> argcount|"spread" -> {count, sites}
    refs: dict[str, list[dict]] = {}                    # method -> reference sites (not calls)
    moved: dict[str, dict[str, dict]] = {}              # removed key -> other "Ns.Member" -> first site
    all_keys: set[str] = set()
    globals_seen: set[str] = set()
    vgp_seen: set[str] = set()
    gp_sites: dict[str, dict] = {}
    store_refs: dict[str, dict] = {}
    store_rx = re.compile(r"\b(" + "|".join(re.escape(s) for s in sorted(stores)) + r")\b") if stores else None

    for rel, data in files:
        if not is_ui_js(rel):
            continue
        js = data.decode("utf-8", "replace")
        lines = _Lines(js)
        for m in RE_SC.finditer(js):
            if not _bounded(js, m.start()):
                continue
            key = f"{m.group(1)}.{m.group(2)}"
            all_keys.add(key)
            if m.group(2) in removed_members and key not in removed:
                moved.setdefault(removed_members[m.group(2)], {}).setdefault(
                    key, _site(rel, lines, m.start(), m.end()))
            if key not in arity_keys and key not in unobs:
                continue
            call = RE_CALL_OPEN.match(js, m.end())
            if not call or in_literal(js, m.start()):
                r = refs.setdefault(key, [])
                if len(r) < MAX_SITES:
                    r.append(_site(rel, lines, m.start(), m.end(), note="referenced, not called"))
                continue
            n, spread = count_call_args(js, call.end() - 1)
            slot = "spread" if spread else (n if n is not None else "unknown")
            e = calls.setdefault(key, {}).setdefault(slot, {"count": 0, "sites": []})
            e["count"] += 1
            if len(e["sites"]) < MAX_SITES:
                close = js.find(")", call.end())
                e["sites"].append(_site(rel, lines, m.start(), close + 1 if 0 <= close < m.end() + SNIPPET else m.end(),
                                        args=n, spread=spread))
        for rx, check in RE_GLOBALS:
            for m in rx.finditer(js):
                if not check or _bounded(js, m.start(), "."):
                    globals_seen.add(m.group(1))
        if vgp_removed:
            vgp_seen.update(m.group(0) for m in RE_VGP.finditer(js) if _bounded(js, m.start()))
        if store_rx is not None:
            for m in store_rx.finditer(js):
                if m.group(1) not in store_refs and not in_literal(js, m.start()):
                    store_refs[m.group(1)] = _site(rel, lines, m.start(), m.end(), note="still referenced")
        if gp_names and "BUMPER_LEFT" in js:
            for m in RE_ENUM.finditer(js):
                if m.group(2) in gp_names and m.group(2) not in gp_sites:
                    gp_sites[m.group(2)] = _site(rel, lines, m.start(), m.end(), value=int(m.group(3)))

    out: dict = {"methods": {}, "stores": {}, "vgp_events": {}, "gamepad_button": {}}
    for a in br["arity_changed"]:
        k = a["method"]
        out["methods"][k] = {"calls": _calls(calls.get(k, {})), "references": refs.get(k, [])}
    for k in unobs:
        out["methods"][k] = {"calls": _calls(calls.get(k, {})), "references": refs.get(k, [])}
    for k in br["methods_removed"]:
        ns = k.split(".", 1)[0]
        same_ns = sorted(x for x in all_keys if x.startswith(ns + "."))
        out["methods"][k] = {
            "moved_to": [{"method": other, **site} for other, site in sorted(moved.get(k, {}).items())][:5],
            "similar": difflib.get_close_matches(k, same_ns, n=5, cutoff=0.6),
        }
    for s in br["stores_removed"]:
        out["stores"][s] = {"similar": difflib.get_close_matches(s, sorted(globals_seen), n=5, cutoff=0.6),
                            "references": [store_refs[s]] if s in store_refs else []}
    for v in br["vgp_events_removed"]:
        out["vgp_events"][v] = {"similar": difflib.get_close_matches(v, sorted(vgp_seen), n=5, cutoff=0.6)}
    new_gp = (new_contract or {}).get("gamepad_button") or {}
    gp_removed = set(br["gamepad_button_removed"])
    for g in sorted(gp_names):
        e = {"definition": gp_sites.get(g)}
        if g in gp_removed:
            e["similar"] = difflib.get_close_matches(g, sorted(set(new_gp) - {g}), n=3, cutoff=0.6)
        out["gamepad_button"][g] = e
    return {k: v for k, v in out.items() if v}


def _calls(by_slot: dict) -> list[dict]:
    def order(kv):
        k = kv[0]
        return (0, k) if isinstance(k, int) else (1, 0)
    return [{"args": k if isinstance(k, int) else None, "spread": k == "spread", "count": v["count"],
             "sites": v["sites"]} for k, v in sorted(by_slot.items(), key=order)]
