# SPDX-License-Identifier: GPL-2.0-or-later
import copy
import json

from bathys_compat import contract as C
from bathys_compat.check import compare, to_markdown, to_text
from bathys_compat.cli import main

from conftest import fixture_contract


def test_identical_contracts_pass():
    c = fixture_contract("w1-pretty")
    r = compare(c, copy.deepcopy(c))
    assert r["ok"] and r["breaking_count"] == 0
    assert "PASS" in to_text(r)


def test_pretty_and_minified_builds_agree():
    assert compare(fixture_contract("w1-pretty"), fixture_contract("w2-minified"))["ok"]


def test_removed_method():
    r = compare(fixture_contract("w2-minified"), fixture_contract("w3-removed"))
    assert not r["ok"]
    assert r["breaking"]["methods_removed"] == ["Apps.SetAppHidden"]
    assert "removed method      SteamClient.Apps.SetAppHidden" in to_text(r)


def test_arity_change():
    r = compare(fixture_contract("w3-removed"), fixture_contract("w4-arity"))
    assert not r["ok"] and r["breaking_count"] == 1
    assert r["breaking"]["arity_changed"] == [{"method": "Downloads.QueueAppUpdate", "old": [1], "new": [2]}]
    assert "SteamClient.Downloads.QueueAppUpdate: [1] -> [2]" in to_text(r)


def test_renumbered_gamepad_button():
    r = compare(fixture_contract("w4-arity"), fixture_contract("w5-renumbered"))
    assert not r["ok"]
    assert r["breaking"]["gamepad_button_renumbered"] == [
        {"name": "DIR_DOWN", "old": 10, "new": 9}, {"name": "DIR_UP", "old": 9, "new": 10}]
    assert r["additions"]["gamepad_button"] == ["DIR_LEFT"]       # an addition alone would be fine
    assert "DIR_UP renumbered 9 -> 10" in to_text(r)
    md = to_markdown(r)
    assert "**FAIL**" in md and "| GamepadButton renumbered | `DIR_UP` | 9 → 10 |" in md


def test_additions_are_fine():
    old = fixture_contract()
    new = copy.deepcopy(old)
    new["methods"]["Apps.NewThing"] = {"arity": [1]}
    new["vgp_events"].append("vgp_onnew")
    new["gamepad_button"]["EXTRA"] = 99
    new["methods"]["Apps.SetAppHidden"] = {"arity": [2]}    # arity observed for the first time
    old["stores"].remove("friendStore")
    r = compare(old, new)
    assert r["ok"]
    assert r["additions"]["methods"] == ["Apps.NewThing"]
    assert r["additions"]["stores"] == ["friendStore"]
    assert r["additions"]["arity_now_observed"] == [{"method": "Apps.SetAppHidden", "new": [2]}]
    assert "Additions (allowed)" in to_text(r)


def test_removed_store_and_vgp_break():
    old = fixture_contract()
    new = copy.deepcopy(old)
    new["stores"].remove("appStore")
    new["vgp_events"].remove("vgp_onok")
    del new["gamepad_button"]["OPTIONS"]
    r = compare(old, new)
    assert r["breaking"]["stores_removed"] == ["appStore"]
    assert r["breaking"]["vgp_events_removed"] == ["vgp_onok"]
    assert r["breaking"]["gamepad_button_removed"] == ["OPTIONS"]
    assert r["breaking_count"] == 3


def test_warnings_do_not_fail():
    old = fixture_contract()
    new = copy.deepcopy(old)
    new["methods"]["Apps.RunGame"] = {"arity": []}           # Valve stopped calling it directly
    new["gamepad_button"]["ALIAS_OK"] = 1
    r = compare(old, new)
    assert r["ok"]
    assert r["warnings"]["arity_unobservable"] == [{"method": "Apps.RunGame", "old": [4]}]
    assert r["warnings"]["gamepad_button_value_reused"] == [{"name": "ALIAS_OK", "value": 1, "same_as": "OK"}]
    assert "can no longer be verified" in to_text(r)


def test_cli_exit_codes_and_reports(tmp_path, capsys):
    a, b = tmp_path / "a.json", tmp_path / "b.json"
    C.save(fixture_contract("w3-removed"), str(a))
    C.save(fixture_contract("w4-arity"), str(b))
    assert main(["check", "--old", str(a), "--new", str(a)]) == 0
    md, js = tmp_path / "out" / "check.md", tmp_path / "out" / "check.json"
    assert main(["check", "--old", str(a), "--new", str(b), "--markdown", str(md), "--json", str(js)]) == 1
    out = capsys.readouterr().out
    assert "FAIL: 1 breaking change(s)" in out
    assert json.loads(js.read_text())["breaking"]["arity_changed"][0]["method"] == "Downloads.QueueAppUpdate"
    assert "Downloads.QueueAppUpdate" in md.read_text()
    bad = tmp_path / "bad.json"
    bad.write_text('{"schema": "nope"}')
    assert main(["check", "--old", str(a), "--new", str(bad)]) == 2        # cannot run: never a pass
    assert main(["check", "--old", str(a), "--new", str(tmp_path / "missing.json")]) == 2



def test_arity_order_and_duplicates_do_not_matter():
    old = fixture_contract("w1-pretty")
    new = copy.deepcopy(old)
    old["methods"]["Apps.RunGame"]["arity"] = [4, 3]
    new["methods"]["Apps.RunGame"]["arity"] = [3, 4, 4]
    assert compare(old, new)["ok"]


def test_unexpected_failure_is_exit_2_never_1(tmp_path, monkeypatch, capsys):
    from bathys_compat import check as check_mod
    p = tmp_path / "c.json"
    C.save(fixture_contract("w1-pretty"), str(p))

    def boom(*a):
        raise KeyError("surprise")
    monkeypatch.setattr(check_mod, "compare", boom)
    assert main(["check", "--old", str(p), "--new", str(p)]) == 2
    assert "internal error" in capsys.readouterr().err
