# SPDX-License-Identifier: GPL-2.0-or-later
"""Evidence for breaking L2 items: Valve's call sites, moved and similar names."""
import json

from bathys_compat import check as check_mod, contract as C, l2evidence
from bathys_compat.builds import dir_build, iter_dir_files
from bathys_compat.cli import main

from conftest import build_path, fixture_contract


def files(js: str, name="ui.js"):
    return [(name, js.encode())]


def test_call_sites_moved_and_similar_names():
    r = {"breaking": {"methods_removed": ["Apps.SetAppHidden"], "arity_changed": [
        {"method": "Downloads.QueueAppUpdate", "old": [1], "new": [2]}], "stores_removed": ["friendStore"],
        "vgp_events_removed": ["vgp_onbuttondown"], "gamepad_button_removed": ["OK"],
        "gamepad_button_renumbered": []}, "warnings": {"arity_unobservable": [{"method": "User.ForceShutdown",
                                                                               "old": [0]}]}}
    js = ("function a(e){\n  SteamClient.Downloads.QueueAppUpdate(e, window.x);\n"
          "  SteamClient.Downloads.QueueAppUpdate(...args);\n"
          "  SteamClient.Library.SetAppHidden(e, !0);\n  log(\"SteamClient.User.ForceShutdown(\");\n"
          "  const f = SteamClient.User.ForceShutdown;\n  window.friendsStore = {};\n  on('vgp_onbuttonup');\n}\n"
          "var g=function(e){return e[e.INVALID=0]=\"INVALID\",e[e.OKAY=1]=\"OKAY\",e[e.CANCEL=2]=\"CANCEL\","
          "e[e.BUMPER_LEFT=3]=\"BUMPER_LEFT\",e[e.DIR_UP=4]=\"DIR_UP\",e}({});\n")
    ev = l2evidence.collect(files(js), r, {"gamepad_button": {"OKAY": 1, "CANCEL": 2}})
    calls = ev["methods"]["Downloads.QueueAppUpdate"]["calls"]
    assert [(c["args"], c["spread"], c["count"]) for c in calls] == [(2, False, 1), (None, True, 1)]
    site = calls[0]["sites"][0]
    assert (site["file"], site["line"], site["column"]) == ("ui.js", 2, 3)
    assert site["snippet"].startswith("SteamClient.Downloads.QueueAppUpdate(e, window.x)")
    moved = ev["methods"]["Apps.SetAppHidden"]["moved_to"]
    assert [(m["method"], m["line"]) for m in moved] == [("Library.SetAppHidden", 4)]
    refs = ev["methods"]["User.ForceShutdown"]["references"]
    assert [x["line"] for x in refs] == [5, 6]          # the string mention and the plain reference
    assert ev["stores"]["friendStore"]["similar"] == ["friendsStore"]
    assert ev["vgp_events"]["vgp_onbuttondown"]["similar"] == ["vgp_onbuttonup"]
    assert ev["gamepad_button"]["OK"] == {"definition": None, "similar": ["OKAY"]}


def test_check_cli_writes_evidence(tmp_path, capsys):
    old, new = tmp_path / "old.json", tmp_path / "new.json"
    C.save(fixture_contract("w3-removed"), str(old))
    C.save(fixture_contract("w4-arity"), str(new))
    out = tmp_path / "check.json"
    md = tmp_path / "check.md"
    assert main(["check", "--old", str(old), "--new", str(new), "--steamui", build_path("w4-arity"),
                 "--json", str(out), "--markdown", str(md)]) == 1
    rep = json.loads(out.read_text())
    site = rep["evidence"]["methods"]["Downloads.QueueAppUpdate"]["calls"][0]["sites"][0]
    assert site["file"] == "ui.js" and site["args"] == 2
    assert rep["evidence_build"]["source"] == "dir"
    assert "2 args x1 e.g. `ui.js:" in md.read_text()
    assert "[2 args x1 e.g. ui.js:" in capsys.readouterr().out
    # nothing breaking: no build is read
    assert main(["check", "--old", str(new), "--new", str(new), "--steamui", str(tmp_path / "missing")]) == 0


def test_evidence_matches_the_contract_counts_on_a_fixture_build():
    b = dir_build(build_path("w4-arity"))
    r = check_mod.compare(fixture_contract("w3-removed"), fixture_contract("w4-arity"))
    ev = l2evidence.collect(iter_dir_files(b, l3=False), r, fixture_contract("w4-arity"))
    for a in r["breaking"]["arity_changed"]:
        got = sorted(c["args"] for c in ev["methods"][a["method"]]["calls"] if not c["spread"])
        assert got == a["new"]
