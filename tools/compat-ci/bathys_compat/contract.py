# SPDX-License-Identifier: GPL-2.0-or-later
"""The L2 contract (SPEC §7): the only parts of Steam the in-Steam shim may touch.

contract.json (schema "bathysphere.l2-contract/1"):

    {
      "schema": "bathysphere.l2-contract/1",
      "generator": {"name": "bathys_compat", "version": "..."},
      "steam_build": {"clstamp", "commit", "date", "bundler", "source"},
      "typings": {"package": "@decky/ui", "version", "commit", "typed_methods": <n>},
      "namespaces": [...],            # every SteamClient namespace Valve's UI references
      "methods": {"Ns.Method": {"arity": [n, ...], "spread": true?}, ...},
      "stores": [...],                # the core window stores present in that build
      "vgp_events": [...],
      "gamepad_button": {"INVALID": 0, ...}
    }

`methods` holds the SteamClient methods that @decky/ui types AND Valve's UI references
at that build. `arity` lists the argument counts seen at Valve's own call sites (empty:
referenced but never called directly, so unknown). `spread` marks methods also called
with a spread argument, which say nothing about arity.
"""
from __future__ import annotations

import json
import os
import re

from . import __version__
from .builds import Build
from .facts import BuildFacts

SCHEMA = "bathysphere.l2-contract/1"

# SPEC §7: the 13 core stores/globals on `window`. Members are probed at runtime, never assumed.
CORE_STORES = ["SteamUIStore", "App", "uiStore", "settingsStore", "appStore", "collectionStore", "appDetailsStore",
               "g_PopupManager", "LocalizationManager", "friendStore", "appAchievementProgressCache", "securitystore",
               "FocusNavController"]

DEFAULT_CONTRACT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "contract.json")


class ContractError(ValueError):
    pass


_IDENT = re.compile(r"[A-Za-z_$][A-Za-z0-9_$]*", re.ASCII)
_VGP = re.compile(r"vgp_[a-z][a-z0-9_]*", re.ASCII)
_ENUM = re.compile(r"[A-Z][A-Z0-9_]*", re.ASCII)


def build_contract(build: Build, facts: BuildFacts, typed: set[str], typings_meta: dict) -> dict:
    methods = {}
    for key in sorted(typed & facts.steamclient):
        entry: dict = {"arity": sorted(facts.arity.get(key, ()))}
        if key in facts.spread:
            entry["spread"] = True
        methods[key] = entry
    if not methods:
        raise ContractError("no SteamClient method is both typed by @decky/ui and referenced by this build; "
                            "refusing to write an empty contract")
    gp = facts.gamepad_button()
    if not gp:
        raise ContractError("GamepadButton enum not found in this build; refusing to write a contract without it")
    return {
        "schema": SCHEMA,
        "generator": {"name": "bathys_compat", "version": __version__},
        "steam_build": {"clstamp": build.clstamp, "commit": build.commit, "date": build.date,
                        "bundler": facts.bundler, "source": build.source},
        "typings": {**typings_meta, "typed_methods": len(typed)},
        "namespaces": sorted(facts.namespaces),
        "methods": methods,
        "stores": [s for s in CORE_STORES if s in facts.globals],
        "vgp_events": sorted(facts.vgp),
        "gamepad_button": gp,
    }


def validate(c: object, where: str = "contract") -> dict:
    """Structural check; raises ContractError with a readable message."""
    if not isinstance(c, dict):
        raise ContractError(f"{where}: not a JSON object")
    if c.get("schema") != SCHEMA:
        raise ContractError(f"{where}: schema is {c.get('schema')!r}, expected {SCHEMA!r}")
    methods = c.get("methods")
    if not isinstance(methods, dict) or not methods:
        raise ContractError(f"{where}: 'methods' must be a non-empty object")
    for k, v in methods.items():
        if not isinstance(k, str) or k.count(".") != 1 or not all(_IDENT.fullmatch(x) for x in k.split(".")):
            raise ContractError(f"{where}: bad method key {k!r} (want 'Namespace.Method')")
        if not isinstance(v, dict) or not isinstance(v.get("arity"), list) or \
                not all(isinstance(a, int) and not isinstance(a, bool) and a >= 0 for a in v["arity"]):
            raise ContractError(f"{where}: method {k}: 'arity' must be a list of non-negative integers")
        if "spread" in v and not isinstance(v["spread"], bool):
            raise ContractError(f"{where}: method {k}: 'spread' must be a boolean")
    for field in ("stores", "vgp_events", "namespaces"):
        val = c.get(field)
        if not isinstance(val, list) or not all(isinstance(x, str) for x in val):
            raise ContractError(f"{where}: '{field}' must be a list of strings")
    bad = [x for x in c["namespaces"] if not _IDENT.fullmatch(x)] + [x for x in c["vgp_events"] if not _VGP.fullmatch(x)]
    if bad:
        raise ContractError(f"{where}: malformed namespace or vgp event names: {bad[:5]}")
    unknown = [s for s in c["stores"] if s not in CORE_STORES]
    if unknown:
        raise ContractError(f"{where}: stores outside the SPEC §7 list: {unknown}")
    gp = c.get("gamepad_button")
    if not isinstance(gp, dict) or not gp or not all(isinstance(v, int) and not isinstance(v, bool) for v in gp.values()):
        raise ContractError(f"{where}: 'gamepad_button' must be a non-empty object of integers")
    if not all(_ENUM.fullmatch(k) for k in gp):
        raise ContractError(f"{where}: 'gamepad_button' names must be UPPER_CASE identifiers")
    if not isinstance(c.get("steam_build"), dict):
        raise ContractError(f"{where}: 'steam_build' must be an object")
    for field in ("steam_build", "typings"):
        for k, v in (c.get(field) or {}).items():
            if v is not None and not isinstance(v, (str, int)) or isinstance(v, bool):
                raise ContractError(f"{where}: '{field}.{k}' must be a string, a number or null")
    return c


def load(path: str) -> dict:
    try:
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
    except OSError as e:
        raise ContractError(f"{path}: {e.strerror}") from None
    except ValueError as e:
        raise ContractError(f"{path}: invalid JSON ({e})") from None
    return validate(data, path)


def dumps(c: dict) -> str:
    """Stable, diff-friendly JSON: one method per line."""
    lines = ["{"]
    keys = list(c.keys())
    for i, k in enumerate(keys):
        comma = "," if i < len(keys) - 1 else ""
        v = c[k]
        if k == "methods":
            lines.append(f'  "methods": {{')
            mk = list(v.keys())
            for j, m in enumerate(mk):
                mc = "," if j < len(mk) - 1 else ""
                lines.append(f"    {json.dumps(m)}: {json.dumps(v[m], sort_keys=True)}{mc}")
            lines.append(f"  }}{comma}")
        elif k == "gamepad_button":
            lines.append('  "gamepad_button": {')
            gk = list(v.keys())
            for j, g in enumerate(gk):
                gc = "," if j < len(gk) - 1 else ""
                lines.append(f"    {json.dumps(g)}: {v[g]}{gc}")
            lines.append(f"  }}{comma}")
        elif isinstance(v, list):
            if not v:
                lines.append(f"  {json.dumps(k)}: []{comma}")
            else:
                lines.append(f"  {json.dumps(k)}: [")
                for j, x in enumerate(v):
                    xc = "," if j < len(v) - 1 else ""
                    lines.append(f"    {json.dumps(x)}{xc}")
                lines.append(f"  ]{comma}")
        else:
            lines.append(f"  {json.dumps(k)}: {json.dumps(v, sort_keys=True)}{comma}")
    lines.append("}")
    return "\n".join(lines) + "\n"


def save(c: dict, path: str) -> None:
    validate(c, path)
    d = os.path.dirname(os.path.abspath(path))
    os.makedirs(d, exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(dumps(c))
    os.replace(tmp, path)


def arity_range(entry: dict) -> tuple[int, int] | None:
    a = entry.get("arity") or []
    return (min(a), max(a)) if a else None
