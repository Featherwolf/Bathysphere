# SPDX-License-Identifier: GPL-2.0-or-later
import copy
import json

import pytest

from bathys_compat import contract as C
from bathys_compat.builds import Build
from bathys_compat.facts import BuildFacts

from conftest import PKG, fixture_contract


def test_contract_from_fixture_build(fx_contract):
    c = fx_contract
    assert c["schema"] == C.SCHEMA
    assert c["methods"] == {
        "Apps.ContinueGameAction": {"arity": [2]},
        "Apps.RaiseWindowForGame": {"arity": [], "spread": True},
        "Apps.RunGame": {"arity": [4]},
        "Apps.ScanForInstalledNonSteamApps": {"arity": [0]},
        "Apps.SetAppHidden": {"arity": []},
        "Apps.SetAppLaunchOptions": {"arity": [2]},
        "Downloads.QueueAppUpdate": {"arity": [1]},
        "Input.TriggerHapticPulse": {"arity": [3]},
        "URL.ExecuteSteamURL": {"arity": [1]},
        "Window.BringToFront": {"arity": [0]},
        "Window.SetWindowIcon": {"arity": [2]},
    }
    # typed but not referenced by the build, and referenced but not typed, are both out
    assert "Apps.NotUsedByValve" not in c["methods"] and "Apps.InternalOnly" not in c["methods"]
    assert c["stores"] == C.CORE_STORES
    assert c["vgp_events"] == ["vgp_onbuttondown", "vgp_oncancel", "vgp_onfocus", "vgp_onok"]
    assert c["gamepad_button"]["DIR_UP"] == 9
    assert c["steam_build"]["clstamp"] == "1001" and c["steam_build"]["bundler"] == "webpack"
    assert c["typings"] == {"package": "@decky/ui", "version": "0.0.0-fixture", "commit": None, "typed_methods": 19}
    C.validate(c)


def test_dumps_is_stable_and_loads_back(tmp_path, fx_contract):
    p = tmp_path / "c.json"
    C.save(fx_contract, str(p))
    text = p.read_text()
    assert text == C.dumps(fixture_contract())
    assert '    "Apps.RunGame": {"arity": [4]},\n' in text     # one method per line: readable diffs
    assert C.load(str(p)) == json.loads(text) == fx_contract


@pytest.mark.parametrize("mutate,msg", [
    (lambda c: c.update(schema="other"), "schema"),
    (lambda c: c.update(methods={}), "non-empty"),
    (lambda c: c["methods"].update({"NoDot": {"arity": []}}), "bad method key"),
    (lambda c: c["methods"].update({"A.B": {"arity": [-1]}}), "non-negative"),
    (lambda c: c["methods"].update({"A.B": {"arity": [True]}}), "non-negative"),
    (lambda c: c["methods"].update({"A.B": {"arity": [], "spread": "yes"}}), "spread"),
    (lambda c: c.update(stores=["notAStore"]), "outside the SPEC"),
    (lambda c: c.update(vgp_events="vgp_onok"), "vgp_events"),
    (lambda c: c.update(gamepad_button={}), "gamepad_button"),
    (lambda c: c.update(gamepad_button={"OK": "1"}), "gamepad_button"),
    # names end up in markdown job summaries and TypeScript: identifiers only
    (lambda c: c["methods"].update({"A.B\n| x |": {"arity": []}}), "bad method key"),
    (lambda c: c["methods"].update({"A.B C": {"arity": []}}), "bad method key"),
    (lambda c: c.update(vgp_events=["vgp_ok", "<img src=x>"]), "vgp event"),
    (lambda c: c.update(namespaces=["Apps", "A pps"]), "namespace"),
    (lambda c: c.update(gamepad_button={"OK": 1, "ok\n": 2}), "UPPER_CASE"),
    (lambda c: c["typings"].update(version=["5"]), "typings.version"),
])
def test_validate_rejects(fx_contract, mutate, msg):
    c = copy.deepcopy(fx_contract)
    mutate(c)
    with pytest.raises(C.ContractError, match=msg):
        C.validate(c)


def test_load_errors(tmp_path):
    with pytest.raises(C.ContractError, match="invalid JSON"):
        (tmp_path / "x.json").write_text("{")
        C.load(str(tmp_path / "x.json"))
    with pytest.raises(C.ContractError):
        C.load(str(tmp_path / "missing.json"))


def test_refuses_empty_or_incomplete_contracts():
    b = Build(id="x", commit=None, date=None, clstamp="1", source="dir", path="/x")
    f = BuildFacts(steamclient={"Apps.RunGame"}, gamepad_defs=[{"OK": 1}])
    with pytest.raises(C.ContractError, match="empty contract"):
        C.build_contract(b, f, {"Other.Thing"}, {})
    with pytest.raises(C.ContractError, match="GamepadButton"):
        C.build_contract(b, BuildFacts(steamclient={"Apps.RunGame"}), {"Apps.RunGame"}, {})


def test_committed_contract_is_valid():
    c = C.load(C.DEFAULT_CONTRACT)
    assert C.DEFAULT_CONTRACT.startswith(PKG)
    assert len(c["methods"]) > 500
    assert c["stores"] == C.CORE_STORES
    assert c["gamepad_button"]["INVALID"] == 0 and c["gamepad_button"]["DIR_UP"] == 9
    assert all(v.startswith("vgp_") for v in c["vgp_events"])
