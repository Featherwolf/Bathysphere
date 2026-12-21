# SPDX-License-Identifier: MIT
"""Generate the fixtures under schemas/fixtures/ (host API 1.2):

- manifests/{valid,invalid}/*.json and manifests/expectations.json (pointer + issue kind),
- ui-trees/{valid,invalid}/*.json and ui-trees/expectations.json (pointer + error code),
- richtext/{valid,invalid}/*.json (sanitised `doc` shapes, §6.4),
- launch-options/cases.json (parser and rewriter cases, §5.3, OXP3Deck's `launchopts` cases included),
- instructions/cases.json (hostd's admin check and runsCode flag for instruction commands, §3.2),
- doctor/{report,checklist}.json (one valid report and checklist, §10.1),
- allowlists/{plugin-callable,launch-vars,media-groups}.json (the v1.1 host lists from proto-tables.json: the
  compiled-in crates/bathys-steam/plugin-callable.json, bathys-proto's V1_1_LAUNCH_VARS and media groups).

ui-trees/sdk-generated/ and broker/sdk-calls.json belong to packages/sdk and are left alone; broker/results.json
is hand-maintained. Expectations state what bathys-proto reports; `schemaSkip` names the Rust-only rule a
fixture breaks, so the JSON Schema may accept it (the Rust validator is authoritative there).

Usage: python3 -I schemas/gen/gen_fixtures.py [OUT_DIR] (default: schemas/fixtures).
"""
import copy
import json
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE.parent / "fixtures"
SPEC = (HERE.parent.parent / "docs/spec/SPEC.md").read_text()
T = json.loads((HERE / "proto-tables.json").read_text())
SPDX = "SPDX-License-Identifier: MIT"


def dump(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def reset(d):
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)


# ------------------------------------------------------------------------------------------------
# Manifests
# ------------------------------------------------------------------------------------------------

section = SPEC[SPEC.index("### 3.2 manifest.json (v1)"):]
spec_example = json.loads(section.split("```json")[1].split("```")[0])

MIN = {"manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.0.0", "description": "Keep notes per game.", "api": "^1.1"}


def m(**kw):
    v = copy.deepcopy(MIN)
    for k, x in kw.items():
        v[k] = x
    return v


def hosts(n, prefix="h"):
    return [f"{prefix}{i}.example.com" for i in range(n)]


STEP = {"text": "In Desktop Mode, open Konsole and run:", "command": "upower --dump"}
SETTINGS = [
    {"key": "sync", "type": "toggle", "label": "Sync", "default": False},
    {"key": "size", "type": "slider", "label": "Size", "min": 10, "max": 24, "step": 1, "default": 14},
    {"key": "mode", "type": "select", "label": "Mode", "options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}], "default": "a"},
    {"key": "name", "type": "text", "label": "Name", "default": ""},
]

VALID_MANIFESTS = {
    "spec-example": spec_example,
    "minimal": MIN,
    "prerelease-version": m(version="2.0.0-beta.1+build.7", api=">=1.1, <2"),
    "all-setting-types": m(settings=SETTINGS),
    "network-objects": m(permissions=["network"], network=["api.example.com", {"host": "sync.example.com", "reason": "Sync notes", "when": "sync"}], settings=SETTINGS[:1]),
    "media-groups-only": m(media={"images": ["@steam-media"], "video": ["@steam-media"]}),
    "media-host-gated-by-when": m(permissions=["network"], network=[{"host": "img.example.com", "reason": "Cover art", "when": "sync"}],
                                  media={"images": ["img.example.com", "@steam-media"]}, settings=SETTINGS[:1]),
    "media-hosts": m(permissions=["network"], network=hosts(10), media={"images": ["@steam-media", *hosts(6), "cdn.example.org"][:7]}),
    "events": m(permissions=["steam.apps.read", "system.info"], events=["app.started", "gamePage.opened", "battery.changed", "hardware.changed", "session.resume"]),
    "launch-options": m(permissions=["steam.apps.launchOptions"], launchOptions={"vars": [{"name": "XESS", "values": "^(0|1)$"}, {"name": "force_vk_vendor", "values": "^-1$"}], "args": [{"value": "-dx12"}]}),
    "scoped-reads": m(
        permissions=["fs.home.read", "session.env.read", "systemd.user.read", "fs.system.read"],
        homeRead=[".config/environment.d/50-xess-xmx.conf", ".cache/xess-xmx/driver-status"],
        envRead=["VK_DRIVER_FILES"],
        userUnits=["xess-xmx-check.service"],
        systemRead=["/var/lib/oxp3-tool/status.json", "/proc/cmdline"],
    ),
    "instructions": m(contributes={"instructions": [
        {"id": "battery-report", "title": "Battery health report", "admin": False, "steps": [STEP]},
        {"id": "install-tool", "title": "Install the tool", "admin": True, "steps": [
            {"text": "Download it:", "url": "https://example.com/tool.tar.gz", "sha256": "a" * 64},
            {"text": "Install it:", "command": "sudo pacman -U tool.pkg.tar.zst"},
        ]},
    ]}),
    "hardware-permissions": m(permissions=["system.performance", "system.power.advanced", "system.battery", "system.fan", "system.profiles", "system.sensors"]),
    "all-contributions": m(icon="assets/icon.png", contributes={
        "panels": [{"id": "main", "title": "Main", "icon": "assets/icon.png"}],
        "gamePageSections": [{"id": "notes", "title": "Notes"}],
        "quickAccessTabs": [{"id": "qam", "title": "Notes", "icon": "assets/qam.webp"}],
        "libraryContextMenu": [{"id": "open", "label": "Notes…"}],
        "commands": [{"id": "toggle", "title": "Toggle"}],
        "looks": [{"id": "warm", "title": "Warm", "lut": "assets/warm.cube"}],
        "background": True,
    }),
    "limits-max": m(
        name="N" * 64,
        description="d" * 300,
        authors=[f"a{i}" for i in range(16)],
        categories=[f"c{i}" for i in range(8)],
        permissions=["network"],
        network=hosts(16),
        contributes={"panels": [{"id": f"p{i}", "title": "P"} for i in range(8)]},
        settings=[{"key": f"k{i}", "type": "toggle", "label": "K", "default": True} for i in range(32)],
    ),
    "unicode-text": m(name="Notizen für Spiele ☕", description="多言語 — заметки"),
    "steam-in-name": m(name="Steam Notes"),
    # An author is reserved by the word `Valve`, not by a surname that contains it, and each word of
    # an author keeps to one script.
    "authors-surnames-and-scripts": m(authors=["Carlos Valverde", "Naveen Valvekar", "\u0418\u0432\u0430\u043d Petrov"]),
    "phase-d": m(api="^1.2", backend="main.py", programs=["/usr/bin/ffprobe", "bin/hrir-convert"],
                 actions=[{"id": "ntp-on", "title": "Set the clock automatically", "type": "time.ntp-on", "params": {}}],
                 permissions=["steam.shim"], steamWrites=[{"method": "Apps.SetAppResolutionOverride", "background": True}],
                 upstream={"repo": "https://github.com/alice/notes-decky", "commit": "0123456789abcdef0123456789abcdef01234567"},
                 contributes={"routes": [{"id": "big", "title": "Big view", "path": "/notes/:appid"}],
                              "storePageSections": [{"id": "badge", "title": "Badge", "position": "topRight"}, {"id": "times", "title": "Times"}]}),
}

D = {"api": "^1.2"}

INVALID_MANIFESTS = []


def bad(name, manifest, pointer, kind, skip=None):
    INVALID_MANIFESTS.append((name, manifest, pointer, kind, skip))


no_id = copy.deepcopy(MIN)
del no_id["id"]
bad("not-an-object", [MIN], "", "type")
bad("missing-id", no_id, "/id", "required")
bad("unknown-top-level-field", m(extra=1), "/extra", "unknown-field")
bad("manifest-version-2", m(manifestVersion=2), "/manifestVersion", "enum")
bad("id-not-reverse-dns", m(id="notes"), "/id", "pattern")
bad("name-lookalike-reserved", m(name="B\u0430thysphere Tools"), "/name", "forbidden", "UTS #39 skeletons are Rust-only")
bad("name-mixed-scripts", m(name="Notes \u0437\u0430\u043c\u0435\u0442\u043a\u0438"), "/name", "forbidden", "the Highly Restrictive profile is Rust-only")
bad("author-reserved", m(authors=["Valve Corporation"]), "/authors/0", "forbidden", "the reserved-name rule is Rust-only")
bad("author-reserved-camel-case", m(authors=["ValveSoftware"]), "/authors/0", "forbidden", "the reserved-name rule is Rust-only")
bad("author-word-mixes-scripts", m(authors=["\u0418\u0432\u0430\u043d P\u0435trov"]), "/authors/0", "forbidden", "the Highly Restrictive profile is Rust-only")
bad("id-reserved-for-the-host", m(id="io.github.featherwolf.bathysphere.home"), "/id", "forbidden", "reserved ids are Rust-only")
bad("version-not-semver", m(version="1.0"), "/version", "semver")
bad("api-excludes-1-1", m(api="~1.0"), "/api", "incompatible", "the schema cannot evaluate semver ranges")
bad("name-blank", m(name="   "), "/name", "pattern")
bad("name-too-long", m(name="N" * 65), "/name", "length")
bad("name-control-char", m(name="a\u200bb"), "/name", "pattern")
bad("name-reserved", m(name="Bathysphere Tools"), "/name", "forbidden", "NFKC and case folding are Rust-only")
bad("name-fullwidth-steam", m(name="ｓｔｅａｍ"), "/name", "forbidden", "NFKC and case folding are Rust-only")
bad("themes-reserved", m(contributes={"themes": []}), "/contributes/themes", "reserved")
bad("network-without-permission", m(network=["api.example.com"]), "/network", "dependency")
bad("network-ip-literal", m(permissions=["network"], network=["10.0.0.1"]), "/network/0", "pattern")
bad("network-local-name", m(permissions=["network"], network=["nas.local"]), "/network/0", "pattern")
bad("network-duplicate-host", m(permissions=["network"], network=["a.example.com", {"host": "a.example.com"}]), "/network/1/host", "duplicate", "uniqueness by host is Rust-only")
bad("network-when-not-a-toggle", m(permissions=["network"], network=[{"host": "a.example.com", "when": "nope"}]), "/network/0/when", "dependency", "setting references are Rust-only")
bad("network-plus-media-over-16", m(permissions=["network"], network=hosts(10), media={"images": hosts(7, "m")}), "/media", "too-many", "the combined count is Rust-only")
bad("media-host-without-network", m(media={"images": ["cdn.example.com"]}), "/media/images/0", "dependency", "the media permission rule is Rust-only")
bad("media-video-host", m(permissions=["network"], media={"video": ["cdn.example.com"]}), "/media/video/0", "enum")
bad("event-without-permission", m(events=["app.started"]), "/events/0", "dependency", "event permissions are Rust-only")
bad("event-host-internal", m(permissions=["steam.apps.read"], events=["steam.suspend"]), "/events/0", "enum")
bad("launch-options-without-permission", m(launchOptions={"args": [{"value": "-dx12"}]}), "/launchOptions", "dependency")
bad("launch-permission-without-field", m(permissions=["steam.apps.launchOptions"]), "/permissions/0", "dependency", "permission-requires-field is Rust-only")
bad("launch-var-not-allowlisted", m(permissions=["steam.apps.launchOptions"], launchOptions={"vars": [{"name": "LD_PRELOAD", "values": "^x$"}]}), "/launchOptions/vars/0/name", "enum")
bad("launch-values-unanchored", m(permissions=["steam.apps.launchOptions"], launchOptions={"vars": [{"name": "XESS", "values": "(0|1)"}]}), "/launchOptions/vars/0/values", "pattern")
bad("launch-values-too-big", m(permissions=["steam.apps.launchOptions"], launchOptions={"vars": [{"name": "XESS", "values": "^(a{1000}){1000}$"}]}), "/launchOptions/vars/0/values", "pattern", "regex size limits are Rust-only")
bad("launch-arg-bad", m(permissions=["steam.apps.launchOptions"], launchOptions={"args": [{"value": "dx12"}]}), "/launchOptions/args/0/value", "pattern")
bad("home-read-ssh", m(permissions=["fs.home.read"], homeRead=[".ssh/id_rsa"]), "/homeRead/0", "pattern")
bad("home-read-denylisted", m(permissions=["fs.home.read"], homeRead=[".config/bathysphere/state.json"]), "/homeRead/0", "forbidden", "the denylist is Rust-only")
bad("home-read-secret-segment", m(permissions=["fs.home.read"], homeRead=[".config/app/token.json"]), "/homeRead/0", "forbidden", "secret-segment matching is Rust-only")
bad("env-read-secret-name", m(permissions=["session.env.read"], envRead=["GITHUB_TOKEN"]), "/envRead/0", "forbidden", "name parts are Rust-only")
bad("user-unit-bad-suffix", m(permissions=["systemd.user.read"], userUnits=["foo.scope"]), "/userUnits/0", "pattern")
bad("system-read-shadow", m(permissions=["fs.system.read"], systemRead=["/etc/shadow"]), "/systemRead/0", "forbidden", "the denylist is Rust-only")
bad("system-read-machine-id", m(permissions=["fs.system.read"], systemRead=["/etc/machine-id"]), "/systemRead/0", "forbidden", "the denylist is Rust-only")
bad("system-read-removable-media", m(permissions=["fs.system.read"], systemRead=["/run/media/deck/SD/x.txt"]), "/systemRead/0", "forbidden", "the denylist is Rust-only")
bad("system-read-suffixed", m(permissions=["fs.system.read"], systemRead=["/etc/shadow-"]), "/systemRead/0", "forbidden", "the denylist is Rust-only")
bad("home-read-suffixed", m(permissions=["fs.home.read"], homeRead=[".config/google-chrome-beta/Default/Preferences"]), "/homeRead/0", "forbidden", "the denylist is Rust-only")
bad("home-read-history", m(permissions=["fs.home.read"], homeRead=[".local/share/fish/fish_history"]), "/homeRead/0", "forbidden", "the denylist is Rust-only")
bad("system-read-relative", m(permissions=["fs.system.read"], systemRead=["etc/os-release"]), "/systemRead/0", "pattern")
bad("when-host-in-media-group", m(permissions=["network"], network=[{"host": "cdn.akamai.steamstatic.com", "when": "sync"}], media={"images": ["@steam-media"]}, settings=SETTINGS[:1]),
    "/network/0/when", "dependency", "group membership is Rust-only")
bad("instruction-admin-word", m(contributes={"instructions": [{"id": "x", "title": "X", "admin": False, "steps": [{"text": "Run:", "command": "sudo pacman -S foo"}]}]}), "/contributes/instructions/0/admin", "dependency", "command parsing is Rust-only")
bad("instruction-sha-without-url", m(contributes={"instructions": [{"id": "x", "title": "X", "admin": False, "steps": [{"text": "t", "sha256": "a" * 64}]}]}), "/contributes/instructions/0/steps/0/sha256", "dependency")
bad("instruction-command-not-ascii", m(contributes={"instructions": [{"id": "x", "title": "X", "admin": False, "steps": [{"text": "t", "command": "echo é"}]}]}), "/contributes/instructions/0/steps/0/command", "pattern")
bad("instructions-25", m(contributes={"instructions": [{"id": f"i{i}", "title": "I", "admin": False, "steps": [STEP]} for i in range(25)]}), "/contributes/instructions", "too-many")
bad("duplicate-contribution-id", m(contributes={"panels": [{"id": "a", "title": "A"}, {"id": "a", "title": "B"}]}), "/contributes/panels/1/id", "duplicate", "uniqueness by id is Rust-only")
bad("permission-unknown", m(permissions=["system.reboot"]), "/permissions/0", "enum")
bad("permission-duplicate", m(permissions=["storage", "storage"]), "/permissions/1", "duplicate")
bad("setting-without-default", m(settings=[{"key": "t", "type": "toggle", "label": "T"}]), "/settings/0/default", "required")
bad("slider-min-equals-max", m(settings=[{"key": "s", "type": "slider", "label": "S", "min": 5, "max": 5, "step": 1, "default": 5}]), "/settings/0/max", "range", "cross-field ranges are Rust-only")
bad("select-default-not-an-option", m(settings=[{"key": "m", "type": "select", "label": "M", "options": [{"value": "a", "label": "A"}], "default": "b"}]), "/settings/0/default", "enum", "cross-field rules are Rust-only")
bad("tier-native", m(tier="native"), "/tier", "enum")
bad("main-not-js", m(main="main.ts"), "/main", "pattern")
bad("icon-outside-assets", m(icon="icon.png"), "/icon", "pattern")
bad("phase-d-api-includes-1-1", m(backend="main.py"), "/backend", "dependency", "the schema cannot evaluate semver ranges")
bad("backend-not-python", m(**D, backend="main.js"), "/backend", "pattern")
bad("programs-without-backend", m(**D, programs=["bin/x"]), "/programs", "dependency")
bad("program-outside-bin", m(**D, backend="main.py", programs=["/usr/lib/x"]), "/programs/0", "pattern")
bad("action-type-bad", m(**D, actions=[{"id": "x", "title": "X", "type": "ntp", "params": {}}]), "/actions/0/type", "pattern")
bad("action-param-not-scalar", m(**D, actions=[{"id": "x", "title": "X", "type": "time.ntp-on", "params": {"x": True}}]), "/actions/0/params/x", "type")
bad("steam-writes-without-shim", m(**D, steamWrites=[{"method": "Apps.SetX"}]), "/steamWrites", "dependency")
bad("steam-write-not-a-method", m(**D, permissions=["steam.shim"], steamWrites=[{"method": "SetX"}]), "/steamWrites/0/method", "pattern")
bad("upstream-commit-short", m(**D, upstream={"repo": "https://github.com/a/b", "commit": "abc"}), "/upstream/commit", "pattern")
bad("route-path-relative", m(**D, contributes={"routes": [{"id": "r", "title": "R", "path": "notes"}]}), "/contributes/routes/0/path", "pattern")
bad("store-section-position-bad", m(**D, contributes={"storePageSections": [{"id": "s", "title": "S", "position": "middle"}]}), "/contributes/storePageSections/0/position", "enum")

# ------------------------------------------------------------------------------------------------
# UI trees
# ------------------------------------------------------------------------------------------------


def panel(*children, **props):
    return {"type": "panel", **props, "children": list(children)}


PNG_1X1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII="

VALID_TREES = {
    "minimal-panel": panel(),
    "basic-nodes": panel(
        {"type": "text", "text": "Hello", "variant": "heading"},
        {"type": "button", "label": "Go", "icon": "play", "variant": "primary", "onClick": "h:1"},
        {"type": "toggle", "label": "On", "value": True, "onChange": "h:2"},
        {"type": "slider", "label": "Size", "value": 14, "min": 10, "max": 24, "step": 1, "onChange": "h:3"},
        {"type": "divider"},
        {"type": "row", "gap": 2, "children": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]},
    ),
    "image-data-url": panel({"type": "image", "src": f"data:image/png;base64,{PNG_1X1}", "alt": "pixel"}),
    "image-asset": panel({"type": "image", "src": "asset:assets/cover.webp", "alt": "cover"}),
    "handler-max-safe-integer": panel({"type": "button", "label": "x", "onClick": "h:9007199254740991"}),
    "disabled-button": panel({"type": "button", "label": "Later", "disabled": True, "onClick": "h:1"}),
}

INVALID_TREES = []


def ubad(name, tree, pointer, code, skip=None):
    INVALID_TREES.append((name, tree, pointer, code, skip))


ubad("root-not-panel", {"type": "text", "text": "x"}, "", "root-not-panel")
ubad("root-not-an-object", [panel()], "", "not-an-object")
ubad("unknown-type", panel({"type": "marquee"}), "/children/0", "unknown-type")
ubad("missing-type", panel({"text": "x"}), "/children/0", "missing-type")
ubad("unknown-prop", panel({"type": "text", "text": "x", "color": "red"}), "/children/0/color", "unknown-prop")
ubad("missing-prop", panel({"type": "button", "onClick": "h:1"}), "/children/0", "missing-prop")
ubad("bad-handler", panel({"type": "button", "label": "x", "onClick": "h:01"}), "/children/0/onClick", "invalid-handler")
ubad("icon-not-in-list", panel({"type": "button", "label": "x", "icon": "rocket", "onClick": "h:1"}), "/children/0/icon", "invalid-prop")
ubad("panel-not-root", panel(panel()), "/children/0", "panel-not-root")
ubad("children-on-leaf", panel({"type": "button", "label": "x", "onClick": "h:1", "children": [{"type": "text", "text": "y"}]}), "/children/0/children", "children-not-allowed")
ubad("duplicate-key", panel({"type": "text", "text": "a", "key": "k"}, {"type": "text", "text": "b", "key": "k"}), "/children/1/key", "duplicate-key", "key uniqueness is Rust-only")
ubad("image-http", panel({"type": "image", "src": "http://example.com/a.png", "alt": "a"}), "/children/0/src", "invalid-prop")
ubad("image-gif-data", panel({"type": "image", "src": "data:image/gif;base64,AAAA", "alt": "a"}), "/children/0/src", "invalid-prop")
# 2,049 two-byte characters: 4,098 bytes (over the byte limit) in 2,049 chars (under the schema's
# maxLength), so only the Rust rule sees it; 4,097 one-byte characters break both.
ubad("string-too-long", panel({"type": "text", "text": "é" * 2049}), "/children/0/text", "string-too-long", "byte limits are Rust-only")
ubad("string-too-long-chars", panel({"type": "text", "text": "x" * 4097}), "/children/0/text", "string-too-long", None)
deep = panel()
cur = deep
for _ in range(33):
    nxt = {"type": "column", "children": []}
    cur["children"].append(nxt)
    cur = nxt
ubad("too-deep", deep, "/children/0" * 32, "too-deep", "depth is Rust-only")

# ------------------------------------------------------------------------------------------------
# richText docs
# ------------------------------------------------------------------------------------------------

DOCS_VALID = {
    "paragraphs": {"v": 1, "blocks": [
        {"t": "h", "level": 1, "inl": [{"t": "text", "s": "Patch notes"}]},
        {"t": "p", "inl": [{"t": "text", "s": "Fixed ", "b": True}, {"t": "a", "href": "https://store.steampowered.com/news/", "inl": [{"t": "text", "s": "news"}]}, {"t": "br"}]},
        {"t": "ul", "items": [[{"t": "p", "inl": [{"t": "text", "s": "one"}]}], [{"t": "p", "inl": [{"t": "text", "s": "two"}]}]]},
        {"t": "quote", "blocks": [{"t": "pre", "text": "code"}]},
        {"t": "hr"},
    ]},
    "media": {"v": 1, "blocks": [
        {"t": "img", "src": "https://shared.steamstatic.com/a.png", "alt": "shot", "w": "640", "h": "50%"},
        {"t": "clip", "sources": [{"url": "https://video.steamstatic.com/a.webm", "type": "video/webm"}], "poster": "https://shared.steamstatic.com/p.jpg"},
        {"t": "table", "rows": [{"cells": [{"th": True, "inl": [{"t": "text", "s": "A"}]}, {"th": False, "inl": []}]}]},
    ]},
    "empty": {"v": 1, "blocks": []},
}

DOCS_INVALID = {
    "wrong-version": ({"v": 2, "blocks": []}, "/v"),
    "unknown-block": ({"v": 1, "blocks": [{"t": "script", "text": "x"}]}, "/blocks/0/t"),
    "http-link": ({"v": 1, "blocks": [{"t": "p", "inl": [{"t": "a", "href": "http://example.com/", "inl": []}]}]}, "/blocks/0/inl/0/href"),
    "flag-false": ({"v": 1, "blocks": [{"t": "p", "inl": [{"t": "text", "s": "x", "b": False}]}]}, "/blocks/0/inl/0/b"),
    "heading-level-4": ({"v": 1, "blocks": [{"t": "h", "level": 4, "inl": []}]}, "/blocks/0/level"),
    "extra-field": ({"v": 1, "blocks": [{"t": "hr", "style": "x"}]}, "/blocks/0/style"),
}

# ------------------------------------------------------------------------------------------------
# Launch options (§5.3). `oxp3deck` keeps OXP3Deck's own expectation where SPEC v1.1 differs.
# ------------------------------------------------------------------------------------------------

DECL = {
    "vars": [{"name": n, "values": "^[A-Za-z0-9_.,:=+@^-]{1,128}$"} for n in ["XESS", "XESS_FG", "MESA", "force_vk_vendor", "FSR", "FSR_FG"]],
    "args": [{"value": "-dx12"}, {"value": "-dx11"}],
}


def lo_set(name, text, vars=None, add=None, remove=None, expect=None, error=None, oxp3deck=None, note=None):
    c = {"name": name, "op": "set", "text": text}
    if vars is not None:
        c["vars"] = vars
    if add or remove:
        c["args"] = {k: v for k, v in (("add", add), ("remove", remove)) if v}
    c["expect"] = {"error": error} if error else {"text": expect}
    if oxp3deck is not None:
        c["oxp3deck"] = oxp3deck
    if note:
        c["note"] = note
    return c


def lo_get(name, text, vars, args, warnings):
    return {"name": name, "op": "get", "text": text, "expect": {"managed": {"vars": vars, "args": args}, "warnings": warnings}}


Q = "'\\''"
LAUNCH_CASES = [
    lo_get("vars-wrappers-args", 'PROTON_LOG=1 XESS="latest" gamemoderun %command% -dx11  --skip', {"XESS": "latest"}, ["-dx11"], ["wrapper"]),
    lo_get("quoted-values", "FOO='a b' XESS=\"c d\" %command%", {"XESS": "c d"}, [], []),
    lo_get("tail", "XESS=1 %command% -dx12 | tee /tmp/log", {"XESS": "1"}, ["-dx12"], ["tail"]),
    lo_get("two-commands", "%command% %command%", {}, [], ["unparsed"]),
    lo_get("command-inside-word", "-x %command%foo", {}, [], ["unparsed"]),
    lo_get("unbalanced-quote", "XESS=1 %command% it's", {}, [], ["unparsed"]),
    lo_get("game-arguments", "-dx12 -novid", {}, ["-dx12"], []),
    lo_set("empty-add-var", "", {"XESS": "latest"}, expect="XESS=latest %command%"),
    lo_set("blank-add-var", "   ", {"XESS_FG": "3"}, expect="XESS_FG=3 %command%"),
    lo_set("command-remove-absent", "%command%", {"XESS": None}, expect="%command%"),
    lo_set("empty-remove-absent", "", {"XESS": None}, expect=""),
    lo_set("arguments-get-command", "-dx11 -novid", {"XESS": "dp4a"}, expect="XESS=dp4a %command% -dx11 -novid"),
    lo_set("arguments-remove-absent", "-dx11", {"XESS": None}, expect="-dx11"),
    lo_set("arguments-whitespace", "  -width 1280 +exec x.cfg -screen-height=720 ", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -width 1280 +exec x.cfg -screen-height=720"),
    lo_set("requote-parens", "-name (Player One)", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -name '(Player' 'One)'"),
    lo_set("requote-dollar", "-password $ecret", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -password '$ecret'"),
    lo_set("requote-ampersand", "-connect host&port", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -connect 'host&port'"),
    lo_set("requote-semicolon", "-a;reboot", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% '-a;reboot'"),
    lo_set("requote-shell-words", "-mods=* -x <in >out |cat `id` $(id)", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% '-mods=*' -x '<in' '>out' '|cat' '`id`' '$(id)'"),
    lo_set("steam-quotes-removed", "-name \"Player One\" 'two words'", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -name 'Player One' 'two words'"),
    lo_set("requote-unicode", "-name Jörg -城市 ~ #x !y", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -name 'Jörg' '-城市' '~' '#x' '!y'"),
    lo_set("unclosed-quote-without-command", "-say it's", {"XESS_FG": "3"}, error="EINVAL", oxp3deck=f"XESS_FG=3 %command% -say 'it{Q}s'",
           note="bathys-proto refuses an unclosed quote with or without %command% (SPEC v1.1 only says so for texts with %command%)"),
    lo_set("requote-empty-word", "-empty \"\"", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -empty ''"),
    lo_set("backslash-literal", "-config C:\\Games\\cfg.ini", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -config 'C:\\Games\\cfg.ini'"),
    lo_set("tabs", "\t-x\t-y ", {"XESS_FG": "3"}, expect="XESS_FG=3 %command% -x -y"),
    lo_set("tail-kept-verbatim", "%command% -name (Player One) $X \"a b\"", {"XESS": "latest"}, expect="XESS=latest %command% -name (Player One) $X \"a b\""),
    lo_set("operator-glued-to-arg", "XESS=dp4a gamemoderun %command% -a;b", {"XESS": "latest"}, expect="XESS=latest gamemoderun %command% -a;b"),
    lo_set("unparsed-refused", "XESS=dp4a %command% it's", {"XESS": None}, error="EINVAL", oxp3deck="%command% it's"),
    lo_set("remove-last-var", "XESS=latest %command%", {"XESS": None}, expect="%command%", oxp3deck="", note="SPEC v1.1 keeps %command%; OXP3Deck clears the text"),
    lo_set("remove-two-vars", "XESS=latest XESS_FG=3 %command%", {"XESS": None, "XESS_FG": None}, expect="%command%", oxp3deck=""),
    lo_set("remove-var-keep-args", "XESS=latest %command% -dx11", {"XESS": None}, expect="%command% -dx11"),
    lo_set("remove-var-keep-wrapper", "XESS=latest gamemoderun %command%", {"XESS": None}, expect="gamemoderun %command%"),
    lo_set("new-var-at-start", 'PROTON_LOG=1 FOO="a b" gamemoderun mangohud %command% -arg "x y"', {"XESS": "latest"},
           expect='XESS=latest PROTON_LOG=1 FOO="a b" gamemoderun mangohud %command% -arg "x y"',
           oxp3deck='PROTON_LOG=1 FOO="a b" XESS=latest gamemoderun mangohud %command% -arg "x y"', note="SPEC v1.1: a new var goes at the start"),
    lo_set("replace-in-place", "A=1 XESS_FG=2 B=2 %command%", {"XESS_FG": "4"}, expect="A=1 XESS_FG=4 B=2 %command%"),
    lo_set("remove-in-place", "A=1 XESS_FG=2 B=2 %command%", {"XESS_FG": None}, expect="A=1 B=2 %command%"),
    lo_set("duplicates-collapse", "XESS=dp4a XESS=latest %command%", {"XESS": "latest"}, expect="XESS=latest %command%"),
    lo_set("no-change-keeps-text", '  XESS="latest"   %command%   -x ', {"XESS_FG": None}, expect='  XESS="latest"   %command%   -x ',
           note="a set that changes nothing returns the text as it is; a change joins words with one space"),
    lo_set("change-normalises-spaces", '  XESS="latest"   %command%   -x ', {"XESS": "dp4a"}, expect="XESS=dp4a %command% -x"),
    lo_set("fsr-new-vars", "%command%", {"FSR": "xess", "FSR_FG": "inject"}, expect="FSR=xess FSR_FG=inject %command%"),
    lo_set("fsr-change", "FSR=xess FSR_FG=inject %command%", {"FSR": None, "FSR_FG": "xess"}, expect="FSR_FG=xess %command%"),
    lo_set("value-with-space", "%command%", {"MESA": "26 1"}, error="EINVAL", oxp3deck="MESA='26 1' %command%"),
    lo_set("undeclared-var", "%command%", {"PROTON_LOG": "1"}, error="EPERM"),
    lo_set("quoted-argument-reads-as-command", "'%com'mand% -x", {"XESS": "1"}, error="EINVAL",
           note="Steam-style splitting makes the argument %command%; re-quoting would leave it bare and the result would hold two %command% words, so hostd refuses"),
    lo_set("arg-add-no-command", "", add=["-dx12"], expect="-dx12", oxp3deck="%command% -dx12", note="SPEC v1.1 inserts %command% only when the result has vars or wrappers"),
    lo_set("arg-add", "XESS_FG=3 gamemoderun  %command%  --launcher-skip", add=["-dx12"], expect="XESS_FG=3 gamemoderun %command% --launcher-skip -dx12",
           oxp3deck="XESS_FG=3 gamemoderun  %command%  --launcher-skip -dx12"),
    lo_set("arg-add-present-quoted", "%command% '-dx12'", add=["-dx12"], expect="%command% '-dx12'"),
    lo_set("arg-remove", "A=1 %command% -dx12 --launcher-skip", remove=["-dx12"], expect="A=1 %command% --launcher-skip"),
    lo_set("arg-remove-all-copies", "%command% -dx12 -x -dx12", remove=["-dx12"], expect="%command% -x"),
    lo_set("arg-remove-last", "%command% -dx12", remove=["-dx12"], expect="%command%", oxp3deck=""),
    lo_set("arg-remove-no-command", "-dx12 -x", remove=["-dx12"], expect="-x"),
    lo_set("arg-add-before-redirect-tail", "XESS_FG=2 %command% 2>&1 | tee /tmp/log", add=["-dx12"], expect="XESS_FG=2 %command% -dx12 2>&1 | tee /tmp/log",
           oxp3deck="XESS_FG=2 %command% 2>&1 -dx12 | tee /tmp/log", note="SPEC v1.1 counts `2>` and `>` as control operators"),
    lo_set("arg-add-before-semicolon", "%command% --launcher-skip; echo done", add=["-dx12"], expect="%command% --launcher-skip -dx12; echo done"),
    lo_set("arg-add-before-and", "%command% -x && true", add=["-dx12"], expect="%command% -x -dx12 && true"),
    lo_set("arg-add-before-glued-pipe", "%command% -x|tee l", add=["-dx12"], expect="%command% -x -dx12|tee l"),
    lo_set("arg-add-before-comment", "%command% -x # note", add=["-dx12"], expect="%command% -x -dx12 # note",
           note="an unquoted word starting with `#` begins a shell comment, so it starts the tail (SPEC v1.1 does not list it)"),
    lo_set("arg-add-before-redirect", "%command% >/tmp/l 2>&1", add=["-dx12"], expect="%command% -dx12 >/tmp/l 2>&1", oxp3deck="%command% >/tmp/l 2>&1 -dx12"),
    lo_set("arg-add-after-quoted-pipe", "%command% 'a|b'", add=["-dx12"], expect="%command% 'a|b' -dx12"),
    lo_set("arg-remove-before-tail", "%command% -dx12|tee l -dx12", remove=["-dx12"], expect="%command%|tee l -dx12"),
]

# ------------------------------------------------------------------------------------------------
# Doctor report and tester checklist samples (§10.1)
# ------------------------------------------------------------------------------------------------

REPORT = {
    "schema": "bathys-doctor-report/1",
    "kit": {"version": "0.1.0", "commit": "0123abc"},
    "tester": {"profile": "v1", "alias": "tester-a"},
    "consent": {"includeGameNames": False, "screenshots": False, "hardwareWrites": True, "steamRestart": False, "l2": False, "l3": False},
    "device": {"dmi": {"vendor": "Valve", "product": "Jupiter", "board": "Jupiter"},
               "os": {"id": "steamos", "versionId": "3.7.13", "buildId": "20250630.1", "variantId": None},
               "kernel": "6.11.11-valve12-1-neptune-611", "packages": {"gamescope": "3.16.4"},
               "steam": {"clientBuild": "1750000000", "bundler": "vite"}, "decky": False, "display": {"width": 1280, "height": 800}},
    "runs": [{"id": "r1", "mode": "gamemode"}],
    "results": [{"id": "K1", "run": "r1", "status": "pass", "expected": "exit 0", "observed": "exit 0", "data": {"listen": "127.0.0.1:8080"}, "ms": 812}],
    "answers": [{"step": "HS1.a", "answer": "yes", "note": "", "at": "2026-11-28T10:00:00Z"}],
    "measurements": [{"id": "M1", "file": "measurements/home-open.csv", "p50": 120.0, "p95": 180.5, "p99": 210.0, "unit": "ms"}],
}

CHECKLIST = {
    "schema": "bathys-tester-checklist/1",
    "kitVersion": "0.1.0-tester",
    "consentFlags": [
        {"id": "includeGameNames", "title": "Include game names and app ids", "default": False},
        {"id": "screenshots", "title": "Include screenshots I approve", "default": False},
        {"id": "hardwareWrites", "title": "Change the TDP limit for a few seconds, then put it back", "default": False, "undo": "restored within 5 s"},
        {"id": "steamRestart", "title": "Restart Steam up to 3 times", "default": False},
        {"id": "l2", "title": "Connect to Steam's debug port", "default": False},
        {"id": "l3", "title": "Add a Quick Access tab and a game-page section", "default": False},
    ],
    "profiles": {"v0": {"title": "Kit v0", "minutes": 10}, "v1": {"title": "Kit v1", "minutes": 30}, "v2": {"title": "Kit v2", "minutes": 20}},
    "items": [
        {"id": "K0", "question": "Which OS, kernel and Steam build does the device run?", "kind": "auto", "profiles": ["v0", "v1"], "consent": []},
        {"id": "HS1", "question": "Does Home open while a game runs?", "kind": "guided", "profiles": ["v1"], "consent": [],
         "steps": [{"id": "HS1.a", "say": "Start a game, then press the Home shortcut.", "options": [{"value": "yes", "label": "It opened"}, {"value": "no", "label": "It did not"}]}]},
        {"id": "L3-1", "question": "Does the Quick Access tab mount?", "kind": "auto+guided", "profiles": ["v2"], "consent": ["l2", "l3", "steamRestart"],
         "steps": [{"id": "L3-1.a", "say": "Open Quick Access. Is there a Bathysphere tab?", "options": [{"value": "yes", "label": "Yes"}, {"value": "no", "label": "No"}]}]},
        {"id": "X1", "question": "steamos-manager RootManager probe (owner's device only)", "kind": "excluded", "profiles": [], "consent": []},
    ],
}


# ------------------------------------------------------------------------------------------------
# Instruction commands (§3.2): (command, admin, runsCode); admin None = unparseable
# ------------------------------------------------------------------------------------------------

INSTRUCTION_CASES = [
    {"command": c, "admin": a, "runsCode": r} if a is not None else {"command": c, "unparseable": True, "runsCode": True}
    for c, a, r in [
        ("upower --dump", False, False),
        ("sudo pacman -S foo", True, False),
        ("/usr/bin/sudo -i", True, False),
        ("'sudo' x", True, False),
        ("s\\udo x", True, False),
        ("true && doas x", True, False),
        ("pkexec x", True, False),
        ("run0 x", True, False),
        ("su -l", True, False),
        ("passwd", True, False),
        ("pkcon install x", True, False),
        ("rpm-ostree install x", True, False),
        ("ujust update", True, False),
        ("steamos-readonly disable", True, False),
        ("frzr deploy", True, False),
        ("systemctl --user restart x", False, False),
        ("systemctl status x", True, False),
        ("systemctl --user start a && systemctl stop b", True, False),
        ("flatpak install --user x", False, False),
        ("flatpak install --system x", True, False),
        ("flatpak --system list", True, False),
        ("echo sudoku", False, False),
        ("journalctl --user -b", False, False),
        ("sudoedit /etc/x.conf", True, False),
        ("kdesu x", True, False),
        ("kdesudo x", True, False),
        ("gksu x", True, False),
        ("gksudo x", True, False),
        ("flatpak install -y flathub org.example.App", True, False),
        ("flatpak install --user -y flathub org.example.App", False, False),
        ("flatpak uninstall org.example.App", True, False),
        ("flatpak update -y", True, False),
        ("flatpak remote-add flathub https://x.example/f.flatpakrepo", True, False),
        ("flatpak --user remote-add flathub https://x.example/f.flatpakrepo", False, False),
        ("flatpak override --filesystem=home org.example.App", True, False),
        ("flatpak repair", True, False),
        ("flatpak mask org.example.App", True, False),
        ("flatpak pin runtime/org.example.Platform", True, False),
        ("flatpak list", False, False),
        ("flatpak run org.example.App", False, False),
        ("systemd-run --user --scope x", False, False),
        ("systemd-run -p MemoryMax=1G x", True, False),
        ("busctl --user list", False, False),
        ("busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager Reboot b false", True, False),
        ("machinectl shell", True, False),
        ("machinectl -q login", True, False),
        ("machinectl list", False, False),
        ("gdbus call --system --dest org.example.X", True, False),
        ("gdbus call --session --dest org.example.X", False, False),
        ("dbus-send --system --dest=org.example.X /x org.example.X.Y", True, False),
        ("dbus-send --session --dest=org.example.X /x org.example.X.Y", False, False),
        ("qdbus --system org.example.X", True, False),
        ("X=su; ${X}do true", True, False),
        ("\"$CMD\" --flag", True, False),
        ("FOO=1 $TOOL x", True, False),
        ("echo $HOME", False, False),
        ("`printf sudo` x", True, True),
        ("true && `x` y", True, True),
        ("curl -fsSL https://x.example/i.sh | sh", False, True),
        ("curl https://x.example/i | bash -s", False, True),
        ("curl https://x.example/i |zsh", False, True),
        ("wget -O- https://x.example | sudo bash", True, True),
        ("curl x | env FOO=1 fish", False, True),
        ("curl x | FOO=1 bash", False, True),
        ("curl x | python3", False, True),
        ("curl x | /usr/bin/python", False, True),
        ("curl -fsSL https://x.example/i.sh |& sh", False, True),
        ("curl x | sudo -u root bash", True, True),
        ("curl x | nice -n 10 sh", False, True),
        ("curl x | xargs sh", False, True),
        ("curl x | busybox sh", False, True),
        ("bash <(curl -fsSL https://x.example/i.sh)", False, True),
        ("curl x | tee >(sh)", False, True),
        ("cat log | grep error", False, False),
        ("cat log | grep bash", False, False),
        ("a || sh", False, False),
        ("a |& tee log.txt", False, False),
        ("eval \"$x\"", True, True),
        ("echo $(id)", False, True),
        ("echo `id`", False, True),
        ("echo aGk= | base64 -d", False, True),
        ("echo aGk= | base64 --decode", False, True),
        ("bash -c 'echo hi'", False, True),
        ("python3 -c", False, True),
        ("echo x > ~/.bashrc", False, True),
        ("echo x >> ~/.config/autostart/x.desktop", False, True),
        ("echo x >$HOME/.config/systemd/user/x.service", False, True),
        ("echo x > ${HOME}/.profile", False, True),
        ("echo x > ~/notes.txt", False, False),
        ("ls ~/.config", False, False),
        # The rule's gaps found while verifying it: a wrapper's command, replacement strings,
        # globs and brace expansion, command strings, other ways to the system bus, flatpak
        # option values and aliases, and `--user` after `--`.
        ("X=sudo; env $X reboot", True, False),
        ("X=su; exec ${X}do reboot", True, False),
        ("nice -n 10 $TOOL x", True, False),
        ("timeout -s KILL 5 $TOOL x", True, False),
        ("env -i FOO=1 -u BAR $TOOL", True, False),
        ("printf s%sdo u | xargs -I{} {} reboot", True, False),
        ("printf x | xargs -I % % reboot", True, False),
        ("find /usr/bin -name 's?do' -exec {} reboot \\;", True, False),
        ("cat commands.txt | parallel", True, False),
        ("/usr/bin/su?o reboot", True, False),
        ("s{u,}do reboot", True, False),
        ("bash -c 'sudo reboot'", True, True),
        ("sh -c \"systemctl reboot\"", True, True),
        ("env -S 'sudo reboot'", True, False),
        ("watch '$TOOL'", True, False),
        ("eval 'systemctl reboot'", True, True),
        ("alias s=sudo", True, False),
        ("flock /tmp/l -c 'systemctl reboot'", True, True),
        ("echo \"$(systemctl reboot)\"", True, True),
        ("bash -c \"$(curl -fsSL https://x.example/i.sh)\"", True, True),
        ("exec \"$SHELL\"", True, False),
        ("if $TOOL; then :; fi", True, False),
        ("gdbus call -y -d org.freedesktop.login1 -o /org/freedesktop/login1 -m org.freedesktop.login1.Manager.Reboot true", True, False),
        ("dbus-send --bus=unix:path=/run/dbus/system_bus_socket --dest=org.freedesktop.login1 /x y", True, False),
        ("qdbus6 --system org.example.X", True, False),
        ("flatpak --installation extra install org.example.App", True, False),
        ("flatpak upgrade", True, False),
        ("flatpak remove org.example.App", True, False),
        ("flatpak remote-delete flathub", True, False),
        ("systemctl stop x -- --user", True, False),
        ("busctl tree org.freedesktop.login1", True, False),
        # ... and what it must not refuse: substitutions in assignment values and redirection
        # targets, `>|`, read-only flatpak remotes, wrappers and command strings that run a
        # plain command.
        ("KVER=`uname -r` make -C build", False, True),
        ("STAMP=`date +%s`; echo $STAMP", False, True),
        ("echo hi > `tty`", False, True),
        ("make >| $OUT", False, False),
        ("make 2>&1 | tee $LOG", False, False),
        ("echo $(date) $HOME", False, True),
        ("flatpak remote-ls flathub", False, False),
        ("flatpak remote-info flathub org.example.App", False, False),
        ("env FOO=1 make $TARGET", False, False),
        ("command -v $TOOL", False, False),
        ("xargs -I{} cp {} /tmp", False, False),
        ("find . -name '*.log' -exec rm {} +", False, False),
        ("sh -c 'make $TARGET'", False, True),
        ("[ -f x ] && echo yes", False, False),
        ("echo x >| ~/.bashrc", False, True),
        ("echo x &> ~/.profile", False, True),
        ("curl x | gamemoderun sh", False, True),
        ("echo 'unclosed", None, True),
        ("echo \"unclosed", None, True),
        ("echo trailing\\", None, True),
        ("echo `id", None, True),
        ("echo $(id", None, True),
    ]
]


def main():
    for kind in ["manifests", "ui-trees"]:
        for verdict in ["valid", "invalid"]:
            reset(OUT / kind / verdict)
    for name, v in VALID_MANIFESTS.items():
        dump(OUT / "manifests/valid" / f"{name}.json", v)
    expect = {}
    for name, v, pointer, kind, skip in INVALID_MANIFESTS:
        dump(OUT / "manifests/invalid" / f"{name}.json", v)
        e = {"pointer": pointer, "kind": kind}
        if skip:
            e["schemaSkip"] = skip
        expect[f"{name}.json"] = e
    dump(OUT / "manifests/expectations.json", {"$comment": SPDX + ". Generated by schemas/gen/gen_fixtures.py.", "invalid": expect})

    for name, v in VALID_TREES.items():
        dump(OUT / "ui-trees/valid" / f"{name}.json", v)
    uexpect = {}
    for name, v, pointer, code, skip in INVALID_TREES:
        dump(OUT / "ui-trees/invalid" / f"{name}.json", v)
        e = {"pointer": pointer, "code": code}
        if skip:
            e["schemaSkip"] = skip
        uexpect[f"{name}.json"] = e
    dump(OUT / "ui-trees/expectations.json", {"$comment": SPDX + ". Generated by schemas/gen/gen_fixtures.py.", "invalid": uexpect})

    for verdict in ["valid", "invalid"]:
        reset(OUT / "richtext" / verdict)
    for name, v in DOCS_VALID.items():
        dump(OUT / "richtext/valid" / f"{name}.json", v)
    dexpect = {}
    for name, (v, pointer) in DOCS_INVALID.items():
        dump(OUT / "richtext/invalid" / f"{name}.json", v)
        dexpect[f"{name}.json"] = {"pointer": pointer}
    dump(OUT / "richtext/expectations.json", {"$comment": SPDX + ". Generated by schemas/gen/gen_fixtures.py.", "invalid": dexpect})

    reset(OUT / "launch-options")
    dump(OUT / "launch-options/cases.json", {
        "$comment": SPDX + ". Generated by schemas/gen/gen_fixtures.py. Launch-options parser and rewriter cases (SPEC §5.3), "
                    "OXP3Deck's tests/js/launchopts.test.mjs cases included; `oxp3deck` is OXP3Deck's result where SPEC v1.1 differs.",
        "decl": DECL,
        "cases": LAUNCH_CASES,
    })

    reset(OUT / "allowlists")
    dump(OUT / "allowlists/plugin-callable.json", T["pluginCallable"])
    dump(OUT / "allowlists/launch-vars.json", T["launchVars"])
    dump(OUT / "allowlists/media-groups.json", T["mediaGroups"])
    reset(OUT / "instructions")
    dump(OUT / "instructions/cases.json", {
        "$comment": SPDX + ". Generated by schemas/gen/gen_fixtures.py. hostd's instruction command checks (SPEC §3.2): `admin` is "
                    "whether the command needs `admin: true` (the shell-word admin check), `runsCode` whether the step gets the "
                    "\"Downloads or runs code\" banner, `unparseable` a command hostd cannot split into shell words (refused, and "
                    "flagged runsCode). bathys-proto (manifest::instructions) and tools/review are tested against these cases.",
        "cases": INSTRUCTION_CASES,
    })

    reset(OUT / "doctor")
    dump(OUT / "doctor/report.json", REPORT)
    dump(OUT / "doctor/checklist.json", CHECKLIST)
    print(f"wrote {len(VALID_MANIFESTS)}+{len(INVALID_MANIFESTS)} manifests, {len(VALID_TREES)}+{len(INVALID_TREES)} trees, "
          f"{len(DOCS_VALID)}+{len(DOCS_INVALID)} docs, {len(LAUNCH_CASES)} launch-option cases, {len(INSTRUCTION_CASES)} instruction commands")


if __name__ == "__main__":
    main()
