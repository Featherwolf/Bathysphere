# SPDX-License-Identifier: GPL-2.0-or-later
"""Replay "CI on every new Steam build" over past builds.

For each consecutive pair of selected builds it reports what the L2 contract would have
caught (contract names lost, store/vgp/GamepadButton breaks, arity drift at Valve's own
call sites) and, for comparison, which L3-style class-map lookups stopped resolving.
"""
from __future__ import annotations

import datetime as _dt
import json
import os
from dataclasses import dataclass

from .builds import Build, FactsReader, restructured
from .facts import BuildFacts
from .gitio import GitRepo

DEFAULT_L3_SET = os.path.join(os.path.dirname(os.path.abspath(__file__)), "data", "l3-comparison.json")


def parse_date(s: str) -> _dt.datetime:
    d = _dt.datetime.fromisoformat(s.replace("Z", "+00:00"))
    return d if d.tzinfo else d.replace(tzinfo=_dt.timezone.utc)


def window(builds: list[Build], *, days: float | None = None, since: str | None = None,
           until: str | None = None) -> list[Build]:
    """Builds whose date lies in [since, until]; by default the `days` before the newest one."""
    if not builds:
        return []
    end = parse_date(until) if until else parse_date(builds[-1].date)
    if since:
        start = parse_date(since)
    elif days is not None:
        start = end - _dt.timedelta(days=days)
    else:
        start = None
    out = []
    for b in builds:
        d = parse_date(b.date)
        if d > end or (start is not None and d < start):
            continue
        out.append(b)
    return out


def sample(builds: list[Build], n: int, repo: GitRepo | None = None) -> list[Build]:
    """Pick n builds, evenly spaced over the list, always keeping the first and the last
    build and both sides of every bundle restructure (bundler switch or chunk reshuffle,
    detected from file names)."""
    m = len(builds)
    if n >= m:
        return list(builds)
    if n < 2:
        raise ValueError("--builds must be at least 2")
    chosen = {round(i * (m - 1) / (n - 1)) for i in range(n)}
    must = {0, m - 1}
    if repo is not None:
        for i in range(m - 1):
            if restructured(repo, builds[i], builds[i + 1]):
                must |= {i, i + 1}
    for k in sorted(must - chosen):
        free = [j for j in chosen if j not in must]
        if not free:
            break
        j = min(free, key=lambda j: (abs(j - k), j))
        chosen.remove(j)
        chosen.add(k)
    return [builds[i] for i in sorted(chosen)]


# ---------------------------------------------------------------------------- L3 comparison set
def load_l3_set(path: str = DEFAULT_L3_SET) -> dict:
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
    if not isinstance(data.get("lookups"), list) or not data["lookups"]:
        raise ValueError(f"{path}: 'lookups' must be a non-empty list")
    for x in data["lookups"]:
        if not isinstance(x.get("id"), str) or not isinstance(x.get("all_of"), list) or not x["all_of"]:
            raise ValueError(f"{path}: every lookup needs an 'id' and a non-empty 'all_of'")
        x.setdefault("none_of", [])
    return data


def resolve_l3(classmaps: list[frozenset[str]], lookups: list[dict]) -> dict[str, bool]:
    res = {}
    for x in lookups:
        pos, neg = set(x["all_of"]), set(x["none_of"])
        res[x["id"]] = any(pos <= m and not (neg & m) for m in classmaps)
    return res


# ---------------------------------------------------------------------------- the replay
@dataclass
class _State:
    build: Build
    facts: BuildFacts
    methods: set[str]
    arity: dict[str, list[int]]
    stores: set[str]
    vgp: set[str]
    gp: dict[str, int]
    l3: dict[str, bool] | None


def _state(b: Build, f: BuildFacts, contract: dict, lookups: list[dict] | None) -> _State:
    want = set(contract["methods"])
    try:
        gp = f.gamepad_button()
    except ValueError:
        gp = {}
    return _State(
        build=b, facts=f,
        methods=f.steamclient & want,
        arity={k: sorted(v) for k, v in f.arity.items() if k in want and v},
        stores={s for s in contract["stores"] if s in f.globals},
        vgp=set(f.vgp),
        gp=gp,
        l3=resolve_l3(f.classmaps or [], lookups) if lookups is not None else None,
    )


def compare(prev: _State, cur: _State) -> dict:
    gp_removed = sorted(k for k in prev.gp if k not in cur.gp)
    gp_renum = sorted(f"{k}: {prev.gp[k]} -> {cur.gp[k]}" for k in prev.gp if k in cur.gp and prev.gp[k] != cur.gp[k])
    arity = [{"method": k, "from": prev.arity[k], "to": cur.arity[k]}
             for k in sorted(set(prev.arity) & set(cur.arity)) if prev.arity[k] != cur.arity[k]]
    row = {
        "from": prev.build.id, "to": cur.build.id,
        "kind": f"{prev.facts.bundler}>{cur.facts.bundler}",
        "names_lost": sorted(prev.methods - cur.methods),
        "names_gained": sorted(cur.methods - prev.methods),
        "stores_lost": sorted(prev.stores - cur.stores),
        "vgp_lost": sorted(prev.vgp - cur.vgp),
        "gamepad_removed": gp_removed,
        "gamepad_renumbered": gp_renum,
        "arity_changes": arity,
        "arity_unobservable": sorted(k for k in prev.arity if k not in cur.arity and k in cur.methods),
    }
    if prev.l3 is not None and cur.l3 is not None:
        row["l3_resolved_before"] = sum(prev.l3.values())
        row["l3_lost"] = sorted(k for k, v in prev.l3.items() if v and not cur.l3.get(k))
        row["l3_resolved_after"] = sum(cur.l3.values())
    row["red"] = bool(row["names_lost"] or row["stores_lost"] or row["vgp_lost"] or gp_removed or gp_renum or arity)
    return row


def run(builds: list[Build], reader: FactsReader, contract: dict, l3set: dict | None,
        progress=None) -> dict:
    lookups = l3set["lookups"] if l3set else None
    rows, transitions = [], []
    prev: _State | None = None
    for i, b in enumerate(builds):
        if progress:
            progress(f"[{i + 1}/{len(builds)}] {b.id} {b.date[:10] if b.date else ''}")
        f = reader.facts(b, l3=lookups is not None)
        st = _state(b, f, contract, lookups)
        rows.append({**b.meta(), "bundler": f.bundler, "js_files": f.js_files,
                     "contract_methods_present": len(st.methods), "stores_present": len(st.stores),
                     "vgp": len(st.vgp), "gamepad_buttons": len(st.gp),
                     **({"l3_resolved": sum(st.l3.values()), "l3_total": len(st.l3)} if st.l3 is not None else {})})
        if prev is not None:
            transitions.append(compare(prev, st))
        prev = st
    return {
        "schema": "bathysphere.compat-replay/1",
        "contract": {"steam_build": contract.get("steam_build"), "methods": len(contract["methods"]),
                     "stores": len(contract["stores"]), "vgp_events": len(contract["vgp_events"]),
                     "gamepad_buttons": len(contract["gamepad_button"])},
        "l3_set": None if not l3set else {"source": l3set.get("source"), "lookups": len(lookups)},
        "builds": rows,
        "transitions": transitions,
        "totals": totals(transitions),
    }


def totals(transitions: list[dict]) -> dict:
    by: dict[str, dict] = {}
    for t in transitions:
        k = t["kind"]
        s = by.setdefault(k, {"transitions": 0, "names_lost": 0, "stores_lost": 0, "vgp_lost": 0,
                              "gamepad_breaks": 0, "arity_flags": 0, "transitions_with_arity_flags": 0,
                              "red_transitions": 0, "l3_lost": 0, "l3_resolved_before_max": 0})
        s["transitions"] += 1
        s["names_lost"] += len(t["names_lost"])
        s["stores_lost"] += len(t["stores_lost"])
        s["vgp_lost"] += len(t["vgp_lost"])
        s["gamepad_breaks"] += len(t["gamepad_removed"]) + len(t["gamepad_renumbered"])
        s["arity_flags"] += len(t["arity_changes"])
        s["transitions_with_arity_flags"] += 1 if t["arity_changes"] else 0
        s["red_transitions"] += 1 if t["red"] else 0
        if "l3_lost" in t:
            s["l3_lost"] += len(t["l3_lost"])
            s["l3_resolved_before_max"] = max(s["l3_resolved_before_max"], t["l3_resolved_before"])
    allk = {"transitions": 0, "names_lost": 0, "stores_lost": 0, "vgp_lost": 0, "gamepad_breaks": 0,
            "arity_flags": 0, "transitions_with_arity_flags": 0, "red_transitions": 0, "l3_lost": 0,
            "l3_resolved_before_max": 0}
    for s in by.values():
        for k in allk:
            allk[k] = max(allk[k], s[k]) if k == "l3_resolved_before_max" else allk[k] + s[k]
    return {"all": allk, "by_kind": by}


# ---------------------------------------------------------------------------- markdown
def _b(rows: list[dict], bid: str) -> dict:
    return next(r for r in rows if r["id"] == bid)


def to_markdown(rep: dict) -> str:
    rows, tr, tot = rep["builds"], rep["transitions"], rep["totals"]
    c = rep["contract"]
    out = ["<!-- SPDX-License-Identifier: GPL-2.0-or-later -->", "# L2 contract replay", ""]
    if rows:
        out.append(f"{len(rows)} builds from {rows[0]['date'][:10]} (CLSTAMP {rows[0]['clstamp']}) to "
                   f"{rows[-1]['date'][:10]} (CLSTAMP {rows[-1]['clstamp']}), {len(tr)} transitions.")
    sb = c.get("steam_build") or {}
    out.append(f"Contract: {c['methods']} SteamClient methods, {c['stores']} stores, {c['vgp_events']} vgp events, "
               f"{c['gamepad_buttons']} GamepadButton values (built at CLSTAMP {sb.get('clstamp')}).")
    if rep.get("l3_set"):
        out.append(f"L3 comparison set: {rep['l3_set']['lookups']} class-map lookups ({rep['l3_set']['source']}).")
    out += ["", "## Totals", "",
            "| transitions | count | L2 names lost | store/vgp/GamepadButton breaks | arity flags | red transitions | L3 lookups that stopped resolving |",
            "|---|---|---|---|---|---|---|"]
    for kind, s in list(tot["by_kind"].items()) + [("all", tot["all"])]:
        l3 = (f"{s['l3_lost']} (at most {s['l3_resolved_before_max']} resolved before)"
              if rep.get("l3_set") else "n/a")
        out.append(f"| {kind} | {s['transitions']} | {s['names_lost']} | "
                   f"{s['stores_lost'] + s['vgp_lost'] + s['gamepad_breaks']} | "
                   f"{s['arity_flags']} in {s['transitions_with_arity_flags']} transitions | {s['red_transitions']} | {l3} |")
    out += ["", "## Transitions", "",
            "| from → to | dates | CLSTAMP | kind | L2 | arity flags | L3 resolved before → after |",
            "|---|---|---|---|---|---|---|"]
    for t in tr:
        a, b = _b(rows, t["from"]), _b(rows, t["to"])
        breaks = len(t["names_lost"]) + len(t["stores_lost"]) + len(t["vgp_lost"]) + \
            len(t["gamepad_removed"]) + len(t["gamepad_renumbered"])
        l2 = "RED" if t["red"] else "green"
        l3 = f"{t['l3_resolved_before']} → {t['l3_resolved_after']}" if "l3_lost" in t else "n/a"
        out.append(f"| {t['from']} → {t['to']} | {(a['date'] or '')[:10]} → {(b['date'] or '')[:10]} | "
                   f"{a['clstamp']} → {b['clstamp']} | {t['kind']} | {l2}{f' ({breaks} lost)' if breaks else ''} | "
                   f"{len(t['arity_changes'])} | {l3} |")
    details = [t for t in tr if t["red"] or t.get("l3_lost") or t["arity_unobservable"]]
    if details:
        out += ["", "## Details", ""]
    for t in details:
        b = _b(rows, t["to"])
        out.append(f"### {t['from']} → {t['to']} ({(b['date'] or '')[:10]}, CLSTAMP {b['clstamp']})")
        for k, label in (("names_lost", "contract names lost"), ("stores_lost", "stores lost"),
                         ("vgp_lost", "vgp events lost"), ("gamepad_removed", "GamepadButton removed"),
                         ("gamepad_renumbered", "GamepadButton renumbered")):
            if t[k]:
                out.append(f"- {label}: {', '.join(t[k])}")
        for a in t["arity_changes"]:
            out.append(f"- arity `{a['method']}`: {a['from']} → {a['to']}")
        if t["arity_unobservable"]:
            out.append(f"- no longer called directly (arity unverifiable): {', '.join(t['arity_unobservable'])}")
        if t.get("l3_lost"):
            out.append(f"- L3 lookups that stopped resolving ({len(t['l3_lost'])}): "
                       + "; ".join(f"`{x}`" for x in t["l3_lost"]))
        out.append("")
    return "\n".join(out).rstrip() + "\n"
