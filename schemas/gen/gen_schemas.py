# SPDX-License-Identifier: MIT
"""Generate schemas/*.schema.json for host API 1.2.0 (docs/spec/SPEC.md v1.2).

The schemas mirror the validators in crates/bathys-proto. Lists and limits come from
schemas/gen/proto-tables.json, which `cargo test -p bathys-proto --test tables` keeps equal to the Rust
tables, and the param shapes of broker methods and hostd ops come from the code blocks of SPEC.md §5.3
and §8.2, so neither can drift. Rules a JSON Schema cannot state (uniqueness by field, cross-field rules,
regex compilation, byte limits) are listed in each schema's `x-rust-only` and enforced by bathys-proto;
`cargo test -p bathys-proto` checks that both give the same verdict on every fixture, and that the
schemas are never stricter than the Rust validators.

Usage: python3 -I schemas/gen/gen_schemas.py [OUT_DIR] (default: schemas/).
"""
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from unicode_ranges import regex_class  # noqa: E402

OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE.parent
ROOT = HERE.parent.parent
T = json.loads((HERE / "proto-tables.json").read_text())
SPEC = (ROOT / "docs/spec/SPEC.md").read_text()
BASE = "https://raw.githubusercontent.com/Featherwolf/bathysphere/main/schemas/"
SPDX = "SPDX-License-Identifier: MIT"
DRAFT = "https://json-schema.org/draft/2020-12/schema"

TEXT_PATTERN = "^" + regex_class(negate=True) + "*$"
NOT_BLANK = r"\S"
PRINTABLE = r"^[\x20-\x7E]*$"
SEG = r"[A-Za-z0-9_-][A-Za-z0-9._-]*"
REL_PATH = rf"^{SEG}(?:/{SEG})*$"
SEMVER = (
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-((?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*))*))?"
    r"(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$"
)
HOSTNAME = r"^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?$"
PRIVATE_HOST = r"(?:^|\.)(?:localhost|local|internal|lan|localdomain|home\.arpa)$"
PLUGIN_ID = r"^[a-z0-9]+(\.[a-z0-9-]+){2,}$"
CONTRIB_ID = r"^[a-z0-9][a-z0-9-]{0,47}$"
SETTING_KEY = r"^[a-zA-Z][a-zA-Z0-9_]{0,31}$"
CATEGORY = r"^[a-z0-9][a-z0-9-]{0,31}$"
HTTPS_URL = r"^https://[\x21-\x7E]+$"
SOURCE_URL = r"^https://[A-Za-z0-9.-]+(?::[0-9]{1,5})?(?:/[\x21-\x7E]*)?$"
STEAM_METHOD = r"^[A-Za-z][A-Za-z0-9_]{0,127}\.[A-Za-z_][A-Za-z0-9_]{0,127}$"
HANDLER = r"^h:(0|[1-9][0-9]{0,15})$"
MODAL_ID = r"^m:(0|[1-9][0-9]*)$"
HEX64 = r"^[0-9a-f]{64}$"
UTC_TIME = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$"
ID = r"^[A-Za-z0-9._-]{1,32}$"
VERSION3 = r"^[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}(-[A-Za-z0-9._-]{1,32})?$"

SAFE_INT = {"type": "integer", "minimum": 0, "maximum": 9007199254740991}
APPID = {"type": "integer", "minimum": 1, "maximum": 4294967295}
STR = {"type": "string"}
BOOL = {"type": "boolean"}
NUM = {"type": "number"}
NOT_NULL = {"not": {"type": "null"}}
ANY = {}

PERMISSIONS = [p["name"] for p in T["permissions"]]
ERROR_CODES = T["errorCodes"]
SURFACE_KINDS = T["surfaceKinds"]
EVENTS = T["eventNames"]
KNOBS = [k["name"] for k in T["knobs"]]


def obj(props, required=(), extra=False, **kw):
    s = {"type": "object", "properties": props, "additionalProperties": extra}
    if required:
        s["required"] = list(required)
    s.update(kw)
    return s


def enum(*vals):
    return {"enum": list(vals)}


def text(lo, hi, blank_ok=False):
    s = {"type": "string", "minLength": lo, "maxLength": hi, "pattern": TEXT_PATTERN}
    if lo and not blank_ok:
        s = {"allOf": [s, {"pattern": NOT_BLANK}]}
    return s


def arr(items, lo=0, hi=None, unique=False):
    s = {"type": "array", "items": items}
    if lo:
        s["minItems"] = lo
    if hi is not None:
        s["maxItems"] = hi
    if unique:
        s["uniqueItems"] = True
    return s


def ref(defn):
    return {"$ref": f"#/$defs/{defn}"}


def schema(name, title, description, body, rust_only=()):
    s = {"$comment": SPDX, "$schema": DRAFT, "$id": BASE + name, "title": title, "description": description}
    if rust_only:
        s["x-rust-only"] = list(rust_only)
    s.update(body)
    return s


def write(name, s):
    (OUT / name).write_text(json.dumps(s, indent=2, ensure_ascii=True) + "\n")


HOST = {"type": "string", "maxLength": 253, "allOf": [{"pattern": HOSTNAME}, {"not": {"pattern": PRIVATE_HOST}}]}

# ------------------------------------------------------------------------------------------------
# Shapes from SPEC.md code blocks: `name {a, b?, c?:"x"|"y", d:[..]} -> result ; name2 …`
# ------------------------------------------------------------------------------------------------


def split_top(s, sep=","):
    out, depth, cur, quote = [], 0, "", False
    for ch in s:
        if ch == '"':
            quote = not quote
        if not quote:
            if ch in "{[(":
                depth += 1
            elif ch in "}])":
                depth -= 1
            elif ch == sep and depth == 0:
                out.append(cur)
                cur = ""
                continue
        cur += ch
    if cur.strip():
        out.append(cur)
    return [x.strip() for x in out]


def type_schema(t):
    """A loose schema for the type text after `:` (never stricter than the Rust validators)."""
    t = t.strip()
    if not t:
        return dict(NOT_NULL)
    nullable = t.endswith("|null")
    if nullable:
        t = t[: -len("|null")]
    if t.startswith('"') and t.endswith('"') and "|" in t:
        s = {"enum": [v.strip().strip('"') for v in t.split("|")]}
    elif t.startswith('"') and t.endswith('"'):
        s = dict(STR)  # a single quoted value is a placeholder such as "Namespace.Method"
    elif t == "bool":
        s = dict(BOOL)
    elif t == "string":
        s = dict(STR)
    elif t.startswith("["):
        s = {"type": "array"}
    elif t.startswith("{"):
        s = shape_schema(t)
    else:
        s = dict(NOT_NULL)
    return {"anyOf": [s, {"type": "null"}]} if nullable else s


def shape_schema(shape):
    """`{a, b?, c?:"x"|"y"}` → an object schema with exactly those member names (types loose)."""
    inner = shape.strip()
    assert inner.startswith("{") and inner.endswith("}"), shape
    inner = inner[1:-1].strip()
    if inner == "...":
        return {"type": "object"}
    if not inner:
        return obj({})
    props, required = {}, []
    for part in split_top(inner):
        name, _, t = part.partition(":")
        name = name.strip()
        opt = name.endswith("?")
        name = name.rstrip("?")
        if not re.fullmatch(r"[a-z_][A-Za-z0-9_]*", name):
            return {"type": "object"}  # a map such as {<key>: value} or {NAME: value}
        props[name] = type_schema(t)
        if not opt:
            required.append(name)
    return obj(props, required)


def code_block_after(marker):
    return SPEC[SPEC.index(marker):].split("```")[1]


def shapes(block):
    """name → (params shape, result text) from a code block of `name {…} -> result` entries."""
    out = {}
    for line in block.splitlines():
        line = re.split(r"\s{3,}\(", line)[0].strip()
        if not line:
            continue
        for entry in split_top(line, ";"):
            m = re.match(r"([A-Za-z0-9.]+)\s*(\{.*?\}(?:\s*\|\s*\{.*?\})?)?\s*(?:->\s*(.*))?$", entry.strip())
            if m:
                out[m.group(1)] = (m.group(2) or "{}", (m.group(3) or "").strip())
    return out


# ------------------------------------------------------------------------------------------------
# manifest.schema.json
# ------------------------------------------------------------------------------------------------


def asset(exts):
    return {"type": "string", "maxLength": 256, "allOf": [{"pattern": REL_PATH}, {"pattern": r"^assets/"}, {"pattern": r"\.(" + "|".join(exts) + r")$"}]}


def contribution(extra_props, required_extra, title_key="title"):
    props = {"id": {"type": "string", "pattern": CONTRIB_ID}, title_key: text(1, 64)}
    props.update(extra_props)
    return obj(props, ["id", title_key, *required_extra])


def manifest_schema():
    image = ["png", "jpg", "jpeg", "webp"]
    media_entry = {"anyOf": [HOST, enum(*T["mediaGroups"]["groups"].keys())]}
    network_entry = {"anyOf": [HOST, obj({"host": HOST, "reason": text(1, 120), "when": {"type": "string", "pattern": SETTING_KEY}}, ["host"])]}
    step = obj(
        {
            "text": text(1, 500),
            "command": {"type": "string", "minLength": 1, "maxLength": 1024, "pattern": PRINTABLE},
            "url": {"type": "string", "maxLength": 512, "allOf": [{"pattern": HTTPS_URL}, {"pattern": PRINTABLE}]},
            "sha256": {"type": "string", "pattern": HEX64},
        },
        ["text"],
        dependentRequired={"sha256": ["url"]},
    )
    instruction = obj({"id": {"type": "string", "pattern": CONTRIB_ID}, "title": text(1, 64), "admin": BOOL, "steps": arr(step, 1, 12)}, ["id", "title", "admin", "steps"])
    label = text(1, 64)
    key = {"type": "string", "pattern": SETTING_KEY}
    settings = {
        "oneOf": [
            obj({"key": key, "type": {"const": "toggle"}, "label": label, "default": BOOL}, ["key", "type", "label", "default"]),
            obj({"key": key, "type": {"const": "slider"}, "label": label, "min": NUM, "max": NUM, "step": {"type": "number", "exclusiveMinimum": 0}, "default": NUM},
                ["key", "type", "label", "min", "max", "step", "default"]),
            obj({"key": key, "type": {"const": "select"}, "label": label, "options": arr(obj({"value": text(1, 64, blank_ok=True), "label": label}, ["value", "label"]), 1, 64), "default": STR},
                ["key", "type", "label", "options", "default"]),
            obj({"key": key, "type": {"const": "text"}, "label": label, "default": text(0, 1024)}, ["key", "type", "label", "default"]),
        ]
    }
    var = obj({"name": {"enum": sorted(T["launchVars"]["vars"].keys())}, "values": {"type": "string", "maxLength": 256, "allOf": [{"pattern": r"^\^"}, {"pattern": r"\$$"}, {"pattern": PRINTABLE}]}}, ["name", "values"])
    contributes = obj(
        {
            "panels": arr(contribution({"icon": asset(image)}, []), 0, 8),
            "gamePageSections": arr(contribution({}, []), 0, 8),
            "storePageSections": arr(contribution({"position": enum("topLeft", "topCenter", "topRight", "bottomLeft", "bottomCenter", "bottomRight")}, []), 0, 8),
            "quickAccessTabs": arr(contribution({"icon": asset(image)}, []), 0, 8),
            "libraryContextMenu": arr(contribution({}, [], title_key="label"), 0, 8),
            "commands": arr(contribution({}, []), 0, 8),
            "looks": arr(contribution({"lut": asset(["cube"])}, ["lut"]), 0, 8),
            "instructions": arr(instruction, 0, 24),
            "background": BOOL,
            "routes": arr(contribution({"path": {"type": "string", "allOf": [{"pattern": r"^/[A-Za-z0-9/:._-]{1,127}$"},
                                                                             {"not": {"pattern": r"^/(?::|bathysphere(?:/|$))|/\.\.?(?:/|$)"}}]}}, ["path"]), 0, 8),
        }
    )
    action = obj({"id": {"type": "string", "pattern": CONTRIB_ID}, "title": text(1, 64), "type": {"type": "string", "pattern": r"^[a-z0-9]+(\.[a-z0-9-]+)+$"},
                  "params": {"type": "object", "additionalProperties": {"type": ["string", "number"]}}}, ["id", "title", "type", "params"])
    requires = [("network", "network"), ("launchOptions", "steam.apps.launchOptions"), ("homeRead", "fs.home.read"),
                ("envRead", "session.env.read"), ("userUnits", "systemd.user.read"), ("systemRead", "fs.system.read"), ("steamWrites", "steam.shim")]
    body = obj(
        {
            "$schema": STR,
            "manifestVersion": {"const": 1},
            "id": {"type": "string", "maxLength": 128, "pattern": PLUGIN_ID},
            "name": text(1, 64),
            "version": {"type": "string", "maxLength": 64, "pattern": SEMVER},
            "description": text(1, 300),
            "authors": arr(text(1, 64), 0, 16),
            "license": {"type": "string", "pattern": r"^[A-Za-z0-9.+:() -]{1,64}$"},
            "source": {"type": "string", "maxLength": 512, "pattern": SOURCE_URL},
            "api": {"type": "string", "minLength": 1, "maxLength": 64},
            "main": {"type": "string", "maxLength": 256, "allOf": [{"pattern": REL_PATH}, {"pattern": r"\.js$"}]},
            "icon": asset(image),
            "categories": arr({"type": "string", "pattern": CATEGORY}, 0, 8, unique=True),
            "contributes": contributes,
            "permissions": arr(enum(*PERMISSIONS), unique=True),
            "network": arr(network_entry, 0, 16),
            "media": obj({"images": arr(media_entry, 0, 16, unique=True), "video": arr(enum(*T["mediaGroups"]["groups"].keys()), 0, 16, unique=True)}),
            "events": arr(enum(*EVENTS), 0, 16, unique=True),
            "launchOptions": obj({"vars": arr(var, 0, 16), "args": arr(obj({"value": {"type": "string", "pattern": r"^-[A-Za-z0-9_.=-]{1,32}$"}}, ["value"]), 0, 8)},
                                 anyOf=[{"required": ["vars"], "properties": {"vars": {"minItems": 1}}}, {"required": ["args"], "properties": {"args": {"minItems": 1}}}]),
            "homeRead": arr({"type": "string", "maxLength": 256, "pattern": rf"^(?:\.config|\.cache|\.local/share)/{SEG}(?:/{SEG})*$"}, 0, 8, unique=True),
            "envRead": arr({"type": "string", "pattern": r"^[A-Z_][A-Z0-9_]{0,63}$"}, 0, 16, unique=True),
            "userUnits": arr({"type": "string", "pattern": r"^[A-Za-z0-9:_.@-]{1,240}\.(service|socket|timer|path|target|mount)$"}, 0, 16, unique=True),
            "systemRead": arr({"type": "string", "maxLength": 256, "pattern": rf"^(?:/proc/cmdline|/(?:etc|usr/share|var/lib|run)/{SEG}(?:/{SEG})*)$"}, 0, 8, unique=True),
            "backend": {"type": "string", "maxLength": 256, "allOf": [{"pattern": REL_PATH}, {"pattern": r"\.py$"}]},
            "programs": arr({"type": "string", "maxLength": 256, "pattern": rf"^(?:/usr/bin|bin)/{SEG}(?:/{SEG})*$"}, 0, 16, unique=True),
            "actions": arr(action, 0, 16),
            "steamWrites": arr(obj({"method": {"type": "string", "pattern": STEAM_METHOD}, "background": BOOL}, ["method"]), 0, 32),
            "upstream": obj({"repo": {"type": "string", "maxLength": 512, "pattern": SOURCE_URL}, "commit": {"type": "string", "pattern": r"^[0-9a-f]{40}$"}}, ["repo", "commit"]),
            "look": enum("bathysphere", "elements"),
            "settings": arr(settings, 0, 32),
            "tier": {"const": "sandboxed"},
        },
        ["manifestVersion", "id", "name", "version", "description", "api"],
    )
    body["allOf"] = [
        {"if": {"required": [field], "properties": {field: {"minItems": 1}} if field != "launchOptions" else {}},
         "then": {"required": ["permissions"], "properties": {"permissions": {"contains": {"const": perm}}}}}
        for field, perm in requires
    ] + [{"if": {"required": ["programs"], "properties": {"programs": {"minItems": 1}}}, "then": {"required": ["backend"]}}]
    return schema(
        "manifest.schema.json",
        "Bathysphere plugin manifest (manifestVersion 1, host API 1.2)",
        "manifest.json of a .bpk package, SPEC.md §3.2.",
        body,
        rust_only=[
            "api range includes host API 1.2.0 (else `incompatible`); with Phase D fields it excludes 1.1.0 (else `dependency`)",
            "name and each author, after NFKC and case folding and as UTS #39 skeletons (look-alikes), contain neither `bathysphere` nor `valve` and are not `steam`; neither mixes scripts outside UTS #39's Highly Restrictive profile",
            "no member name appears twice in one object; the id is not io.github.featherwolf.bathysphere or below it",
            "contribution and action ids unique per kind; setting keys, select values, network hosts, launch var names and args, steamWrites methods and route paths unique",
            "steamWrites methods are writes (neither a read by the §7.2 name rule nor `Register*`) and not on the §7.2 never-list (bathys_proto::callable::method_never)",
            "network entries plus distinct non-group media hosts number at most 16; a media hostname needs `network`; `video` only `@steam-media`",
            "`when` names a toggle setting, and its host is in no media group the manifest uses; every `events` name's permission is requested; scoped permissions require their fields",
            "launchOptions `values` compile as Rust regex under a 1 MiB size limit; homeRead/systemRead denylists and secret segments; envRead name rules",
            "instruction commands: the admin rule (admin words, system-wide flatpak, systemctl/systemd-run/busctl without --user, machinectl shell, system-bus tools, command words built by expansion) needs `admin: true`",
            "slider min < max and min <= default <= max; select default is one of the values",
            "`contributes.themes` is reserved (refused); manifest at most 256 KiB; referenced files exist (pack/install)",
        ],
    )


# ------------------------------------------------------------------------------------------------
# ui-tree.schema.json (from the Rust prop table) and richtext-doc.schema.json
# ------------------------------------------------------------------------------------------------

PROP_KINDS = {
    "Str": {"type": "string", "maxLength": T["ui"]["maxStringBytes"]},
    "Bool": BOOL,
    "Handler": {"type": "string", "pattern": HANDLER},
    "Number": NUM,
    "Step": {"type": "number", "exclusiveMinimum": 0},
    "Gap": {"type": "integer", "minimum": 0, "maximum": 4},
    "Chunk": {"type": "integer", "minimum": 0},
    "Dimension": NUM,
    "ProgressValue": {"anyOf": [{"type": "number", "minimum": 0, "maximum": 1}, {"type": "null"}]},
    "ImageSrc": {"type": "string", "pattern": r"^(?:asset:|data:image/(?:png|jpeg|webp);base64,|https://|data-sha256:)"},
    "Icon": {"anyOf": [{"enum": T["icons"]}, {"type": "string", "pattern": r"^asset:"}]},
    "Aspect": NOT_NULL,
    "Date": NUM,
    "Options": {"type": "array", "items": {"type": "object"}},
    "Notches": {"type": "array"},
    "Tabs": {"type": "array", "items": {"type": "object"}},
    "Details": {"type": "object"},
    "Actions": {"type": "object"},
    "InstructionId": {"type": "string", "pattern": CONTRIB_ID},
    "Steps": {"type": "array", "items": {"type": "integer", "minimum": 0}},
    "SettingKey": {"type": "string", "pattern": SETTING_KEY},
    "VideoSources": {"type": "array", "items": {"type": "object"}},
    "HttpsUrl": {"type": "string", "pattern": HTTPS_URL},
    "Html": STR,
    "GalleryItems": {"type": "array", "items": {"type": "object"}},
    "ChipOptions": {"type": "array", "items": {"type": "object"}},
    "TagItems": {"type": "array"},
}


def prop_schema(p):
    k = p["kind"]
    if k == "chars":
        return {"type": "string", "minLength": p["min"], "maxLength": p["max"]}
    if k == "enum":
        return {"enum": p["values"]}
    if k == "int":
        return {"type": "integer", "minimum": p["min"], "maximum": p["max"]}
    return PROP_KINDS.get(k, NOT_NULL)


def ui_tree_schema():
    defs = {}
    for n in T["nodes"]:
        props = {"type": {"const": n["type"]}, "key": {"type": "string", "maxLength": T["ui"]["maxStringBytes"]}}
        required = ["type"]
        for p in n["props"]:
            props[p["name"]] = prop_schema(p)
            if p["required"]:
                required.append(p["name"])
        if n["children"]:
            props["children"] = {"type": "array", "items": {"allOf": [ref("node"), {"not": {"properties": {"type": {"const": "panel"}}, "required": ["type"]}}]}}
        else:
            props["children"] = {"type": "array", "maxItems": 0}  # an empty list on a leaf is accepted
        if n["requiresKey"]:
            required.append("key")
        defs[n["type"]] = obj(props, required)
    defs["node"] = {
        "type": "object",
        "required": ["type"],
        "properties": {"type": {"enum": [n["type"] for n in T["nodes"]]}},
        "allOf": [{"if": {"properties": {"type": {"const": n["type"]}}}, "then": ref(n["type"])} for n in T["nodes"]],
    }
    ui = T["ui"]
    return schema(
        "ui-tree.schema.json",
        "Bathysphere UI tree (host API 1.2)",
        "A plugin UI tree, SPEC.md §6. The root of a surface or modal tree is a `panel`; an element tree's (§6.8) is "
        "`elements`.",
        {"$defs": defs, "anyOf": [{"allOf": [ref("node"), {"properties": {"type": {"const": "panel"}}}]},
                                  obj({"type": {"const": "elements"}, "children": {"type": "array"}}, ["type", "children"])]},
        rust_only=[
            "an element tree's nodes, limits and drops are bathys-proto's (`ui::elements`, §6.8)",
            f"at most {ui['maxNodes']} nodes, depth {ui['maxDepth']}, {ui['maxHandlers']} handlers; strings at most {ui['maxStringBytes']} bytes; tree at most {ui['maxTreeBytes']} bytes (more with richText)",
            "handler ids, keys and tab ids unique; select, tabs and chips values one of their options; slider and progress ranges",
            "no control characters; image and video sources per §6.4 (hosts need the plugin's media context)",
            "richText `html` is sanitised by hostd; a delivered `doc` follows richtext-doc.schema.json",
            "per-prop shapes of details, actions, options, tabs, gallery items, chips, tags and steps; collapsible sections need `key`",
        ],
    )


def richtext_doc_schema():
    url = {"type": "string", "pattern": r"^https://"}
    flags = {f: {"const": True} for f in ["b", "i", "u", "strike", "sup", "sub", "code"]}
    inl = {"type": "array", "items": ref("inline")}
    inline = {
        "oneOf": [
            obj({"t": {"const": "text"}, "s": STR, **flags}, ["t", "s"]),
            obj({"t": {"const": "br"}}, ["t"]),
            obj({"t": {"const": "a"}, "href": url, "inl": inl}, ["t", "href", "inl"]),
            obj({"t": {"const": "img"}, "src": url, "alt": STR}, ["t", "src", "alt"]),
        ]
    }
    align = enum("left", "right", "center", "justify")
    dim = {"type": "string", "pattern": r"^[0-9]{1,4}%?$"}
    cell = obj({"th": BOOL, "inl": inl}, ["th", "inl"])
    block = {
        "oneOf": [
            obj({"t": {"const": "p"}, "align": align, "inl": inl}, ["t", "inl"]),
            obj({"t": {"const": "h"}, "level": {"type": "integer", "minimum": 1, "maximum": 3}, "align": align, "inl": inl}, ["t", "level", "inl"]),
            obj({"t": enum("ul", "ol"), "items": {"type": "array", "items": {"type": "array", "items": ref("block")}}}, ["t", "items"]),
            obj({"t": {"const": "quote"}, "blocks": {"type": "array", "items": ref("block")}}, ["t", "blocks"]),
            obj({"t": {"const": "pre"}, "text": STR}, ["t", "text"]),
            obj({"t": {"const": "hr"}}, ["t"]),
            obj({"t": {"const": "table"}, "rows": {"type": "array", "items": obj({"cells": {"type": "array", "items": cell}}, ["cells"])}}, ["t", "rows"]),
            obj({"t": {"const": "img"}, "src": url, "alt": STR, "w": dim, "h": dim, "align": align}, ["t", "src", "alt"]),
            obj({"t": {"const": "clip"}, "sources": {"type": "array", "minItems": 1, "items": obj({"url": url, "type": {"type": "string", "maxLength": 128}}, ["url"])}, "poster": url, "align": align}, ["t", "sources"]),
        ]
    }
    rt = T["richtext"]
    body = {"$defs": {"inline": inline, "block": block}}
    body.update(obj({"v": {"const": rt["version"]}, "blocks": {"type": "array", "items": ref("block")}}, ["v", "blocks"]))
    return schema(
        "richtext-doc.schema.json",
        "Bathysphere sanitised rich-text document (bathysphere.richtext-doc/1)",
        "The `doc` hostd delivers for a richText node after sanitising (SPEC.md §6.4). Renderers draw only this.",
        body,
        rust_only=[
            f"at most {rt['maxDocNodes']} nodes, {rt['maxDocImages']} images, {rt['maxDocClips']} clips, nesting {rt['maxNesting']}, {rt['maxDocBytes']} bytes",
            "URLs are https with no userinfo, port 443 only and public hostnames (§6.4); no link inside a link",
        ],
    )


# ------------------------------------------------------------------------------------------------
# runtime-protocol.schema.json
# ------------------------------------------------------------------------------------------------


def outcome(base_props, required):
    err = obj({"code": enum(*ERROR_CODES), "message": STR}, ["code", "message"])
    return {
        "oneOf": [
            obj({**base_props, "ok": {"const": True}, "v": ANY}, [*required, "ok", "v"]),
            obj({**base_props, "ok": {"const": False}, "e": err}, [*required, "ok", "e"]),
        ]
    }


def runtime_protocol_schema():
    methods = shapes(code_block_after("### 5.3 Broker methods"))
    names = [m["name"] for m in T["methods"]]
    assert list(methods) == names, sorted(set(methods) ^ set(names))
    params = {n: shape_schema(p) for n, (p, _r) in methods.items()}
    params["storage.set"]["properties"]["value"] = ANY
    params["steam.apps.launchOptions.set"]["properties"]["vars"] = {"type": "object", "additionalProperties": {"type": ["string", "null"]}}
    backend_call = {"oneOf": [obj({"method": STR, "args": {"type": "array"}}, ["method"]), obj({"method": STR, "kwargs": {"type": "object"}}, ["method", "kwargs"])]}
    params["backend.call"] = backend_call
    sid = SAFE_INT
    tree = {"$ref": BASE + "ui-tree.schema.json"}
    part = obj({"t": {"const": "part"}, "id": sid, "data": {"type": "string", "maxLength": T["runtime"]["maxInlineBytes"]}}, ["t", "id", "data"])
    utc = {"utcOffsetMin": {"type": "integer", "minimum": -720, "maximum": 840},
           "utcOffsets": arr({"type": "array", "prefixItems": [{"type": "integer"}, {"type": "integer", "minimum": -720, "maximum": 840}],
                              "minItems": 2, "maxItems": 2}, 1, 32)}
    host_msgs = {
        "init": obj({"t": {"const": "init"}, "manifest": {"$ref": BASE + "manifest.schema.json"}, "api": {"const": T["hostApiVersion"]},
                     "locale": {"type": "string", "minLength": 1}, "steamLanguage": {"type": "string", "pattern": r"^[a-z]+$"},
                     "layers": obj({k: BOOL for k in ["l0", "l1", "l2", "l3"]}, ["l0", "l1", "l2", "l3"]), "settings": {"type": "object"},
                     "memoryLimitMb": {"type": "integer", "minimum": T["runtime"]["memoryLimitMb"]["min"], "maximum": T["runtime"]["memoryLimitMb"]["max"]},
                     **utc},
                    ["t", "manifest", "api", "locale", "layers", "settings"]),
        "result": outcome({"t": {"const": "result"}, "id": sid}, ["t", "id"]),
        "invoke": obj({"t": {"const": "invoke"}, "id": sid, "m": enum(*T["invokeMethods"]), "p": {"type": "object"}}, ["t", "id", "m"]),
        "timer": obj({"t": {"const": "timer"}, "id": sid}, ["t", "id"]),
        "shutdown": obj({"t": {"const": "shutdown"}}, ["t"]),
        "part": part,
        "zone": obj({"t": {"const": "zone"}, **utc}, ["t", "utcOffsetMin"]),
    }
    runtime_msgs = {
        "ready": obj({"t": {"const": "ready"}}, ["t"]),
        "call": dict(obj({"t": {"const": "call"}, "id": sid, "m": enum(*names), "p": ANY}, ["t", "id", "m"]),
                     allOf=[{"if": {"properties": {"m": {"const": n}}}, "then": {"properties": {"p": {"anyOf": [params[n], {"not": {"type": "object"}}]}}}} for n in names]),
        "reply": outcome({"t": {"const": "reply"}, "id": sid}, ["t", "id"]),
        "tree": {"oneOf": [
            obj({"t": {"const": "tree"}, "surface": enum(*SURFACE_KINDS), "id": STR, "inst": sid, "tree": tree}, ["t", "surface", "id", "inst", "tree"]),
            obj({"t": {"const": "tree"}, "surface": {"const": "modal"}, "id": {"type": "string", "pattern": MODAL_ID}, "tree": tree}, ["t", "surface", "id", "tree"]),
        ]},
        "timer.set": obj({"t": {"const": "timer.set"}, "id": sid, "ms": {"type": "integer", "minimum": 0, "maximum": 2147483647}}, ["t", "id", "ms"]),
        "timer.clear": obj({"t": {"const": "timer.clear"}, "id": sid}, ["t", "id"]),
        "log": obj({"t": {"const": "log"}, "level": enum("debug", "info", "warn", "error"), "msg": STR}, ["t", "level", "msg"]),
    }
    # The native backend's lines (Phase D, §5.5).
    to_backend = {
        "init": obj({"t": {"const": "init"}, "env": {"type": "object", "additionalProperties": STR}, "api_version": {"type": "integer", "minimum": 0},
                     "backend": STR, "programs": arr(STR), "actions": {"type": "object", "additionalProperties": arr(STR, 1)}},
                    ["t", "env", "backend", "programs", "actions"]),
        "result": ref("host.result"),
        "invoke": obj({"t": {"const": "invoke"}, "id": sid, "m": {"const": "decky.call"}, "p": backend_call}, ["t", "id", "m", "p"]),
        "shutdown": obj({"t": {"const": "shutdown"}, "uninstall": BOOL}, ["t"]),
    }
    from_backend = {
        "ready": ref("runtime.ready"),
        "call": ref("runtime.call"),
        "reply": ref("runtime.reply"),
        "part": ref("host.part"),
        "emit": obj({"t": {"const": "emit"}, "event": text(1, 256, blank_ok=True), "args": {"type": "array"}}, ["t", "event", "args"]),
    }
    defs = {f"host.{k}": v for k, v in host_msgs.items()}
    defs.update({f"runtime.{k}": v for k, v in runtime_msgs.items()})
    defs.update({f"toBackend.{k}": v for k, v in to_backend.items()})
    defs.update({f"fromBackend.{k}": v for k, v in from_backend.items()})
    defs["hostToRuntime"] = {"oneOf": [ref(f"host.{k}") for k in host_msgs]}
    defs["runtimeToHost"] = {"oneOf": [ref(f"runtime.{k}") for k in runtime_msgs]}
    defs["hostToBackend"] = {"oneOf": [ref(f"toBackend.{k}") for k in to_backend]}
    defs["backendToHost"] = {"oneOf": [ref(f"fromBackend.{k}") for k in from_backend]}
    defs["params"] = {"type": "object", "properties": params}
    return schema(
        "runtime-protocol.schema.json",
        "Bathysphere runtime protocol (host API 1.2)",
        "One line of the sandbox stdio protocol, SPEC.md §5.2. `$defs/hostToRuntime` and `$defs/runtimeToHost` are the two directions; "
        "`$defs/hostToBackend` and `$defs/backendToHost` those of a native backend (§5.5); "
        "`$defs/params/properties/<method>` is the params shape of one broker method (§5.3).",
        {"$defs": defs, "anyOf": [ref("hostToRuntime"), ref("runtimeToHost"), ref("hostToBackend"), ref("backendToHost")]},
        rust_only=[
            "a `call` whose `p` is not an object, or holds invalid params, is answered EINVAL (not a protocol violation)",
            "param value rules (ranges, paths, URLs, lengths, null rules) and result shapes are bathys-proto's (`rpc::broker`)",
            "ids unique per direction while pending; at most 1,000 active timers; lines at most 1 MiB, no lone surrogates",
            f"a line nests at most {T['runtime']['maxJsonDepth']} arrays and objects, the envelope included (deeper is a protocol violation)",
            "part `data` at most 768 KiB in UTF-8 bytes; emit args within the inline payload rule and nesting at most 126 levels; "
            "backend `env` exactly the §5.5 keys (bathys_proto::rpc::backend::BACKEND_ENV); action ids",
        ],
    )


# ------------------------------------------------------------------------------------------------
# hostd-api.schema.json
# ------------------------------------------------------------------------------------------------


def hostd_api_schema():
    names = [o["name"] for o in T["ops"]]
    ops = shapes(code_block_after("Ops:\n```"))
    assert list(ops) == names, sorted(set(ops) ^ set(names))
    params = {}
    for n, (p, _r) in ops.items():
        params[n] = shape_schema(p) if n != "install.start" else None
    params["install.start"] = {
        "oneOf": [
            obj({"source": {"const": "catalog"}, "id": {"type": "string", "pattern": PLUGIN_ID}, "version": STR}, ["source", "id"]),
            obj({"source": {"const": "file"}, "path": STR}, ["source", "path"]),
        ]
    }
    for n in ["surface.close", "ui.event", "ui.setting", "link.open"]:
        params[n]["required"] = [r for r in params[n]["required"] if r != "inst"]
    params["ui.event"]["properties"]["value"] = {"type": ["boolean", "number", "string", "object", "array"]}
    params["ui.event"]["properties"]["rev"] = SAFE_INT
    params["dialog.answer"]["properties"]["value"] = {"anyOf": [{"type": ["boolean", "null"]}, obj({"password": STR, "everyone": BOOL}, ["password", "everyone"])]}
    params["settings.set"]["properties"]["value"] = {"type": ["boolean", "number", "string", "null"]}
    params["plugin.settings.set"]["properties"]["value"] = ANY
    leased = [k["name"] for k in T["knobs"] if k["leased"]]
    for n in ["hardware.release", "hardware.takeControl", "hardware.lease.move"]:
        params[n]["properties"]["knob"] = enum(*leased)
    params["hardware.confirm.reset"]["properties"]["knob"] = enum(*[k["name"] for k in T["knobs"] if k["confirm"]])
    request = dict(obj({"id": SAFE_INT, "op": enum(*names), "p": ANY}, ["id", "op"]),
                   allOf=[{"if": {"properties": {"op": {"const": n}}}, "then": {"properties": {"p": {"anyOf": [params[n], {"not": {"type": "object"}}]}}}} for n in names])
    err = obj({"code": enum(*ERROR_CODES), "message": STR}, ["code", "message"])
    response = {"oneOf": [obj({"id": SAFE_INT, "ok": {"const": True}, "v": ANY}, ["id", "ok", "v"]), obj({"id": SAFE_INT, "ok": {"const": False}, "e": err}, ["id", "ok", "e"])]}
    para = SPEC[SPEC.index("Pushes: `surface.tree"):]
    para = para[: para.index("\n\n")]
    pushes = {}
    for span in para.split("`")[1::2]:
        if "{" in span:
            name, _, shape = span.partition(" ")
            pushes[name] = {"type": "object"} if "ConsentRequest" in shape else shape_schema(" ".join(shape.split()))
    assert list(pushes) == T["pushes"], (list(pushes), T["pushes"])
    pushes["toast"]["properties"]["durationMs"] = {"type": "integer", "minimum": 1000, "maximum": 10000}
    pushes["dialog.open"]["properties"]["knob"] = enum(*KNOBS)
    pushes["hardware.changed"]["properties"]["knob"] = enum(*KNOBS)
    pushes["surface.tree"]["required"] = [r for r in pushes["surface.tree"]["required"] if r != "inst"]
    for n in ["surface.tree", "modal.open"]:
        pushes[n]["properties"]["rev"] = SAFE_INT
    push = dict(obj({"ev": enum(*T["pushes"]), "p": {"type": "object"}}, ["ev", "p"]),
                allOf=[{"if": {"properties": {"ev": {"const": n}}}, "then": {"properties": {"p": s}}} for n, s in pushes.items()])
    return schema(
        "hostd-api.schema.json",
        "Bathysphere hostd WebSocket API (host API 1.2)",
        "Messages on hostd's WebSocket (`/api/ws`), SPEC.md §8.2: `$defs/request` (client → hostd), `$defs/response` and `$defs/push` (hostd → client).",
        {"$defs": {"request": request, "response": response, "push": push, "params": {"type": "object", "properties": params}},
         "anyOf": [ref("request"), ref("response"), ref("push")]},
        rust_only=[
            "access per client class (trusted, local, remote, unpaired) and connection-bound ops",
            "param value rules (dialog ids, modal ids, chords, consent flags, pairing codes, null rules) and result shapes are bathys-proto's (`api`)",
        ],
    )


# ------------------------------------------------------------------------------------------------
# catalog.schema.json
# ------------------------------------------------------------------------------------------------


def catalog_schema():
    source = {"anyOf": [HOST, {"type": "string", "pattern": r"^@[a-z0-9-]+$"}]}
    robustness = enum("outsideSteam", "stableApi", "mayPause")
    # Phase D: the manifest's `backend` (as a bool), `programs`, `actions`, `steamWrites`, `routes` and `upstream` (§9.1).
    fork = {"backend": BOOL, "programs": arr(STR), "actions": arr(obj({"id": STR, "title": STR, "type": STR, "params": {"type": "object"}}, ["id", "title", "type", "params"])),
            "steamWrites": arr(obj({"method": STR, "background": BOOL}, ["method"])),
            "routes": arr(obj({"id": STR, "title": STR, "path": STR}, ["id", "title", "path"])),
            "upstream": obj({"repo": STR, "commit": STR}, ["repo", "commit"])}
    version = obj(
        {"version": {"type": "string", "pattern": SEMVER}, "api": STR, "robustness": robustness, "permissions": arr(enum(*PERMISSIONS)),
         "network": arr(HOST), "media": obj({"images": arr(source), "video": arr(source)}), **fork},
        ["version", "api", "robustness"],
    )
    entry = obj({"id": {"type": "string", "pattern": PLUGIN_ID}, "name": STR, "description": STR, "authors": arr(STR), "categories": arr(STR), "icon": STR, "versions": arr(ref("version"), 1)},
                ["id", "name", "description", "versions"])
    provider = obj({"name": {"type": "string", "pattern": T["store"]["providerNamePattern"]}, "versions": STR, "reason": STR}, ["name", "versions", "reason"])
    revocations = obj({"revoked": arr(obj({"id": {"type": "string", "pattern": PLUGIN_ID}, "versions": STR, "reason": STR, "action": enum("disable", "uninstall")}, ["id", "versions", "reason", "action"])),
                       "providers": arr(provider)}, ["revoked"])
    target = obj(
        {
            "id": {"type": "string", "pattern": PLUGIN_ID}, "version": {"type": "string", "pattern": SEMVER}, "api": STR,
            "permissions": arr(enum(*PERMISSIONS)), "network": arr(HOST), "robustness": robustness, "layers": {"type": "array"}, **fork,
            "sourceCommit": {"type": "string", "pattern": r"^(?:[0-9a-f]{40}|[0-9a-f]{64})$"},
            "review": obj({"reportTarget": STR, "approvedBy": STR, "date": STR}, ["reportTarget", "approvedBy", "date"]),
            "rollout": obj({"percent": {"type": "integer", "minimum": 0, "maximum": 100}, "since": STR}, ["percent", "since"]),
        },
        ["id", "version", "api", "permissions", "network", "robustness", "layers", "sourceCommit", "review", "rollout"],
    )
    body = {"$defs": {"entry": entry, "version": version, "revocations": revocations, "targetCustom": target}}
    body.update(obj({"catalogVersion": {"const": 1}, "plugins": arr(ref("entry"))}, ["catalogVersion", "plugins"]))
    return schema(
        "catalog.schema.json",
        "Bathysphere catalog index (catalogVersion 1)",
        "targets/index/catalog.json, SPEC.md §9.1; `$defs/revocations` is revocations.json and `$defs/targetCustom` the custom metadata of a .bpk target.",
        body,
        rust_only=["ids unique; versions unique per plugin; revocation ranges parse as semver ranges; robustness matches layers"],
    )


# ------------------------------------------------------------------------------------------------
# Allowlists, shim, doctor
# ------------------------------------------------------------------------------------------------


def allowlist_schemas():
    c = T["callable"]
    # Phase D (§7.2): `kind`, the `plugins` it unblocks, and a write's or registration's `args` rules.
    arg = obj({"type": enum("integer", "number", "string", "boolean", "appid"), "enum": arr({"type": ["integer", "number", "string", "boolean"]}, 1, 64),
               "min": {"type": "number"}, "max": {"type": "number"}, "pattern": {"type": "string", "maxLength": 256, "allOf": [{"pattern": r"^\^"}, {"pattern": r"\$$"}]}}, ["type"])
    entry = obj({"reason": text(1, 500), "since": {"type": "string", "pattern": r"^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4}))?$"},
                 "permission": enum(*[p for p in PERMISSIONS if p != "steam.shim"]), "kind": enum("read", "write", "register"),
                 "plugins": arr({"type": "string", "pattern": r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$"}, 1, 128, unique=True), "args": arr(arg)},
                ["reason", "since", "permission", "kind", "plugins"])
    method = r"^[A-Za-z][A-Za-z0-9_]{0,127}\.[A-Za-z][A-Za-z0-9_]{0,127}$"
    member = r"^[A-Za-z_$][A-Za-z0-9_$]*(\.[A-Za-z_$][A-Za-z0-9_$]*){0,7}$"
    never = "(" + "|".join("".join(f"[{ch.lower()}{ch.upper()}]" for ch in w) for w in c["neverWords"]) + ")"
    callable_s = schema(
        "plugin-callable.schema.json",
        "Bathysphere plugin-callable allowlist (bathysphere.plugin-callable/1)",
        "crates/bathys-steam/plugin-callable.json, SPEC.md §7.2.",
        obj({
            "schema": {"const": c["schema"]},
            "methods": {"type": "object", "propertyNames": {"allOf": [{"pattern": method}, {"not": {"pattern": never}}]}, "additionalProperties": entry},
            "stores": {"type": "object", "propertyNames": {"enum": [s for s in c["coreStores"] if s != "securitystore"]},
                       "additionalProperties": {"type": "object", "minProperties": 1, "propertyNames": {"allOf": [{"pattern": member}, {"not": {"pattern": never}}]}, "additionalProperties": entry}},
        }, ["schema", "methods", "stores"]),
        rust_only=["never-listed namespaces, methods and prefixes (bathys_proto::callable::method_never); each kind's name rule, a store member a read, `args` for a write or registration only, one value rule per argument; contract membership with a known arity that `args` covers; shortcut data needs steam.shortcuts.read"],
    )
    vars_s = schema(
        "launch-vars.schema.json",
        "Bathysphere launch-variable allowlist (bathysphere.launch-vars/1)",
        "crates/bathys-steam/launch-vars.json, SPEC.md §3.2.",
        obj({"schema": {"const": "bathysphere.launch-vars/1"},
             "vars": {"type": "object", "propertyNames": {"pattern": r"^[A-Za-z_][A-Za-z0-9_]{0,63}$"},
                      "additionalProperties": obj({"reason": text(1, 200), "values": {"type": "string", "maxLength": 256, "allOf": [{"pattern": r"^\^"}, {"pattern": r"\$$"}]}}, ["reason"])}},
            ["schema", "vars"]),
        rust_only=["keys on the §3.2 CI denylist are refused; `values` compile as Rust regex"],
    )
    groups_s = schema(
        "media-groups.schema.json",
        "Bathysphere media groups (bathysphere.media-groups/1)",
        "$prefix/share/bathysphere/media-groups.json, SPEC.md §3.2.",
        obj({"schema": {"const": "bathysphere.media-groups/1"}, "groups": {"type": "object", "propertyNames": {"pattern": r"^@[a-z0-9-]+$"}, "additionalProperties": arr(HOST, 1, unique=True)}}, ["schema", "groups"]),
    )
    return callable_s, vars_s, groups_s


def shim_schema():
    sh = T["shim"]
    pid = {"type": "string", "pattern": PLUGIN_ID}
    arity = obj({"method": STR, "expected": {"type": "integer", "minimum": 0}, "actual": {"type": "integer", "minimum": 0}}, ["method", "expected", "actual"])
    op_params = {
        "hello": obj({"steamBuild": STR, "bundler": enum("webpack", "vite"), "contract": obj({"ok": BOOL, "missing": arr(STR), "arity": arr(arity, 0, sh["maxArityEntries"])}, ["ok", "missing", "arity"])}, ["steamBuild", "bundler", "contract"]),
        "shim.result": {"type": "object", "required": ["id", "ok"]},
        "shim.event": obj({"name": enum(*sh["events"]), "payload": {"type": "object"}}, ["name", "payload"]),
        "shim.callback": obj({"handles": arr(SAFE_INT), "args": arr(ANY)}, ["handles", "args"]),
        "l3.health": obj({"point": enum("resolver", "gamePage", "quickAccessTab", "contextMenu", "media", "route", "elements"), "ok": BOOL, "reason": STR}, ["point", "ok"]),
        "media.get": obj({"plugin": pid, "url": STR}, ["plugin", "url"]),
        "plugin.instructions": obj({"plugin": pid}, ["plugin"]),
        "ui.layout": obj({"plugin": pid, "surface": enum(*T["surfaces"]), "id": STR, "inst": SAFE_INT, "view": obj({"w": NUM, "h": NUM}, ["w", "h"]),
                          "boxes": {"type": "object", "maxProperties": 2000, "additionalProperties": arr(NUM, 8, 8)}, "layer": {"type": ["string", "null"]}},
                         ["plugin", "surface", "id", "view", "boxes", "layer"]),
        "ui.paint": obj({"plugin": pid, "surface": enum(*T["surfaces"]), "id": STR, "inst": SAFE_INT,
                         "drops": arr(obj({"kind": enum("blend", "blurFilter", "layer3d", "filter", "blurRadius", "shadows", "dashesStroke",
                                                        "dashesMount", "textShadow", "area", "reused"),
                                           "n": {"type": "integer", "minimum": 0, "maximum": 4294967295}}, ["kind", "n"]), 0, 11),
                         "slowMs": {"type": "integer", "minimum": 0, "maximum": 4294967295}},
                        ["plugin", "surface", "id", "drops"]),
    }
    for o in ["surface.open", "surface.close", "ui.event", "ui.setting", "link.open", "menu.run", "dialog.answer", "copy.done"]:
        op_params[o] = {"$ref": BASE + f"hostd-api.schema.json#/$defs/params/properties/{o}"}
    message = dict(obj({"nonce": {"type": "string", "pattern": HEX64}, "id": SAFE_INT, "op": enum(*sh["ops"]), "p": {"type": "object"}}, ["nonce", "op"]),
                   allOf=[{"if": {"properties": {"op": {"const": o}}}, "then": {"properties": {"p": op_params[o]}}} for o in sh["ops"]])
    mount = obj({"plugin": pid, "pluginName": STR, "point": enum("gamePage", "quickAccessTab", "contextMenu", "route"), "id": STR, "title": STR, "icon": {"type": "string", "pattern": r"^asset:"}},
                ["plugin", "pluginName", "point", "id", "title"])
    push_params = {
        "shim.call": obj({"id": SAFE_INT, "method": STR, "args": arr(ANY, 0, 16)}, ["id", "method", "args"]),
        "shim.store": obj({"id": SAFE_INT, "store": STR, "path": STR}, ["id", "store", "path"]),
        "shim.internal": obj({"id": SAFE_INT, "op": enum("launchOptions.get", "launchOptions.set", "app.name", "app.artworkChanged"), "appid": APPID, "text": STR}, ["id", "op", "appid"]),
        "shim.register": obj({"id": SAFE_INT, "handle": SAFE_INT, "method": STR, "args": arr(ANY)}, ["id", "handle", "method", "args"]),
        "shim.unregister": obj({"id": SAFE_INT, "handle": SAFE_INT}, ["id", "handle"]),
        "l3.mounts": obj({"points": arr(mount)}, ["points"]),
        "styles": obj({"plugin": pid, "sheets": arr(STR)}, ["plugin", "sheets"]),
        "ref": obj({"plugin": pid, "surface": enum(*T["surfaces"]), "id": STR, "inst": SAFE_INT, "key": STR,
                    "op": enum("focus", "blur", "scrollIntoView", "scrollTo", "scrollBy", "play", "pause", "showPopover", "hidePopover",
                               "requestFullscreen", "exitFullscreen"),
                    "args": {"type": "object"}, "noActivation": {"const": True}}, ["plugin", "surface", "id", "key", "op"]),
    }
    push = dict(obj({"ev": enum(*sh["pushes"]), "p": {"type": "object"}}, ["ev", "p"]),
                allOf=[{"if": {"properties": {"ev": {"const": p}}}, "then": {"properties": {"p": s}}} for p, s in push_params.items()])
    return schema(
        "shim-protocol.schema.json",
        "Bathysphere shim CDP messages (host API 1.2)",
        "SPEC.md §7.1: `$defs/message` is one `Runtime.bindingCalled` payload (shim → hostd), `$defs/push` a host push carried by `Runtime.callFunctionOn` "
        "(pushes shared with §8.2 follow hostd-api.schema.json `$defs/push`).",
        {"$defs": {"message": message, "push": push}, "anyOf": [ref("message"), ref("push")]},
        rust_only=["acceptance against the latest l3.mounts and the current injection's instances; media.get URL classes; payloads at most 1 MiB"],
    )


def doctor_schemas():
    d = T["doctor"]
    opt_str = {"type": ["string", "null"]}
    kit_version = {"type": "string", "pattern": VERSION3}
    device = obj(
        {
            "dmi": obj({"vendor": opt_str, "product": opt_str, "board": opt_str}, ["vendor", "product", "board"]),
            "os": obj({"id": opt_str, "versionId": opt_str, "buildId": opt_str, "variantId": opt_str}, ["id", "versionId", "buildId", "variantId"]),
            "kernel": STR,
            "packages": {"type": "object", "additionalProperties": STR},
            "steam": obj({"clientBuild": opt_str, "bundler": {"enum": ["webpack", "vite", None]}}, ["clientBuild", "bundler"]),
            "decky": BOOL,
            "display": obj({"width": {"type": ["integer", "null"], "minimum": 0}, "height": {"type": ["integer", "null"], "minimum": 0}}, ["width", "height"]),
        },
        ["dmi", "os", "kernel", "packages", "steam", "decky", "display"],
    )
    report = schema(
        "doctor-report.schema.json",
        "Bathysphere doctor report (bathys-doctor-report/1)",
        "report.json inside a doctor report archive, SPEC.md §10.1.",
        obj(
            {
                "schema": {"const": d["reportSchema"]},
                "kit": obj({"version": kit_version, "commit": {"anyOf": [{"type": "string", "pattern": r"^[0-9a-f]{7,40}$"}, {"type": "null"}]}}, ["version", "commit"]),
                "tester": obj({"profile": {"type": "string", "pattern": ID}, "alias": {"type": "string", "pattern": ID}}, ["profile", "alias"]),
                "consent": {"type": "object", "additionalProperties": BOOL},
                "device": device,
                "runs": arr(obj({"id": STR, "mode": enum("gamemode", "desktop")}, ["id", "mode"])),
                "results": arr(obj({"id": STR, "run": STR, "status": enum(*d["statuses"]), "expected": STR, "observed": STR, "data": ANY, "ms": {"type": "integer", "minimum": 0}},
                                   ["id", "run", "status", "expected", "observed", "data", "ms"])),
                "answers": arr(obj({"step": STR, "answer": STR, "note": {"type": "string", "maxLength": 1000}, "at": {"type": "string", "pattern": UTC_TIME}}, ["step", "answer", "note", "at"])),
                "measurements": arr(obj({"id": STR, "file": {"type": "string", "pattern": REL_PATH}, "p50": NUM, "p95": NUM, "p99": NUM, "unit": STR}, ["id", "file", "p50", "p95", "p99", "unit"])),
            },
            ["schema", "kit", "tester", "consent", "device", "runs", "results", "answers", "measurements"],
        ),
        rust_only=["results name known runs; p50 <= p95 <= p99; no SteamID64, MAC, UUID, IP other than 127.0.0.1/0.0.0.0, home paths, or appids without includeGameNames (bathys_proto::doctor::privacy_issues)"],
    )
    option = obj({"value": {"type": "string", "pattern": ID}, "label": text(1, 40)}, ["value", "label"])
    step = obj({"id": {"type": "string", "pattern": r"^[A-Za-z0-9._-]{1,64}$"}, "say": text(1, 1000), "options": arr(option, 1, 8)}, ["id", "say", "options"])
    item = obj(
        {"id": {"type": "string", "pattern": ID}, "question": text(1, 500), "kind": enum("auto", "guided", "auto+guided", "excluded"),
         "profiles": arr({"type": "string", "pattern": ID}), "consent": arr({"type": "string", "pattern": ID}), "steps": arr(step), "pass": STR,
         "minutes": {"type": "integer", "minimum": 0}, "probe": ANY},
        ["id", "question", "kind", "profiles", "consent"],
    )
    flag = obj({"id": {"type": "string", "pattern": ID}, "title": text(1, 200), "default": BOOL, "undo": STR}, ["id", "title", "default"])
    checklist = schema(
        "tester-checklist.schema.json",
        "Bathysphere tester checklist (bathys-tester-checklist/1)",
        "The device-test checklist, the source of truth for the probe kits and `bathys doctor` (SPEC.md §10, §10.1).",
        obj(
            {
                "schema": {"const": d["checklistSchema"]},
                "kitVersion": kit_version,
                "consentFlags": {"allOf": [arr(flag)] + [{"contains": {"type": "object", "properties": {"id": {"const": f}}, "required": ["id"]}} for f in d["requiredConsentFlags"]]},
                "profiles": {"type": "object", "required": d["kits"], "additionalProperties": obj({"title": text(1, 200), "minutes": {"type": "integer", "minimum": 0}}, ["title"])},
                "items": arr(item),
            },
            ["schema", "kitVersion", "consentFlags", "profiles", "items"],
        ),
        rust_only=["ids unique (items, steps, flags, option values per step); referenced profiles and consent flags exist; guided kinds have steps, others none"],
    )
    return report, checklist


def main():
    out = {
        "manifest.schema.json": manifest_schema(),
        "ui-tree.schema.json": ui_tree_schema(),
        "richtext-doc.schema.json": richtext_doc_schema(),
        "runtime-protocol.schema.json": runtime_protocol_schema(),
        "hostd-api.schema.json": hostd_api_schema(),
        "catalog.schema.json": catalog_schema(),
        "shim-protocol.schema.json": shim_schema(),
    }
    out["plugin-callable.schema.json"], out["launch-vars.schema.json"], out["media-groups.schema.json"] = allowlist_schemas()
    out["doctor-report.schema.json"], out["tester-checklist.schema.json"] = doctor_schemas()
    for name, s in out.items():
        write(name, s)
    print(f"wrote {len(out)} schemas to {OUT}")


if __name__ == "__main__":
    main()
