# SPDX-License-Identifier: GPL-2.0-or-later
import json
import os
from collections import Counter

import pytest

from bathys_compat import contract as C
from bathys_compat.cli import main
from bathys_compat.lint import Allowlist, file_layer, lint_paths, lint_source, to_text

from conftest import SHIM, fixture_contract

CASES = os.path.join(SHIM, "cases")


def errors(rep):
    return Counter(f["rule"] for f in rep["findings"] if f["verdict"] == "error")


def lint_case(name, **kw):
    return lint_paths([os.path.join(CASES, name)], fixture_contract(), **kw)


# ---------------------------------------------------------------- Prototype C's example shim
def test_protoc_bad_file_catches_all_seven():
    rep = lint_paths([os.path.join(SHIM, "protoC", "bad.ts")], C.load(C.DEFAULT_CONTRACT))
    assert rep["summary"] == {"touchpoints": 7, "ok-L2": 0, "ok-L3": 0, "errors": 7}
    assert errors(rep) == {"class-map": 2, "module-lookup": 1, "tostring-matching": 1, "steamclient": 1,
                           "steamclient-dynamic": 1, "steamclient-key": 1}
    whats = {f["what"] for f in rep["findings"]}
    assert {"SteamClient.Apps.SomethingPrivate", "Downloads.NotARealMethod", ".toString().includes("} <= whats


def test_protoc_adapter_is_clean():
    rep = lint_paths([os.path.join(SHIM, "protoC", "l2-adapter.ts")], C.load(C.DEFAULT_CONTRACT), max_layer="L2")
    assert rep["summary"] == {"touchpoints": 10, "ok-L2": 10, "ok-L3": 0, "errors": 0}
    assert rep["files_by_layer"] == {"L2-adapter": 1}


# ---------------------------------------------------------------- SteamClient rules
def test_direct_call_must_go_through_adapter():
    rep = lint_case("direct-call.ts")
    assert errors(rep) == {"steamclient": 1}
    assert 'call("Apps.RunGame", ...args)' in rep["findings"][0]["why"]


def test_dynamic_access_outside_adapter():
    rep = lint_case("dyn-outside.ts")
    assert errors(rep) == {"steamclient-dynamic": 2}


def test_adapter_without_checked_keys():
    rep = lint_case("adapter-unchecked.ts")
    assert errors(rep) == {"adapter-unchecked": 1}
    f = next(f for f in rep["findings"] if f["rule"] == "adapter-unchecked")
    assert f["line"] == 4


def test_adapter_with_contract_import():
    rep = lint_case("adapter-ok.ts")
    assert errors(rep) == {"steamclient": 1}           # only the probe of a non-contract method
    bad = [f for f in rep["findings"] if f["verdict"] == "error"][0]
    assert bad["what"] == "SteamClient.Apps.NotInContract"
    oks = {f["what"] for f in rep["findings"] if f["verdict"] == "ok-L2"}
    assert "SteamClient.Apps.RunGame" in oks


def test_capability_keys_and_comments():
    rep = lint_case("comments-strings.ts")
    assert rep["summary"]["errors"] == 0
    assert sorted(f["what"] for f in rep["findings"]) == ["Apps.RunGame", "Downloads.QueueAppUpdate"]


# ---------------------------------------------------------------- layers
def test_l3_file_allows_l3_seams():
    rep = lint_case("l3-points.ts")
    assert rep["summary"]["errors"] == 0
    kinds = Counter(f["rule"] for f in rep["findings"] if f["verdict"] == "ok-L3")
    for rule in ("class-map", "module-lookup", "react-internals", "dom-query", "hashed-class", "steamclient",
                 "steam-global"):
        assert kinds[rule] >= 1, rule
    assert any(f["verdict"] == "ok-L2" and f["what"] == "SteamClient.Apps.RunGame" for f in rep["findings"])


def test_l3_file_is_refused_where_only_l2_belongs():
    rep = lint_case("l3-points.ts", max_layer="L2")
    assert errors(rep) == {"layer-not-allowed": 1}


def test_default_layer_l3_for_shim_l3_reports():
    rep = lint_case("marker-late.ts", default_layer="L3")
    assert errors(rep) == {"layer-marker": 1}           # the class map itself is fine in L3


def test_forbidden_even_in_l3():
    rep = lint_case("forbidden.ts")
    assert errors(rep) == {"dynamic-code": 3, "token-exposed": 3}


def test_late_and_unknown_markers():
    assert errors(lint_case("marker-late.ts")) == {"layer-marker": 1, "class-map": 1}
    assert errors(lint_case("unknown-layer.ts")) == {"layer-marker": 1}


@pytest.mark.parametrize("src,layer", [
    ("// @layer L3\nx()", "L3"),
    ("#!/usr/bin/env node\n// @layer L2-adapter\nx()", "L2-adapter"),
    ("﻿/**\n * Header\n * @layer L3\n */\nx()", "L3"),
    ("// SPDX-License-Identifier: GPL-2.0-or-later\n\n// @layer L3\n", "L3"),
    ("x()\n// @layer L3\n", "L2"),
    ('const s = "// @layer L3";', "L2"),
])
def test_file_layer(src, layer):
    assert file_layer(src, "L2")[0] == layer


# ---------------------------------------------------------------- stores, gamepad
def test_stores_and_other_globals():
    rep = lint_case("stores.ts")
    assert errors(rep) == {"steam-global": 1}
    assert [f["what"] for f in rep["findings"] if f["verdict"] == "error"] == ["NotificationStore"]
    assert {f["what"] for f in rep["findings"] if f["rule"] == "store"} == {"LocalizationManager", "appStore",
                                                                          "SteamUIStore"}


def test_gamepad_contract():
    rep = lint_case("gamepad.ts")
    assert errors(rep) == {"vgp": 1, "gamepad-button": 1, "vgp-dispatch": 1}
    bad = sorted(f["what"] for f in rep["findings"] if f["verdict"] == "error")
    assert bad[0] == "GamepadButton.NOT_A_BUTTON" and "vgp_onmadeup" in bad


def test_hashed_class_in_l2_string():
    allow = Allowlist(fixture_contract())
    out = lint_source('el.className = "x _3xkLvtNgoFrIOhDY1bEsXn";\nconst ok = "readable-name";\n', "f.ts", allow)
    assert [(f.rule, f.verdict, f.line) for f in out] == [("hashed-class", "error", 1)]


# ---------------------------------------------------------------- packages, output, exit codes
def test_clean_package_and_tests_excluded():
    clean = os.path.join(SHIM, "clean")
    rep = lint_paths([clean], fixture_contract(), max_layer="L2")
    assert rep["files"] == 2 and rep["summary"]["errors"] == 0
    with_tests = lint_paths([clean], fixture_contract(), include_tests=True)
    assert with_tests["files"] == 3 and with_tests["summary"]["errors"] == 2


def test_cli_text_json_and_exit_codes(tmp_path, fx_contract_path, capsys):
    clean = os.path.join(SHIM, "clean")
    assert main(["lint", clean, "--contract", fx_contract_path, "--max-layer", "L2"]) == 0
    assert "errors 0" in capsys.readouterr().out
    out = tmp_path / "lint.json"
    assert main(["lint", CASES, "--contract", fx_contract_path, "--json-out", str(out)]) == 1
    text = capsys.readouterr().out
    assert "error [steamclient]" in text and "errors by rule:" in text
    rep = json.loads(out.read_text())
    assert rep["schema"] == "bathysphere.shim-lint/1" and rep["files"] == 11
    assert all(set(f) == {"file", "line", "col", "rule", "kind", "verdict", "what", "why"} for f in rep["findings"])
    assert main(["lint", CASES, "--contract", fx_contract_path, "--format", "json"]) == 1
    assert json.loads(capsys.readouterr().out)["summary"]["errors"] == rep["summary"]["errors"]
    assert main(["lint", str(tmp_path / "missing"), "--contract", fx_contract_path]) == 2
    empty = tmp_path / "empty"
    empty.mkdir()
    assert main(["lint", str(empty), "--contract", fx_contract_path]) == 2      # nothing linted is no pass
    assert main(["lint", clean, "--contract", str(tmp_path / "nope.json")]) == 2


def test_identifiers_are_not_hashed_classes():
    allow = Allowlist(fixture_contract())
    src = 'const k = ["Streaming.SetStreamingP2PScope", "User.GetLocalAvatarBase64", "x _x8Kd2mQ9pLw-"];\n'
    out = lint_source(src, "f.ts", allow)
    assert [(f.rule, f.what) for f in out if f.verdict == "error"] == [("hashed-class", "_x8Kd2mQ9pLw-")]


def test_steamclient_as_a_type_is_not_access():
    allow = Allowlist(fixture_contract())
    src = ('import type { SteamClient } from "x";\nlet a: SteamClient;\nconst b = {} as SteamClient;\n'
           "type T = Partial<SteamClient>;\nexport const c = SteamClient;\n")
    out = lint_source(src, "f.ts", allow)
    assert [(f.rule, f.line) for f in out] == [("steamclient-dynamic", 5)]


def test_committed_generated_module_lints_clean():
    from conftest import REPO_ROOT
    ts = os.path.join(REPO_ROOT, "packages", "shim", "src", "contract.generated.ts")
    rep = lint_paths([ts], C.load(C.DEFAULT_CONTRACT), max_layer="L2")
    assert rep["summary"]["errors"] == 0
    assert rep["summary"]["ok-L2"] >= len(C.load(C.DEFAULT_CONTRACT)["methods"])


def test_steamclient_values_in_ambiguous_positions_stay_flagged():
    allow = Allowlist(fixture_contract())
    src = ("const a = x || SteamClient;\nconst b = c ? d : SteamClient;\nconst e = { client: SteamClient };\n"
           "function f(sc: SteamClient): SteamClient { return sc; }\n")
    out = lint_source(src, "f.ts", allow)
    assert [(f.rule, f.line) for f in out] == [("steamclient-dynamic", 1), ("steamclient-dynamic", 2),
                                              ("steamclient-dynamic", 3)]



# ---------------------------------------------------------------- evasions (adversarial review)
def _errors(src, layer_line="", **kw):
    out = lint_source(layer_line + src, "f.ts", Allowlist(fixture_contract()), **kw)
    return Counter(f.rule for f in out if f.verdict == "error")


@pytest.mark.parametrize("src,want", [
    # SteamClient reached without the `SteamClient.Ns.Method` shape
    ("const apps = SteamClient.Apps;\napps.RunGame('1', '', -1, 100);\n", {"steamclient-dynamic": 1}),
    ("SteamClient.Apps[name]();\n", {"steamclient-dynamic": 1}),
    ("SteamClient.Apps['RunGame']('1', '', -1, 100);\n", {"steamclient": 1}),        # literal key: static
    ("SteamClient?.Apps?.['NotInContract']?.();\n", {"steamclient": 1}),
    ("const { SteamClient: sc } = window as any;\n", {"steamclient-dynamic": 1}),
    ("const { Apps: { RunGame } } = SteamClient;\n", {"steamclient-dynamic": 1}),
    ("const sc = ready ? (null) : SteamClient;\n", {"steamclient-dynamic": 1}),      # not a return type
    ("export const from = 1, sc = SteamClient;\n", {"steamclient-dynamic": 1}),     # not an import line
    ('import { a } from "./a"; const w = (window as any).SteamClient;\n', {"steamclient-dynamic": 1}),
    ('const sc = Reflect.get(window, "SteamClient");\n', {"steamclient-dynamic": 1}),
    ("const sc = window['Steam\\x43lient'];\n", {"steamclient-dynamic": 1}),
    ("const sc = Steam\\u0043lient;\n", {"escaped-identifier": 1}),
    ('const x = `${SteamClient}`;\n', {"steamclient-dynamic": 1}),
    # the global object, read dynamically
    ('const sc = window[("Steam" + "Client") as any];\n', {"global-dynamic": 1}),
    ('const sc = (globalThis as any)[`Steam${"Client"}`];\n', {"global-dynamic": 1}),
    ("const w = window as any;\nconst x = w[k];\n", {"global-dynamic": 1}),
    ("const k = Object.keys(window);\n", {"global-dynamic": 1}),
    ("for (const k in globalThis) f(k);\n", {"global-dynamic": 1}),
    ("const d = Object.getOwnPropertyDescriptor(self, name);\n", {"global-dynamic": 1}),
    # Steam globals outside the 13 stores
    ('const n = (window as any)["NotificationStore"];\n', {"steam-global": 1}),
    ("const w = window as any;\nconst m = w.MainWindowBrowserManager;\n", {"steam-global": 1}),
    ("const { NotificationStore: ns } = window as any;\n", {"steam-global": 1}),
    ("declare const NotificationStore: any;\nNotificationStore.Show();\n", {"steam-global": 1}),
    ("g_FriendsUIApp.Init();\n", {"steam-global": 1}),
    # dynamic code
    ("window.eval(code);\n", {"dynamic-code": 1}),
    ("(0, eval)(code);\n", {"dynamic-code": 1}),
    ('globalThis["eval"](code);\n', {"dynamic-code": 1}),
    ("Function(code)();\n", {"dynamic-code": 1}),
    ('(() => {}).constructor("return this")();\n', {"dynamic-code": 1}),
    ('const s = document.createElement("script");\n', {"dynamic-code": 1}),
    ('el.setAttribute("onclick", "go()");\n', {"dynamic-code": 1}),
    ('location.href = "javascript:go()";\n', {"dynamic-code": 1}),
    ('new Blob([src], { type: "text/javascript" });\n', {"dynamic-code": 1}),
    ('await import("data:text/javascript,go()");\n', {"dynamic-code": 2, "module-lookup": 1}),
    # DOM queries and module/React lookups reached indirectly
    ("const q = document.querySelector.bind(document);\n", {"dom-query": 1}),
    ('document["getElementsByClassName"]("x");\n', {"dom-query": 1}),
    ("root.querySelectorAll<HTMLElement>('[tabindex]');\n", {"dom-query": 1}),
    ('Object.keys(el).find((k) => k.startsWith("__react"));\n', {"react-internals": 1}),
    ("const inst = (el as any)._reactInternals;\n", {"react-internals": 1}),
    ('const k = "__re\\x61ctFiber$x";\n', {"react-internals": 1}),
    ('const c = (window as any)["webpackChunk" + "steamui"];\n', {"module-lookup": 1, "global-dynamic": 1}),
    # the token outside its closure
    ("(window as any).__bathys = { token };\n", {"token-exposed": 1}),
    ('Object.defineProperty(window, "bathysToken", { value: t });\n', {"token-exposed": 1}),
    ('localStorage.setItem("k", hostToken);\n', {"token-exposed": 1}),
    ("window.postMessage({ hostToken }, '*');\n", {"token-exposed": 1}),
    ('window.dispatchEvent(new CustomEvent("b", { detail: token }));\n', {"token-exposed": 1}),
])
def test_evasions_are_caught(src, want):
    assert _errors(src) == want


@pytest.mark.parametrize("src", [
    'log("SteamClient.Apps.RunGame failed");\nthrow new Error("SteamClient missing");\n',
    "export const isSteam = () => typeof SteamClient !== 'undefined';\n",
    "const t: { SteamClient?: { Apps?: unknown } } = {};\n",              # type literal member
    "const w = window as unknown as { SteamClient?: unknown };\n",
    "declare global { interface Window { SteamClient?: unknown; NotificationStore?: unknown } }\n",
    "class ConnectionManager { constructor(readonly url: string) {} }\nnew ConnectionManager('x');\n",
    "import { RetryManager } from './retry';\nRetryManager.start();\n",
    "const ctrl = new AbortController();\nctrl.abort();\n",
    "for (const k in settings) out[k] = settings[k];\nObject.assign({}, out);\nObject.keys(out);\n",
    "const ws = new WebSocket(`ws://127.0.0.1:33771/api/ws?token=${encodeURIComponent(token)}`);\n",
    "const g = globalThis as { __bathysShimLoaded?: boolean };\ng.__bathysShimLoaded = true;\n",
    "setTimeout(open, 1000);\nwindow.addEventListener('vgp_onbuttondown', f);\n",
    "if (x.constructor === Object) f();\nconst n = x.constructor.name;\n",
    "const o = { eval: 1 };\n",
])
def test_legitimate_code_stays_clean(src):
    assert _errors(src, max_layer="L2") == {}


def test_global_dynamic_is_allowed_in_the_adapter_and_ties_it_to_the_contract():
    allow = Allowlist(fixture_contract())
    src = "// @layer L2-adapter\nconst w = globalThis as any;\nexport const get = (k: string) => w[k];\n"
    assert Counter(f.rule for f in lint_source(src, "a.ts", allow) if f.verdict == "error") == {"adapter-unchecked": 1}
    tied = src + 'import { CONTRACT } from "./contract.generated";\n'
    assert [f for f in lint_source(tied, "a.ts", allow) if f.verdict == "error"] == []
    l3 = "// @layer L3\nconst w = globalThis as any;\nexport const get = (k: string) => w[k];\n"
    assert [f for f in lint_source(l3, "a.ts", allow) if f.verdict == "error"] == []


def test_declaration_files_declare_and_do_not_access():
    allow = Allowlist(fixture_contract())
    dts = "declare const SteamClient: { Apps: Record<string, Function> };\nexport type S = typeof SteamClient;\n"
    assert lint_source(dts, "steam.d.ts", allow) == []


def test_realistic_shim_package_is_clean():
    rep = lint_paths([os.path.join(SHIM, "realistic")], C.load(C.DEFAULT_CONTRACT), max_layer="L2")
    assert rep["files"] == 3 and rep["summary"]["errors"] == 0, to_text(rep)
    assert rep["files_by_layer"] == {"L2-adapter": 1, "L2": 2}


def test_absurd_nesting_is_refused_not_crashed():
    allow = Allowlist(fixture_contract())
    for src in ("x = " + "`${" * 3000 + "1" + "}`" * 3000 + ";\n", "const s = `a ${ f(\n" * 3000):
        out = lint_source(src, "deep.ts", allow)
        assert [(f.rule, f.verdict) for f in out] == [("unparseable", "error")]


# ---------------------------------------------------------------- host-internal and plugin-callable lists
def _lists(methods=(), stores=(), callable_methods=(), callable_stores=()):
    from bathys_compat.lint import Lists
    return Lists({
        "host-internal": {"schema": "bathysphere.shim-host-internal/1",
                          "methods": {k: {"use": "x"} for k in methods},
                          "stores": {k: {"m": {"use": "x"}} for k in stores}},
        "plugin-callable": {"schema": "bathysphere.plugin-callable/1",
                            "methods": {k: {"reason": "x"} for k in callable_methods},
                            "stores": {k: {} for k in callable_stores}},
    })


def test_lists_rule_flags_contract_keys_and_stores_on_neither_list():
    allow = Allowlist(C.load(C.DEFAULT_CONTRACT))
    src = ('import { call, store } from "./adapter";\n'
           'call("Apps.SetAppLaunchOptions", 1, "x");\n'
           'call("Apps.RunGame", "1", "", -1, 100);\n'
           'store("SteamUIStore");\n'
           'store("appStore");\n'
           'call("System.GetOSType");\n')
    # without lists the contract alone decides: all clean
    assert [f for f in lint_source(src, "f.ts", allow) if f.verdict == "error"] == []
    lists = _lists(methods=["Apps.SetAppLaunchOptions"], stores=["SteamUIStore"],
                   callable_methods=["System.GetOSType"])
    out = [(f.rule, f.line, f.what) for f in lint_source(src, "f.ts", allow, lists=lists) if f.verdict == "error"]
    assert out == [("unlisted-method", 3, "Apps.RunGame"), ("unlisted-store", 5, "appStore")]
    assert "host-internal" in next(f.why for f in lint_source(src, "f.ts", allow, lists=lists)
                                   if f.rule == "unlisted-method")


def test_lists_rule_checks_the_adapters_static_names_and_skips_l3_files():
    allow = Allowlist(C.load(C.DEFAULT_CONTRACT))
    adapter = '// @layer L2-adapter\nexport const run = () => SteamClient.Apps.RunGame("1", "", -1, 100);\n'
    out = [(f.rule, f.what) for f in lint_source(adapter, "a.ts", allow, lists=_lists()) if f.verdict == "error"]
    assert out == [("unlisted-method", "Apps.RunGame")]
    l3 = '// @layer L3\ncall("Apps.RunGame");\nconst s = appStore;\n'
    assert [f for f in lint_source(l3, "l3.ts", allow, lists=_lists()) if f.verdict == "error"] == []


def test_committed_shim_is_on_its_lists_and_the_generated_module_is_exempt(tmp_path):
    from conftest import REPO_ROOT
    from bathys_compat.lint import Lists
    shim = os.path.join(REPO_ROOT, "packages", "shim")
    hi = os.path.join(shim, "src", "host-internal.json")
    pc = os.path.join(REPO_ROOT, "crates", "bathys-steam", "plugin-callable.json")
    lists = Lists.load(hi, pc)
    rep = lint_paths([shim], C.load(C.DEFAULT_CONTRACT), max_layer="L2", lists=lists)
    assert rep["summary"]["errors"] == 0, to_text(rep)
    assert rep["options"]["lists"] is True
    # every method and store on the host-internal list is one the shim names
    used = {f["what"].removeprefix("SteamClient.") for f in rep["findings"]
            if f["rule"] in ("steamclient-key", "steamclient", "store")
            and not f["file"].endswith("contract.generated.ts")}
    with open(hi, encoding="utf-8") as f:
        doc = json.load(f)
    assert set(doc["methods"]) | set(doc["stores"]) <= used
    # a copy of the generated module that differs from emit-ts output is linted like any file
    gen = os.path.join(shim, "src", "contract.generated.ts")
    with open(gen, encoding="utf-8") as f:
        text = f.read()
    stale = tmp_path / "contract.generated.ts"
    stale.write_text(text.replace("GENERATED FILE", "GENERATED  FILE", 1), encoding="utf-8")
    rep2 = lint_paths([str(stale)], C.load(C.DEFAULT_CONTRACT), max_layer="L2", lists=lists)
    assert errors(rep2)["unlisted-method"] > 100
    assert lint_paths([gen], C.load(C.DEFAULT_CONTRACT), max_layer="L2", lists=lists)["summary"]["errors"] == 0


def test_lists_are_checked_when_loaded(tmp_path):
    from bathys_compat.lint import ListError, Lists
    good = {"schema": "bathysphere.plugin-callable/1", "methods": {}, "stores": {}}
    for bad, msg in (({"schema": "bathysphere.shim-host-internal/2", "methods": {}, "stores": {}}, "schema"),
                     ({"schema": "bathysphere.shim-host-internal/1", "methods": [], "stores": {}}, "objects"),
                     ({"schema": "bathysphere.shim-host-internal/1", "methods": {"RunGame": {}}, "stores": {}},
                      "Namespace.Method"),
                     ({"schema": "bathysphere.shim-host-internal/1", "methods": {"Apps.Rİ": {}}, "stores": {}},
                      "Namespace.Method"),
                     ({"schema": "bathysphere.shim-host-internal/1", "methods": {}, "stores": {"x": []}}, "store")):
        with pytest.raises(ListError, match=msg):
            Lists({"host-internal": bad, "plugin-callable": good})
    hi = tmp_path / "hi.json"
    hi.write_text("{", encoding="utf-8")
    with pytest.raises(ListError):
        Lists.load(str(hi), str(hi))


def test_cli_lint_with_lists(tmp_path, capsys):
    from conftest import REPO_ROOT
    shim = os.path.join(REPO_ROOT, "packages", "shim")
    hi = os.path.join(shim, "src", "host-internal.json")
    pc = os.path.join(REPO_ROOT, "crates", "bathys-steam", "plugin-callable.json")
    assert main(["lint", shim, "--max-layer", "L2", "--host-internal", hi, "--plugin-callable", pc]) == 0
    with open(hi, encoding="utf-8") as f:
        doc = json.load(f)
    del doc["methods"]["Apps.SetAppLaunchOptions"]
    minus = tmp_path / "hi.json"
    minus.write_text(json.dumps(doc), encoding="utf-8")
    capsys.readouterr()
    assert main(["lint", shim, "--max-layer", "L2", "--host-internal", str(minus), "--plugin-callable", pc]) == 1
    assert "[unlisted-method] Apps.SetAppLaunchOptions" in capsys.readouterr().out
    assert main(["lint", shim, "--host-internal", hi]) == 2
