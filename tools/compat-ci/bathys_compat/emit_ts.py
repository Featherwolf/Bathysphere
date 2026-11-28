# SPDX-License-Identifier: GPL-2.0-or-later
"""Emit the L2 contract as a TypeScript module for the shim (packages/shim/src/contract.generated.ts)."""
from __future__ import annotations

import json
import re

from .contract import arity_range

DEFAULT_TS_OUT = "packages/shim/src/contract.generated.ts"
_IDENT = re.compile(r"^[A-Za-z_$][\w$]*$")


def _key(k: str) -> str:
    return k if _IDENT.match(k) else json.dumps(k)


def _c(v, limit: int = 60) -> str:
    """A value for a `//` comment: printable ASCII only, so provenance read from upstream data
    (a typings version, a CLSTAMP) can never end the comment and inject code into a file that
    is bundled into Steam. (U+2028/U+2029 end a line comment in JavaScript too.)"""
    text = "" if v is None else str(v)
    return "".join(ch if " " <= ch <= "~" else "?" for ch in text)[:limit]


def render(c: dict, contract_path: str = "tools/compat-ci/contract.json") -> str:
    sb = c.get("steam_build") or {}
    ty = c.get("typings") or {}
    commit = _c((sb.get("commit") or "")[:8] or "n/a")
    lines = [
        "// SPDX-License-Identifier: GPL-2.0-or-later",
        "// GENERATED FILE, do not edit. Source: " + _c(contract_path, 200) + ". Regenerate with",
        "//   (cd tools/compat-ci && python3 -m bathys_compat emit-ts contract.json \\",
        "//      --out ../../packages/shim/src/contract.generated.ts)",
        "//",
        f"// The L2 contract (SPEC §7) for Steam client CLSTAMP {_c(sb.get('clstamp'))} "
        f"(SteamTracking {commit}, {_c((sb.get('date') or '')[:10])}, {_c(sb.get('bundler'))}),",
        f"// restricted to the SteamClient methods typed by {_c(ty.get('package', '@decky/ui'))} {_c(ty.get('version'))}.",
        "//",
        "// METHODS: \"Namespace.Method\" (called as SteamClient.Namespace.Method) -> the argument counts",
        "// Valve's own UI passes at its call sites in that build:",
        "//   { min, max }  pass between min and max arguments (the adapter checks args.length)",
        "//   null          Valve's UI references the method but never calls it directly, so the",
        "//                 arity is unknown: probe `typeof` only",
        "// STORES: the core window stores present in that build; their members must be probed at runtime.",
        "// VGP_EVENTS, GAMEPAD_BUTTON: gamepad events and button values (listen only).",
        "",
        "export const CONTRACT = {",
        f"  schema: {json.dumps(c['schema'])},",
        "  steamBuild: {",
        f"    clstamp: {json.dumps(sb.get('clstamp'))},",
        f"    commit: {json.dumps(sb.get('commit'))},",
        f"    date: {json.dumps(sb.get('date'))},",
        f"    bundler: {json.dumps(sb.get('bundler'))},",
        "  },",
        "  METHODS: {",
    ]
    for k in sorted(c["methods"]):
        r = arity_range(c["methods"][k])
        val = "null" if r is None else f"{{ min: {r[0]}, max: {r[1]} }}"
        lines.append(f"    {json.dumps(k)}: {val},")
    lines.append("  },")
    lines.append("  STORES: [")
    lines += [f"    {json.dumps(s)}," for s in c["stores"]]
    lines.append("  ],")
    lines.append("  VGP_EVENTS: [")
    lines += [f"    {json.dumps(v)}," for v in c["vgp_events"]]
    lines.append("  ],")
    lines.append("  GAMEPAD_BUTTON: {")
    for name, val in sorted(c["gamepad_button"].items(), key=lambda kv: (kv[1], kv[0])):
        lines.append(f"    {_key(name)}: {val},")
    lines.append("  },")
    lines.append("} as const;")
    lines += [
        "",
        "export type ContractMethod = keyof typeof CONTRACT.METHODS;",
        "export type ContractStore = (typeof CONTRACT.STORES)[number];",
        "export type VgpEvent = (typeof CONTRACT.VGP_EVENTS)[number];",
        "export type GamepadButtonName = keyof typeof CONTRACT.GAMEPAD_BUTTON;",
        "",
    ]
    return "\n".join(lines)
