# SPDX-License-Identifier: GPL-2.0-or-later
"""CI gate: compare a committed L2 contract with one built from a newer Steam build.

Breaking (exit 1): a contract method, core store or vgp event that disappeared; a method
whose arity at Valve's call sites changed; a GamepadButton value that was removed or
renumbered. Additions are fine. A method that Valve's UI no longer calls directly (so its
arity can no longer be observed) is a warning.
"""
from __future__ import annotations

import json

from . import mdsafe


def compare(old: dict, new: dict) -> dict:
    om, nm = old["methods"], new["methods"]
    removed = sorted(k for k in om if k not in nm)
    added = sorted(k for k in nm if k not in om)
    arity_changed, unobservable, now_observed = [], [], []
    for k in sorted(set(om) & set(nm)):
        a, b = sorted(set(om[k].get("arity") or [])), sorted(set(nm[k].get("arity") or []))
        if a and b and a != b:
            arity_changed.append({"method": k, "old": a, "new": b})
        elif a and not b:
            unobservable.append({"method": k, "old": a})
        elif b and not a:
            now_observed.append({"method": k, "new": b})
    og, ng = old["gamepad_button"], new["gamepad_button"]
    gp_removed = sorted(k for k in og if k not in ng)
    gp_renumbered = [{"name": k, "old": og[k], "new": ng[k]} for k in sorted(og) if k in ng and og[k] != ng[k]]
    gp_added = sorted(k for k in ng if k not in og)
    # A new name that reuses an old value is not a renumbering, but worth a look.
    old_values = {v: k for k, v in og.items()}
    gp_aliases = [{"name": k, "value": ng[k], "same_as": old_values[ng[k]]} for k in gp_added if ng[k] in old_values]
    stores_removed = [s for s in old["stores"] if s not in new["stores"]]
    stores_added = [s for s in new["stores"] if s not in old["stores"]]
    vgp_removed = sorted(set(old["vgp_events"]) - set(new["vgp_events"]))
    vgp_added = sorted(set(new["vgp_events"]) - set(old["vgp_events"]))
    breaking = {
        "methods_removed": removed,
        "arity_changed": arity_changed,
        "stores_removed": stores_removed,
        "vgp_events_removed": vgp_removed,
        "gamepad_button_removed": gp_removed,
        "gamepad_button_renumbered": gp_renumbered,
    }
    n_breaking = sum(len(v) for v in breaking.values())
    return {
        "schema": "bathysphere.compat-check/1",
        "ok": n_breaking == 0,
        "old": old.get("steam_build"),
        "new": new.get("steam_build"),
        "breaking": breaking,
        "breaking_count": n_breaking,
        "warnings": {"arity_unobservable": unobservable, "gamepad_button_value_reused": gp_aliases},
        "additions": {"methods": added, "arity_now_observed": now_observed, "stores": stores_added,
                      "vgp_events": vgp_added, "gamepad_button": gp_added},
    }


def _build(b: dict | None) -> str:
    if not b:
        return "?"
    commit = (b.get("commit") or "")[:8] or "no commit"
    return f"CLSTAMP {b.get('clstamp') or '?'} ({commit}, {(b.get('date') or '?')[:10]}, {b.get('bundler') or '?'})"


def _ev(r: dict, group: str, name: str) -> dict:
    e = (r.get("evidence") or {}).get(group) or {}
    x = e.get(name) if isinstance(e, dict) else None
    return x if isinstance(x, dict) else {}


def evidence_line(r: dict, group: str, name: str, code=lambda s: s) -> str:
    """One line of evidence for a breaking item ('' if none was collected)."""
    e = _ev(r, group, name)
    bits = []
    for c in e.get("calls") or []:
        site = (c.get("sites") or [None])[0]
        what = "spread" if c.get("spread") else f"{c.get('args')} args"
        bits.append(f"{what} x{c.get('count')}" + (f" e.g. {code(str(site['file']) + ':' + str(site['line']))}"
                                                     if isinstance(site, dict) else ""))
    for m in e.get("moved_to") or []:
        bits.append(f"now SteamClient.{code(str(m.get('method')))} at {code(str(m.get('file')) + ':' + str(m.get('line')))}")
    if e.get("similar"):
        bits.append("similar: " + ", ".join(code(str(x)) for x in e["similar"][:3]))
    for ref in e.get("references") or []:
        bits.append(f"referenced at {code(str(ref.get('file')) + ':' + str(ref.get('line')))}")
    d = e.get("definition")
    if isinstance(d, dict):
        bits.append(f"defined at {code(str(d.get('file')) + ':' + str(d.get('line')))}")
    return "; ".join(bits)


def to_text(r: dict) -> str:
    out = [f"L2 contract check: {_build(r['old'])} -> {_build(r['new'])}"]
    br = r["breaking"]
    if r["ok"]:
        out.append("PASS: nothing in the L2 contract broke.")
    else:
        out.append(f"FAIL: {r['breaking_count']} breaking change(s). The shim may misbehave on this Steam build.")
        for k in br["methods_removed"]:
            ev = evidence_line(r, "methods", k, mdsafe.strip)
            out.append(f"  removed method      SteamClient.{k}" + (f"  [{ev}]" if ev else ""))
        for a in br["arity_changed"]:
            ev = evidence_line(r, "methods", a["method"], mdsafe.strip)
            out.append(f"  arity changed       SteamClient.{a['method']}: {a['old']} -> {a['new']} "
                       f"(argument counts at Valve's call sites)" + (f"  [{ev}]" if ev else ""))
        for s in br["stores_removed"]:
            out.append(f"  removed store       window.{s}")
        for v in br["vgp_events_removed"]:
            out.append(f"  removed vgp event   {v}")
        for g in br["gamepad_button_removed"]:
            out.append(f"  GamepadButton       {g} removed")
        for g in br["gamepad_button_renumbered"]:
            out.append(f"  GamepadButton       {g['name']} renumbered {g['old']} -> {g['new']}")
        out.append("  To accept: check each item (a probe on a device, or the call sites), update the shim,")
        out.append("  then commit the new contract.json and regenerate contract.generated.ts (emit-ts).")
    w = r["warnings"]
    if w["arity_unobservable"] or w["gamepad_button_value_reused"]:
        out.append("Warnings:")
        for a in w["arity_unobservable"]:
            out.append(f"  SteamClient.{a['method']}: no longer called directly by Valve's UI; "
                       f"arity {a['old']} can no longer be verified")
        for g in w["gamepad_button_value_reused"]:
            out.append(f"  GamepadButton {g['name']} = {g['value']} reuses the value of {g['same_as']}")
    add = r["additions"]
    n_add = sum(len(v) for v in add.values())
    if n_add:
        out.append(f"Additions (allowed): {len(add['methods'])} method(s), {len(add['stores'])} store(s), "
                   f"{len(add['vgp_events'])} vgp event(s), {len(add['gamepad_button'])} GamepadButton value(s), "
                   f"{len(add['arity_now_observed'])} method(s) with a newly observed arity")
        for k in add["methods"]:
            out.append(f"  + SteamClient.{k}")
        for k in add["stores"] + add["vgp_events"] + add["gamepad_button"]:
            out.append(f"  + {k}")
    return "\n".join(out) + "\n"


def to_markdown(r: dict) -> str:
    out = ["## L2 contract check", "",
           f"Old: {_build(r['old'])}  ", f"New: {_build(r['new'])}", ""]
    if r["ok"]:
        out.append("**PASS**: nothing in the L2 contract broke.")
    else:
        out.append(f"**FAIL**: {r['breaking_count']} breaking change(s).")
        out += ["", "| change | item | detail | evidence (new build) |", "|---|---|---|---|"]
        br = r["breaking"]

        def ev(group, name):
            return evidence_line(r, group, name, lambda x: mdsafe.code(x, 100, table=True))
        out += [f"| removed method | `SteamClient.{k}` | | {ev('methods', k)} |" for k in br["methods_removed"]]
        out += [f"| arity changed | `SteamClient.{a['method']}` | {a['old']} → {a['new']} | {ev('methods', a['method'])} |"
                for a in br["arity_changed"]]
        out += [f"| removed store | `window.{s}` | | {ev('stores', s)} |" for s in br["stores_removed"]]
        out += [f"| removed vgp event | `{v}` | | {ev('vgp_events', v)} |" for v in br["vgp_events_removed"]]
        out += [f"| GamepadButton removed | `{g}` | | {ev('gamepad_button', g)} |" for g in br["gamepad_button_removed"]]
        out += [f"| GamepadButton renumbered | `{g['name']}` | {g['old']} → {g['new']} | {ev('gamepad_button', g['name'])} |"
                for g in br["gamepad_button_renumbered"]]
        if r.get("evidence_error"):
            out += ["", f"Evidence: {mdsafe.text(r['evidence_error'])}"]
    w = r["warnings"]
    if w["arity_unobservable"]:
        out += ["", "Warnings:", ""]
        out += [f"- `SteamClient.{a['method']}` is no longer called directly by Valve's UI; arity {a['old']} "
                "can no longer be verified" for a in w["arity_unobservable"]]
    if w["gamepad_button_value_reused"]:
        out += [f"- GamepadButton `{g['name']}` = {g['value']} reuses the value of `{g['same_as']}`"
                for g in w["gamepad_button_value_reused"]]
    add = r["additions"]
    if any(add.values()):
        out += ["", "Additions (allowed): " + ", ".join(
            f"{len(v)} {k.replace('_', ' ')}" for k, v in add.items() if v)]
    return "\n".join(out) + "\n"


def to_json(r: dict) -> str:
    return json.dumps(r, indent=1) + "\n"
