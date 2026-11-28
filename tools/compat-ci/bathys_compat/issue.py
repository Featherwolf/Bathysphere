# SPDX-License-Identifier: GPL-2.0-or-later
"""The steam-compat issue: what changed in a Steam beta build, what it breaks for users, and the
exact steps to fix Bathysphere before stable gets the build.

Every string taken from a report goes through `mdsafe`: identifiers become code spans, snippets
fenced code blocks, everything else escaped and defanged text. Only values that fully match a
strict pattern (CLSTAMP digits, a 40-hex commit, an ISO date, ids of the anchor-pack format) are
written bare, and the only links are the ones built here from those values (the SteamTracking
commit, the workflow run).
"""
from __future__ import annotations

import datetime as _dt
import json
import re

from . import mdsafe

STEAMTRACKING_COMMIT = "https://github.com/SteamDatabase/SteamTracking/commit/"
_CLSTAMP = re.compile(r"[0-9]{1,12}")
_COMMIT = re.compile(r"[0-9a-f]{40}")
_DATE = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2})")
_PACK_ID = r"[a-z0-9][a-z0-9.-]{0,63}"
_LOOKUP_ID = r"[a-z][A-Za-z0-9]*(?:\.[a-z][A-Za-z0-9]*)*"
_POINT = r"[a-z][A-Za-z0-9]{0,63}"
_PACK_FILE = re.compile(r"[a-z0-9][a-z0-9._-]{0,63}\.json")

POINTS = {
    "quickAccessTab": {
        "name": "Quick Access tab", "noun": "Quick Access", "contributes": "contributes.quickAccessTabs",
        "impact": "Plugin tabs disappear from Steam's Quick Access menu and fall back to their panel in "
                  "Bathysphere Home (L1). This is the goal-1 in-game surface: Home may not open while a game "
                  "runs, so in-game control then needs the overlay with a trigger the user bound (SPEC §0, §8.4)."},
    "gamePageSection": {
        "name": "game-page section", "noun": "game-page", "contributes": "contributes.gamePageSections",
        "impact": "The host slot on Steam's game page is not mounted; plugin sections fall back to the per-game "
                  "view in Bathysphere Home (L1). The `gamePage.opened` event keeps working (it comes from the "
                  "L2 route watch)."},
    "libraryContextMenu": {
        "name": "library context menu", "noun": "context-menu", "contributes": "contributes.libraryContextMenu",
        "impact": "Plugin entries are missing from the library's app context menu; the plugins' panels in "
                  "Bathysphere Home still work (L1)."},
    "themes": {
        "name": "themes", "noun": "theme", "contributes": None,
        "impact": "The classes theme CSS targets on this bundler era. No plugin surface depends on them in v1.1 "
                  "(`contributes.themes` is refused, SPEC §3.2); shim-l3's own styling may look wrong."},
}

L2_WORDS = {
    "arity": ("signature change", "signature changes"),
    "removed": ("method removed", "methods removed"),
    "store": ("core store removed", "core stores removed"),
    "vgp": ("vgp event removed", "vgp events removed"),
    "gamepad-removed": ("GamepadButton removed", "GamepadButtons removed"),
    "gamepad-renumbered": ("GamepadButton renumbered", "GamepadButtons renumbered"),
}
L2_IMPACT = {
    "arity": "The shim's `call(key, ...args)` checks argument counts against the committed contract, but Valve's UI "
             "now passes other counts: until the shim is adapted, its calls may pass wrong or missing arguments, and "
             "`hello` reports the mismatch in `contract.arity` (host health).",
    "removed": "The shim's `typeof` probe fails and `hello` lists each in `contract.missing`: every shim feature that "
               "needs one stops on this build.",
    "store": "The shim's reads through these core stores fail (their members are probed at runtime).",
    "vgp": "Listeners for these gamepad events never fire.",
    "gamepad-removed": "Code that maps these buttons by name finds nothing.",
    "gamepad-renumbered": "Code that maps buttons by value maps these wrongly.",
}


# ---------------------------------------------------------------------------- small helpers
def _plural(n: int, one: str, many: str) -> str:
    return f"{n} {one if n == 1 else many}"


def clstamp(b: dict) -> str | None:
    c = (b or {}).get("clstamp")
    return c if isinstance(c, str) and _CLSTAMP.fullmatch(c) else None


def commit(b: dict) -> str | None:
    c = (b or {}).get("commit")
    return c if isinstance(c, str) and _COMMIT.fullmatch(c) else None


def iso_date(b: dict) -> str | None:
    d = (b or {}).get("date")
    return d if isinstance(d, str) and _DATE.fullmatch(d) else None


def day(b: dict) -> str:
    d = iso_date(b)
    return d[:10] if d else "unknown date"


def when(b: dict) -> str:
    d = iso_date(b)
    if not d:
        return "unknown date"
    try:
        t = _dt.datetime.fromisoformat(d.replace("Z", "+00:00")).astimezone(_dt.timezone.utc)
        return t.strftime("%Y-%m-%d %H:%M UTC")
    except ValueError:
        return d[:10]


def bundler(b: dict) -> str:
    x = (b or {}).get("bundler")
    return x if x in ("webpack", "vite") else "unknown"


def build_name(b: dict) -> str:
    """'CLSTAMP 11272995 (eadba96c, 2026-11-25)': only validated values."""
    c, h = clstamp(b), commit(b)
    bits = [x for x in (f"`{h[:8]}`" if h else None, day(b)) if x]
    return f"CLSTAMP {'`' + c + '`' if c else 'unknown'} ({', '.join(bits)})"


def build_link(b: dict) -> str:
    h = commit(b)
    if h and (b or {}).get("source") == "steamtracking":
        return f"[{h[:8]}]({STEAMTRACKING_COMMIT}{h})"
    return mdsafe.code(h[:12]) if h else "no commit"


def branch(b: dict) -> str:
    if (b or {}).get("source") == "steamtracking":
        return ("public beta: SteamTracking extracts the beta Linux client. Stable and Steam Deck stable get "
                "this build later; fix Bathysphere before then.")
    if (b or {}).get("source") == "dir":
        return "a local `steamui` folder (the branch is not known)."
    return "unknown."


def ident_code(s, limit: int = 80) -> str:
    return mdsafe.code(s, limit, table=True)


def safe_id(s, pattern: str) -> str:
    """Pack-format ids are printed as code spans either way; this just keeps junk short."""
    return ident_code(s if mdsafe.is_safe_word(s, pattern) else mdsafe.cap(mdsafe.strip(s, limit=60), 60))


def where(ev: dict | None) -> str:
    if not isinstance(ev, dict):
        return ""
    line = ev.get("line") if isinstance(ev.get("line"), int) else "?"
    return ident_code(f"{ev.get('file')}:{line}", 100)


def identity(i) -> str:
    if not isinstance(i, dict):
        return "?"
    if i.get("class"):
        return ident_code(i["class"])
    if "component" in i:
        return f"{identity(i['component'])} prop {ident_code(i.get('prop', ''))}"
    if "path" in i and "file" not in i:
        return ident_code(i["path"])
    bits = []
    if i.get("binding"):
        bits.append(ident_code(i["binding"]))
    if i.get("object") is not None:
        bits.append(f"object at line {int(i['object']) if isinstance(i['object'], int) else '?'}")
    f = ident_code(i.get("file", "?"))
    if i.get("unit") is not None and i.get("unit") != i.get("file"):
        f += " module " + ident_code(str(i["unit"]), 40)
    return " in ".join([" ".join(bits), f]) if bits else f


def _first_ev(x: dict) -> dict | None:
    ev = x.get("evidence") if isinstance(x, dict) else None
    return ev[0] if isinstance(ev, list) and ev and isinstance(ev[0], dict) else None


def _score(c: dict) -> str:
    s = c.get("score")
    return f"{s:.2f}" if isinstance(s, (int, float)) and not isinstance(s, bool) else "?"


def _rank(c: dict, i: int) -> int:
    r = c.get("rank")
    return r if isinstance(r, int) and not isinstance(r, bool) else i + 1


# ---------------------------------------------------------------------------- title
def _point_groups(pack: dict) -> dict[str, list[str]]:
    by_lookup: dict[str, list[str]] = {}
    for name, pt in pack["points"].items():
        for lk in pt.get("lookups", []):
            by_lookup.setdefault(lk, []).append(name)
    return by_lookup


def title(snap) -> str:
    b = snap.build
    head = f"Steam beta {'CLSTAMP ' + clstamp(b) if clstamp(b) else 'build ' + (commit(b) or '?')[:8]} ({day(b)})"
    if (b or {}).get("source") == "dir":
        head = f"Steam build CLSTAMP {clstamp(b) or 'unknown'} ({day(b)})"
    counts: dict[str, int] = {}
    order: list[str] = []
    for p in snap.problems:
        if p.area == "l2":
            k = p.kind
            label = L2_WORDS[k]
            phrase = ("L2 " + label[0], "L2 " + label[1])
        elif p.kind == "no-pack":
            phrase = (f"no L3 anchor pack for {bundler(snap.l3_build)}",) * 2
        else:
            pack = next((x for x in snap.applicable if x["id"] == p.ref[0]), None)
            pts = _point_groups(pack).get(p.ref[1], []) if pack else []
            noun = POINTS.get(pts[0], {}).get("noun", "L3") if len(pts) == 1 else ("shared L3" if pts else "L3")
            phrase = (f"{noun} lookup {p.kind}", f"{noun} lookups {p.kind}")
        if phrase not in order:
            order.append(phrase)
        counts[phrase] = counts.get(phrase, 0) + 1
    parts = []
    for ph in order:
        n = counts[ph]
        parts.append(ph[0] if ph[0] == ph[1] else _plural(n, ph[0], ph[1]))
    t = head + ": " + ", ".join(parts) if parts else head + ": nothing broken"
    if len(t) > 250:
        keep = []
        for x in parts:
            if len(head) + 2 + len(", ".join(keep + [x])) > 230:
                break
            keep.append(x)
        t = head + ": " + ", ".join(keep) + f" and {len(parts) - len(keep)} more"
    return t


# ---------------------------------------------------------------------------- body sections
def _summary(snap) -> list[str]:
    out = ["## Summary", "", "| area | problem | count |", "|---|---|---|"]
    l2 = [p for p in snap.problems if p.area == "l2"]
    for k, (one, many) in L2_WORDS.items():
        n = sum(1 for p in l2 if p.kind == k)
        if n:
            out.append(f"| L2 contract | {many if n != 1 else one} | {n} |")
    if not l2:
        out.append("| L2 contract | none: every contract method, store, vgp event and GamepadButton value is "
                   "unchanged | 0 |")
    if any(p.kind == "no-pack" for p in snap.problems):
        out.append(f"| L3 | no anchor pack applies to the {bundler(snap.l3_build)} bundler | 1 |")
    for pack in snap.applicable:
        s = {st: sum(1 for r in pack["lookups"] if r["status"] == st) for st in ("ambiguous", "missing", "blocked")}
        paused = [n for n, pt in pack["points"].items() if not pt["ok"]]
        label = f"L3 {safe_id(pack['id'], _PACK_ID)}"
        if not any(s.values()):
            out.append(f"| {label} | none: all {len(pack['lookups'])} lookups resolve | 0 |")
        for st, n in s.items():
            if n:
                out.append(f"| {label} | lookups {st} | {n} |")
        if paused:
            out.append(f"| {label} | points that would pause | {len(paused)}: "
                       + ", ".join(POINTS.get(x, {}).get("name") or safe_id(x, _POINT) for x in paused) + " |")
    return out + [""]


def _impact(snap, impact: dict | None) -> list[str]:
    out = ["## What users would see", ""]
    any_l3 = False
    for pack in snap.applicable:
        for name, pt in pack["points"].items():
            if pt["ok"]:
                continue
            any_l3 = True
            info = POINTS.get(name)
            nm = info["name"] if info else safe_id(name, _POINT)
            contrib = f" Plugin surfaces: `{info['contributes']}`." if info and info["contributes"] else ""
            out.append(f"- **{nm}** pauses ({safe_id(name, _POINT)}; broken: "
                       + ", ".join(safe_id(x, _LOOKUP_ID) for x in pt["broken"][:8])
                       + (" and more" if len(pt["broken"]) > 8 else "") + ")." + contrib + " "
                       + (info["impact"] if info else "Its surfaces fall back to L1."))
    paused_some = any_l3
    if any(p.kind == "no-pack" for p in snap.problems):
        any_l3 = True
        out.append(f"- **Every L3 point is unavailable**: no anchor pack applies to the {bundler(snap.l3_build)} "
                   "bundler, so shim-l3 is not injected, health shows L3 `unavailable` (no data pack for this Steam "
                   "build), and every L3 surface stays on L1 (Quick Access tabs, game-page sections and context-menu "
                   "entries are only in Bathysphere Home).")
    if paused_some:
        out.append("- On a device with this build, each paused point reports `l3.health {ok: false}`, unmounts, and "
                   "Bathysphere shows \"paused on this Steam build\"; the other points keep working.")
    hi = (impact or {}).get("host_internal")
    pc = (impact or {}).get("plugin_callable")
    l2 = [p for p in snap.problems if p.area == "l2"]
    prefix = {"methods": "SteamClient.", "stores": "window.", "gamepad_button": "GamepadButton.", "vgp_events": ""}
    for kind, (one, many) in L2_WORDS.items():
        items = [p for p in l2 if p.kind == kind]
        if not items:
            continue
        names = [ident_code(prefix.get(p.ref[0], "") + p.ref[1]) for p in items[:8]]
        more = f" and {len(items) - 8} more" if len(items) > 8 else ""
        line = f"- **{_plural(len(items), one, many)}** ({', '.join(names)}{more}): {L2_IMPACT[kind]}"
        methods = [p.ref[1] for p in items if p.ref[0] == "methods"]
        host = [m for m in methods if hi is not None and m in hi]
        plug = [m for m in methods if pc is not None and m in pc]
        if host:
            line += " hostd uses " + ", ".join(ident_code(m) for m in host[:8]) + " through the shim (host-internal list)."
        if plug:
            line += " Plugins may call " + ", ".join(
                ident_code(m) + (f" (permission {ident_code(pc[m])})" if pc[m] else "") for m in plug[:8]) \
                + " with `steam.call` (plugin-callable list): those calls fail or misbehave on this build."
        if methods and hi is not None and pc is not None and not host and not plug:
            line += " Neither the host-internal list nor the plugin-callable list uses them."
        out.append(line)
    if l2 and (hi is None or pc is None):
        missing = [x for x, v in (("packages/shim/src/host-internal.json", hi),
                                  ("crates/bathys-steam/plugin-callable.json", pc)) if v is None]
        out.append(f"- ({', '.join('`' + m + '`' for m in missing)} not in this checkout: which host features and "
                   "plugins use each L2 item could not be listed.)")
    if not any_l3 and not l2:
        out.append("- Nothing.")
    return out + [""]


def _l2_rows(snap) -> tuple[list[str], list[str]]:
    chk = snap.check
    br = chk["breaking"]
    ev = chk.get("evidence") if isinstance(chk.get("evidence"), dict) else {}
    methods_ev = ev.get("methods") if isinstance(ev.get("methods"), dict) else {}
    rows, sites = [], []
    old_methods = {}
    for a in br["arity_changed"]:
        e = methods_ev.get(a["method"]) if isinstance(methods_ev.get(a["method"]), dict) else {}
        calls = [c for c in e.get("calls", []) if isinstance(c, dict)] if isinstance(e.get("calls"), list) else []
        bits = []
        for c in calls[:4]:
            first = (c.get("sites") or [None])[0]
            n = c.get("count") if isinstance(c.get("count"), int) else "?"
            what = "spread" if c.get("spread") else f"{c.get('args')} args" if isinstance(c.get("args"), int) else "?"
            bits.append(f"{what}: {_plural(n, 'site', 'sites') if isinstance(n, int) else '?'}"
                        + (f", e.g. {where(first)}" if isinstance(first, dict) else ""))
        rows.append(f"| signature (argument counts) | {ident_code('SteamClient.' + a['method'])} | "
                    f"{ident_code(a['old'])} → {ident_code(a['new'])} | {'; '.join(bits) or 'no call sites found'} |")
        for c in calls[:4]:
            for s in (c.get("sites") or [])[:2]:
                if isinstance(s, dict):
                    sites.append((a["method"], c, s))
    for m in br["methods_removed"]:
        e = methods_ev.get(m) if isinstance(methods_ev.get(m), dict) else {}
        moved = [x for x in e.get("moved_to", []) if isinstance(x, dict)][:3]
        similar = [x for x in e.get("similar", []) if isinstance(x, str)][:3]
        bits = ["now " + ident_code("SteamClient." + str(x.get("method"))) + " at " + where(x) for x in moved]
        if similar:
            bits.append("similar: " + ", ".join(ident_code("SteamClient." + x) for x in similar))
        old_methods[m] = True
        rows.append(f"| removed | {ident_code('SteamClient.' + m)} | referenced → not referenced | "
                    f"{'; '.join(bits) or 'no reference and no similar name in this build'} |")
    for s in br["stores_removed"]:
        e = (ev.get("stores") or {}).get(s) if isinstance(ev.get("stores"), dict) else None
        e = e if isinstance(e, dict) else {}
        bits = [f"still referenced at {where(x)}" for x in e.get("references", [])[:1] if isinstance(x, dict)]
        sim = [x for x in e.get("similar", []) if isinstance(x, str)][:3]
        if sim:
            bits.append("similar: " + ", ".join(ident_code(x) for x in sim))
        rows.append(f"| core store removed | {ident_code('window.' + s)} | registered → not registered | "
                    f"{'; '.join(bits) or 'no similar global'} |")
    for v in br["vgp_events_removed"]:
        e = (ev.get("vgp_events") or {}).get(v) if isinstance(ev.get("vgp_events"), dict) else None
        sim = [x for x in (e or {}).get("similar", []) if isinstance(x, str)][:3] if isinstance(e, dict) else []
        rows.append(f"| vgp event removed | {ident_code(v)} | present → absent | "
                    f"{('similar: ' + ', '.join(ident_code(x) for x in sim)) if sim else ''} |")
    gp_ev = ev.get("gamepad_button") if isinstance(ev.get("gamepad_button"), dict) else {}
    for g in br["gamepad_button_removed"]:
        rows.append(f"| GamepadButton removed | {ident_code('GamepadButton.' + g)} | present → absent | |")
    for g in br["gamepad_button_renumbered"]:
        d = gp_ev.get(g["name"]) if isinstance(gp_ev.get(g["name"]), dict) else {}
        rows.append(f"| GamepadButton renumbered | {ident_code('GamepadButton.' + g['name'])} | "
                    f"{int(g['old'])} → {int(g['new'])} | "
                    f"{('defined at ' + where(d.get('definition'))) if isinstance(d.get('definition'), dict) else ''} |")
    return rows, sites


def _l2(snap, level: int, row_cap: int | None) -> list[str]:
    chk = snap.check
    old, new = chk.get("old") or {}, chk.get("new") or {}
    out = ["## L2 contract", "",
           f"Committed `contract.json`: {build_name(old)}. This build: {build_name(new)}.", ""]
    rows, sites = _l2_rows(snap)
    if not rows:
        out += ["No breaking change: the L2 contract check passes.", ""]
    else:
        out += ["| change | item | before → after | evidence (this build) |", "|---|---|---|---|"]
        out += rows[:row_cap] if row_cap else rows
        if row_cap and len(rows) > row_cap:
            out.append(f"| … | {len(rows) - row_cap} more | | see `check.json` in the artifacts |")
        out.append("")
        if chk.get("evidence_error"):
            out += [f"Call-site evidence could not be read: {mdsafe.text(chk['evidence_error'])}", ""]
        elif not chk.get("evidence"):
            out += ["(No call-site evidence in this report: run `check` with `--steamtracking`.)", ""]
    warn = (chk.get("warnings") or {}).get("arity_unobservable") if isinstance(chk.get("warnings"), dict) else None
    if isinstance(warn, list) and warn:
        names = [ident_code("SteamClient." + str(w.get("method"))) for w in warn[:10] if isinstance(w, dict)]
        out += ["Not breaking, but worth a look: no longer called directly by Valve's UI, so the arity can no longer "
                "be verified: " + ", ".join(names) + (" and more" if len(warn) > 10 else "") + ".", ""]
    if level >= 2 and sites:
        out += ["<details><summary>Valve's call sites in this build</summary>", ""]
        for method, c, s in sites[:12]:
            args = "spread" if c.get("spread") else f"{c.get('args')} arguments"
            out += [f"{ident_code('SteamClient.' + method)} at {where(s)}, column "
                    f"{s.get('column') if isinstance(s.get('column'), int) else '?'} ({mdsafe.text(args, 40)}):", "",
                    mdsafe.fence(s.get("snippet", ""), info="js", max_lines=4), ""]
        out += ["</details>", ""]
    return out


def _lookup_row(r: dict) -> str:
    st = r["status"]
    if st == "resolved":
        evidence = where(_first_ev(r)) or "resolved"
        cands = ""
    else:
        if st == "ambiguous":
            ms = [m for m in r.get("matches", []) if isinstance(m, dict)]
            n = r.get("match_count") if isinstance(r.get("match_count"), int) else len(ms)
            evidence = f"{n} matches: " + ", ".join(where(_first_ev(m)) for m in ms[:3] if _first_ev(m))
        elif st == "blocked":
            evidence = "blocked by " + ", ".join(safe_id(x, _LOOKUP_ID) for x in (r.get("blocked_by") or [])[:4]
                                                 if isinstance(x, str))
        else:
            evidence = ("no match: " + mdsafe.text(r["hint"], 160)) if isinstance(r.get("hint"), str) else "no match"
        cs = [c for c in r.get("candidates", []) if isinstance(c, dict)][:3]
        cands = "<br>".join(f"{_rank(c, i)}. ({_score(c)}) {identity(c.get('identity'))}"
                            + (f" at {where(_first_ev(c))}" if _first_ev(c) else "") for i, c in enumerate(cs))
        cands = cands or "none found"
    return f"| {safe_id(r['id'], _LOOKUP_ID)} | {'**' + st + '**' if st != 'resolved' else st} | {evidence} | {cands} |"


def _lookup_details(r: dict, level: int) -> list[str]:
    label = r["id"] if mdsafe.is_safe_word(r["id"], _LOOKUP_ID) else "lookup (id not in the pack format)"
    out = [f"<details><summary>{mdsafe.html_text(label, 80)}: {r['status']}"
           f"{', ' + _plural(len(r['candidates']), 'candidate', 'candidates') if r.get('candidates') else ''}"
           "</summary>", ""]
    if isinstance(r.get("description"), str):
        out += [mdsafe.text(r["description"], 600), ""]
    if isinstance(r.get("hint"), str):
        out += ["Hint: " + mdsafe.text(r["hint"], 400), ""]
    for m in [m for m in r.get("matches", []) if isinstance(m, dict)][:5]:
        e = _first_ev(m)
        out += [f"Match {identity(m.get('identity'))}" + (f" at {where(e)}" if e else "") + ":", ""]
        if e and level >= 2:
            out += [mdsafe.fence(e.get("snippet", ""), info="js", max_lines=4), ""]
        u = m.get("unique_strings") or m.get("unique")
        if isinstance(u, list) and u:
            out += ["Strings only this match has (add one as a marker): "
                    + ", ".join(ident_code(x, 60) for x in u[:5] if isinstance(x, str)), ""]
    for i, c in enumerate([c for c in r.get("candidates", []) if isinstance(c, dict)][:5]):
        e = _first_ev(c)
        out += [f"Candidate {_rank(c, i)} (score {_score(c)}): {identity(c.get('identity'))}"
                + (f" at {where(e)}" if e else ""), ""]
        if isinstance(c.get("why"), str):
            out += ["Why: " + mdsafe.text(c["why"], 400), ""]
        if e and level >= 2:
            out += [mdsafe.fence(e.get("snippet", ""), info="js", max_lines=4), ""]
        if c.get("suggest") is not None and level >= 2:
            sug = json.dumps(c["suggest"], indent=1, ensure_ascii=True, sort_keys=True)
            out += ["Suggested change:", "", mdsafe.fence(sug, info="json", max_lines=16, max_line=160), ""]
    return out + ["</details>", ""]


def closest_pack(packs: list[dict]) -> dict | None:
    """The pack that resolves the most lookups on this build: where a new pack starts from."""
    def n(p):
        return sum(1 for r in p["lookups"] if r["status"] == "resolved")
    return max(packs, key=lambda p: (n(p), -len(p["lookups"])), default=None)


def _pack_section(pack: dict, level: int, row_cap: int | None, *, applies: bool = True) -> list[str]:
    ok = pack["ok"]
    total = len(pack["lookups"])
    resolved = sum(1 for r in pack["lookups"] if r["status"] == "resolved")
    ver = pack.get("version") if isinstance(pack.get("version"), int) else "?"
    where_ = ("applies to this build" if applies else
              "does not apply to this build; the closest pack, where a pack for this bundler starts from")
    out = [f"### {safe_id(pack['id'], _PACK_ID)} v{ver} ({where_}): "
           f"{'OK' if ok else 'BROKEN'}, {resolved} of {total} lookups resolve", "",
           "| point | state | broken lookups | plugin surfaces |", "|---|---|---|---|"]
    paused = "**paused**" if applies else "**broken here**"
    for name, pt in pack["points"].items():
        info = POINTS.get(name)
        out.append(f"| {info['name'] if info else safe_id(name, _POINT)} | {'ok' if pt['ok'] else paused} | "
                   + ", ".join(safe_id(x, _LOOKUP_ID) for x in pt["broken"][:8]) + " | "
                   + (f"`{info['contributes']}`" if info and info["contributes"] else "none in v1.1" if info else "")
                   + " |")
    out.append("")
    by_id = {r["id"]: r for r in pack["lookups"]}
    for name, pt in pack["points"].items():
        if pt["ok"]:
            continue
        info = POINTS.get(name)
        out += [f"#### {info['name'] if info else 'point'} ({safe_id(name, _POINT)}): lookups", "",
                "| lookup | status | evidence | top candidates |", "|---|---|---|---|"]
        rows = [_lookup_row(by_id[x]) for x in pt["lookups"] if x in by_id]
        if row_cap and len(rows) > row_cap:
            broken = [_lookup_row(by_id[x]) for x in pt["broken"] if x in by_id]
            rows = broken[:row_cap] + [f"| … | {len(pt['lookups']) - min(row_cap, len(broken))} more resolve | | |"]
        out += rows + [""]
    bad = [r for r in pack["lookups"] if r["status"] != "resolved"]
    if bad and level >= 1:
        for r in bad[: (row_cap or len(bad))]:
            out += _lookup_details(r, level)
    return out


def _report_only(pack: dict) -> list[str]:
    total = len(pack["lookups"])
    resolved = sum(1 for r in pack["lookups"] if r["status"] == "resolved")
    ver = pack.get("version") if isinstance(pack.get("version"), int) else "?"
    reason = mdsafe.text(pack.get("applies_reason") or "it does not apply", 160)
    bad = [r for r in pack["lookups"] if r["status"] != "resolved"]
    line = (f"- {safe_id(pack['id'], _PACK_ID)} v{ver} does not apply to this build ({reason}): {resolved} of "
            f"{total} lookups would resolve here. Report only: it serves the clients still on that bundler era.")
    if bad:
        line += " Not resolving here: " + ", ".join(f"{safe_id(r['id'], _LOOKUP_ID)} ({r['status']})" for r in bad[:8]) \
                + (" and more" if len(bad) > 8 else "") + "."
    return [line]


def _l3(snap, level: int, row_cap: int | None) -> list[str]:
    b = snap.l3_build
    out = ["## L3 anchor packs", "", f"Build: {build_name(b)}, bundler {bundler(b)}.", ""]
    others = list(snap.report_only)
    if any(p.kind == "no-pack" for p in snap.problems):
        out += [f"**No anchor pack applies to this build** (bundler {bundler(b)}). Every L3 point is unavailable on it.",
                ""]
        closest = closest_pack(others)
        if closest is not None:
            out += ["How the closest pack fares on this build: its lookups that resolve here can go into a pack for "
                    "this bundler unchanged; the others need the candidates below.", ""]
            out += _pack_section(closest, level, row_cap, applies=False)
            others = [p for p in others if p is not closest]
    for pack in snap.applicable:
        out += _pack_section(pack, level, row_cap)
    if others:
        out += ["#### Packs for the other bundler era", ""]
        for pack in others:
            out += _report_only(pack)
        out.append("")
    return out


def _pack_file(pack: dict) -> str:
    p = pack.get("path")
    base = p.replace("\\", "/").rsplit("/", 1)[-1] if isinstance(p, str) else ""
    if not _PACK_FILE.fullmatch(base or ""):
        base = (pack["id"].rsplit("-", 1)[-1] if mdsafe.is_safe_word(pack["id"], _PACK_ID) else "PACK") + ".json"
    return f"packages/shim-l3/anchors/{base}"


def _fix_bullets(bad: list[dict]) -> list[str]:
    out = []
    for r in bad[:24]:
        cs = [c for c in r.get("candidates", []) if isinstance(c, dict)]
        top = f"candidate {_rank(cs[0], 0)}: {identity(cs[0].get('identity'))}" if cs else "no candidate found"
        if r["status"] == "blocked":
            top = "fix the lookups it depends on first"
        elif r["status"] == "ambiguous":
            top = "add a marker only one match has (listed in its details)"
        out.append(f"- {safe_id(r['id'], _LOOKUP_ID)} ({r['status']}): {top}")
    if len(bad) > 24:
        out.append(f"- … and {len(bad) - 24} more (see the reports)")
    return out


def _next_steps(snap) -> list[str]:
    b2, b3 = snap.l2_build, snap.l3_build
    out = ["## Next steps", "",
           "Use any SteamTracking clone that has this build (a partial clone is enough):", "",
           mdsafe.fence("cd tools/compat-ci\n"
                        "python3 -m bathys_compat fetch-builds --dest ~/SteamTracking --days 45 "
                        "--dfl-dest ~/decky-frontend-lib", info="sh", max_line=400), ""]
    rev2 = commit(b2) or "<commit>"
    if any(p.area == "l2" for p in snap.problems):
        out += ["### L2: adapt the shim, then regenerate the contract", "",
                "**1.** For each row of the L2 table, read Valve's call sites (above, or the SteamTracking commit) "
                "and adapt `packages/shim` (the adapter's `call(key, ...args)` and the features that use the item).",
                "",
                "**2.** Regenerate `contract.json` and the shim's TypeScript module from this build, and check that "
                "the gate passes against it:", "",
                mdsafe.fence("cd tools/compat-ci\n"
                             "git show HEAD:tools/compat-ci/contract.json > /tmp/contract.old.json\n"
                             f"python3 -m bathys_compat build-contract --steamtracking ~/SteamTracking --rev {rev2} "
                             "--dfl ~/decky-frontend-lib --out contract.json\n"
                             "python3 -m bathys_compat emit-ts contract.json "
                             "--out ../../packages/shim/src/contract.generated.ts\n"
                             "python3 -m bathys_compat check --old /tmp/contract.old.json --new contract.json "
                             f"--steamtracking ~/SteamTracking --rev {rev2}\n"
                             "python3 -m bathys_compat lint ../../packages/shim --max-layer L2",
                             info="sh", max_lines=10, max_line=400), "",
                "**3.** Open a PR with the shim change, `contract.json` and `contract.generated.ts`. compat-ci runs "
                "on it; once it is merged, the next daily run sees the contract account for the change.", ""]
    rev3 = commit(b3) or "<commit>"
    if any(p.kind == "no-pack" for p in snap.problems):
        closest = closest_pack(snap.report_only)
        new = f"packages/shim-l3/anchors/{bundler(b3)}.json"
        if closest is not None:
            n_ok = sum(1 for r in closest["lookups"] if r["status"] == "resolved")
            src = (f"Copy `{_pack_file(closest)}` ({n_ok} of {len(closest['lookups'])} lookups resolve on this build) "
                   f"to `{new}`")
        else:
            src = f"Write `{new}`"
        out += ["### L3: add a pack for this bundler", "",
                f"**1.** {src}, give it a new `id` and `appliesTo: {{\"bundler\": \"{bundler(b3)}\"}}`, set `eras` "
                "of the lookups that carry over, and fix the lookups that do not resolve, starting from their "
                "candidates above (`packages/shim-l3/anchors/README.md` describes each kind):", ""]
        if closest is not None:
            out += _fix_bullets([r for r in closest["lookups"] if r["status"] != "resolved"])
        out += ["", "**2.** Check it against this build until it exits 0:", "",
                mdsafe.fence(f"cd tools/compat-ci\npython3 -m bathys_compat l3-check --steamtracking ~/SteamTracking "
                             f"--rev {rev3} --pack ../../{new} --markdown /tmp/l3.md",
                             info="sh", max_lines=3, max_line=400), ""]
        if commit(b3) and clstamp(b3) and iso_date(b3):
            out += ["**3.** Add the build to the new pack's `verified` list:", "",
                    mdsafe.fence(json.dumps({"clstamp": clstamp(b3), "commit": commit(b3), "date": iso_date(b3)}),
                                 info="json", max_line=400), ""]
        out += ["**4.** Open a PR. The daily job then checks the new pack against every beta build; keep the old "
                "pack for the clients still on the other bundler.", ""]
    for pack in snap.applicable:
        bad = [r for r in pack["lookups"] if r["status"] != "resolved"]
        if not bad:
            continue
        f = _pack_file(pack)
        ver = pack.get("version") if isinstance(pack.get("version"), int) else None
        out += [f"### L3: fix {safe_id(pack['id'], _PACK_ID)} (`{f}`)", "",
                "**1.** Edit the `find` of each lookup below. Start from its top candidate (the suggested change is in "
                "the lookup's details above); keep every lookup at exactly one match.", ""]
        out += _fix_bullets(bad)
        out += ["", f"**2.** Bump `version`" + (f" ({ver} → {ver + 1})" if ver is not None else "")
                + " and check the pack against this build until `l3-check` exits 0:", "",
                mdsafe.fence(f"cd tools/compat-ci\npython3 -m bathys_compat l3-check --steamtracking ~/SteamTracking "
                             f"--rev {rev3} --pack ../../{f} --markdown /tmp/l3.md",
                             info="sh", max_lines=3, max_line=400), ""]
        if commit(b3) and clstamp(b3) and iso_date(b3):
            out += ["**3.** Add the build to the pack's `verified` list:", "",
                    mdsafe.fence(json.dumps({"clstamp": clstamp(b3), "commit": commit(b3), "date": iso_date(b3)}),
                                 info="json", max_line=400), ""]
        out += ["**4.** Open a PR. compat-ci checks the pack against the newest beta build on the PR; "
                "`l3-replay --days 45` checks it against the recent builds too.", ""]
    return out


def _footer(run: str | None) -> list[str]:
    out = ["## About this issue", ""]
    if run:
        out.append(f"Found by [this compat-ci run]({run}); its reports are under [Artifacts]({run}#artifacts): "
                   "`compat-ci-reports` (`check.json`, `contract.new.json`) and `compat-ci-l3-reports` "
                   "(`l3-*.json`, `l3-*.md`).")
    else:
        out.append("The run that found this is not known (no run URL was given).")
    out += ["",
            "compat-ci keeps one open issue with the `steam-compat` label. When the set of problems changes it "
            "comments on what changed and replaces this description; when the newest beta build passes again (or "
            "the committed contract and packs account for the change) it comments and closes the issue. Write notes "
            "as comments: the description is replaced. Keep the hidden first lines: they are this issue's state.", ""]
    return out


def render(snap, *, run: str | None = None, impact: dict | None = None, budget: int = 50_000) -> tuple[str, str]:
    """(title, body without the hidden header). Detail is reduced until the body fits `budget`."""
    b = snap.build
    for level, row_cap in ((2, None), (1, None), (0, 12), (0, 4)):
        lines = [f"**Steam build:** {build_name(b)}, SteamTracking commit {build_link(b)}, {when(b)}, "
                 f"bundler {bundler(b)}  ",
                 f"**Branch:** {branch(b)}  "]
        if run:
            lines.append(f"**Run:** [compat-ci]({run}) · [reports]({run}#artifacts)")
        lines.append("")
        for n in snap.notes:
            lines += [f"Note: {mdsafe.text(n, 300)}", ""]
        lines += _summary(snap) + _impact(snap, impact) + _l2(snap, level, row_cap) + _l3(snap, level, row_cap)
        lines += _next_steps(snap) + _footer(run)
        body = "\n".join(lines)
        if len(body) <= budget:
            return title(snap), body
    return title(snap), body[:budget - 100].rsplit("\n", 1)[0] + "\n\n(cut: see the reports in the run's artifacts)\n"


# ---------------------------------------------------------------------------- comments
def describe(key: str) -> str:
    """Plain words for a problem key (untrusted names inside: render it with mdsafe)."""
    parts = key.split(":")
    try:
        if parts[0] == "l2":
            kind = parts[1]
            if kind == "removed":
                return f"SteamClient.{parts[2]} removed"
            if kind == "arity":
                old, new = parts[3].split(">", 1)
                return f"SteamClient.{parts[2]} argument counts [{old}] → [{new}]"
            if kind == "store":
                return f"core store window.{parts[2]} removed"
            if kind == "vgp":
                return f"vgp event {parts[2]} removed"
            if kind == "gamepad-removed":
                return f"GamepadButton.{parts[2]} removed"
            if kind == "gamepad-renumbered":
                old, new = parts[3].split(">", 1)
                return f"GamepadButton.{parts[2]} renumbered {old} → {new}"
        if parts[0] == "l3":
            if parts[1] == "no-pack":
                return f"no L3 anchor pack applies to the {parts[2]} bundler"
            return f"L3 {parts[1]}: {parts[2]} {parts[3]}"
    except (IndexError, ValueError):
        pass
    return key


def _bullets(keys, limit: int = 30) -> list[str]:
    keys = sorted(keys)
    out = [f"- {mdsafe.text(describe(k), 200)}" for k in keys[:limit]]
    if len(keys) > limit:
        out.append(f"- … and {len(keys) - limit} more")
    return out


def render_change(prev, snap, *, run: str | None = None) -> str:
    b = snap.build
    cur = set(snap.keys)
    out = [f"**The set of problems changed** on Steam beta {build_name(b)}.", ""]
    if prev is None or prev.keys is None:
        out += ["The previous state of this issue could not be read; the problems now:", ""] + _bullets(cur) + [""]
    else:
        old = set(prev.keys)
        new, gone, kept = cur - old, old - cur, cur & old
        if new:
            out += ["New:", ""] + _bullets(new) + [""]
        if gone:
            out += ["Resolved since the last update:", ""] + _bullets(gone) + [""]
        if kept:
            out += [f"Still open: {len(kept)}" + (" (and possibly more not recorded in the old state)"
                                                   if prev.truncated else "") + ".", ""]
    out.append("The description above now shows the current state and the next steps."
               + (f" [Run]({run})." if run else ""))
    return "\n".join(out) + "\n"


def render_resolved(prev, snap, *, run: str | None = None) -> str:
    b = snap.build
    packs = ", ".join(safe_id(p["id"], _PACK_ID) for p in snap.applicable) or "none"
    out = [f"**Resolved** on Steam beta {build_name(b)}: the L2 contract check passes and the anchor pack that "
           f"applies ({packs}) resolves every lookup.", ""]
    if prev is not None and prev.keys:
        out += ["Fixed since the last update:", ""] + _bullets(prev.keys) + [""]
    out.append("Closing. compat-ci opens a new issue if a later build breaks something." + (f" [Run]({run})." if run else ""))
    return "\n".join(out) + "\n"


def render_duplicate(keeper: int) -> str:
    return (f"compat-ci keeps one open `steam-compat` issue; this one duplicates #{int(keeper)}, which has the current "
            "state. Closing.\n")
