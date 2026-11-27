# SPDX-License-Identifier: GPL-2.0-or-later
import pytest

from bathys_compat.builds import FactsReader, dir_build
from bathys_compat.contract import CORE_STORES
from bathys_compat.facts import (BuildFacts, class_maps, css_classes, extract_facts, gamepad_enum_defs,
                                 is_hashed_class)

from conftest import build_path


def facts(name, l3=True):
    return FactsReader().facts(dir_build(build_path(name)), l3=l3)


def test_pretty_build_facts():
    f = facts("w1-pretty")
    assert f.bundler == "webpack"
    assert f.js_files == 2
    assert f.arity == {
        "Apps.ContinueGameAction": {2},        # the log string "SteamClient.Apps.ContinueGameAction( " is no call
        "Apps.InternalOnly": {2},
        "Apps.RunGame": {4},                   # trailing comma in the pretty file, none in library.js
        "Apps.ScanForInstalledNonSteamApps": {0},   # optional chaining SteamClient.Apps?.X()
        "Apps.SetAppLaunchOptions": {2},       # template literal with ${} and commas
        "Downloads.QueueAppUpdate": {1},       # f(\n  e,\n)
        "Input.TriggerHapticPulse": {3},
        "URL.ExecuteSteamURL": {1},            # regex literal with , and ()
        "Window.BringToFront": {0},            # SteamClient?.Window?.BringToFront?.()
        "Window.SetWindowIcon": {2},           # chain split across lines
    }
    assert f.spread == {"Apps.RaiseWindowForGame"}
    assert "Apps.SetAppHidden" in f.steamclient and "Apps.SetAppHidden" not in f.arity   # referenced, not called
    assert f.call_sites["Apps.RunGame"] == 2
    assert f.namespaces == {"Apps", "Downloads", "Input", "URL", "Window"}
    assert set(CORE_STORES) <= f.globals          # window.X =, window["X"] =, globalThis.X =, defineProperty
    assert f.vgp == {"vgp_onbuttondown", "vgp_onok", "vgp_oncancel", "vgp_onfocus"}
    # the second enum reuses the parameter name `e` and must not be merged into GamepadButton
    assert f.gamepad_button() == {"INVALID": 0, "OK": 1, "CANCEL": 2, "SECONDARY": 3, "OPTIONS": 4,
                                  "BUMPER_LEFT": 5, "BUMPER_RIGHT": 6, "TRIGGER_LEFT": 7, "TRIGGER_RIGHT": 8,
                                  "DIR_UP": 9, "DIR_DOWN": 10}
    assert sorted(sorted(m) for m in f.classmaps) == [["AppDetailsContainer", "AppDetailsRoot"],
                                                      ["HeaderLoaded", "TopCapsule"]]


def test_minified_build_has_identical_facts():
    a, b = facts("w1-pretty").to_json(), facts("w2-minified").to_json()
    a.pop("js_bytes"), b.pop("js_bytes")
    assert a == b


def test_vite_build():
    f = facts("v6-vite")
    assert f.bundler == "vite"
    assert f.classmaps == []
    assert f.arity["Downloads.QueueAppUpdate"] == {2}
    assert f.gamepad_button()["DIR_UP"] == 10
    assert "Apps.ContinueGameAction" in f.arity and f.arity["Apps.ContinueGameAction"] == {2}


def test_l3_facts_are_optional():
    assert facts("w1-pretty", l3=False).classmaps is None


def test_facts_json_roundtrip():
    f = facts("w1-pretty")
    g = BuildFacts.from_json(f.to_json())
    assert g.to_json() == f.to_json()
    stale = dict(f.to_json(), facts_version=-1)
    with pytest.raises(ValueError):
        BuildFacts.from_json(stale)


def test_localization_and_licenses_are_not_ui_code():
    f = extract_facts([
        ("localization/x.js", b"SteamClient.Apps.RunGame(1)"),
        ("licenses.js", b"SteamClient.Apps.RunGame(1)"),
        ("a/licenses.js", b"SteamClient.Apps.RunGame(1)"),
        ("ui.mjs", b"SteamClient.Apps.Other(1, 2)"),
        ("notes.txt", b"SteamClient.Apps.Txt(1)"),
    ])
    assert f.steamclient == {"Apps.Other"}
    assert f.bundler == "unknown"


def test_gamepad_conflict_fails_closed():
    js = ('var a=function(e){return e[e.OK=1]="OK",e[e.CANCEL=2]="CANCEL",e[e.BUMPER_LEFT=5]="BUMPER_LEFT",'
          'e[e.DIR_UP=9]="DIR_UP",e}({});\nvar b=function(t){return t[t.OK=1]="OK",t[t.CANCEL=2]="CANCEL",'
          't[t.BUMPER_LEFT=6]="BUMPER_LEFT",t[t.DIR_UP=9]="DIR_UP",t}({});')
    defs = gamepad_enum_defs(js)
    assert len(defs) == 2
    with pytest.raises(ValueError, match="conflicting GamepadButton"):
        BuildFacts(gamepad_defs=defs).gamepad_button()
    # identical or prefix-compatible definitions merge
    assert BuildFacts(gamepad_defs=[{"OK": 1}, {"OK": 1, "CANCEL": 2}]).gamepad_button() == {"OK": 1, "CANCEL": 2}


def test_css_classes():
    css = ('/* .commented */ .a, .b > .c { x: ".notaclass" }\n'
           '.d[title=\\"q\\"] .e { }\n'            # escaped quotes outside a string
           '@media (max-width: 1px) { .f { } }\n'
           '.g { background: url(x.png) } .h:hover{}')
    assert css_classes(css) == {"a", "b", "c", "d", "e", "f", "g", "h"}


@pytest.mark.parametrize("name,hashed", [
    ("_3xkLvtNgoFrIOhDY1bEsXn", True),     # webpack-era hash
    ("_x8Kd2mQ9pLw-", True),               # Vite-era hash
    ("buttonBack___1mlaL", True),          # pre-hashed third-party
    ("gamepaddialog_Field", False),
    ("DialogButton", False),
    ("averyveryverylongreadablename", False),
])
def test_is_hashed_class(name, hashed):
    assert is_hashed_class(name) is hashed


def test_class_maps_need_two_consecutive_hashed_entries():
    hashed = {"_3xkLvtNgoFrIOhDY1bEsXn", "_1aBcDeFgHiJkLmNoPqR9s"}
    js = ('a={One:"_3xkLvtNgoFrIOhDY1bEsXn",Two:"_1aBcDeFgHiJkLmNoPqR9s"};'
          'b={Solo:"_3xkLvtNgoFrIOhDY1bEsXn",Plain:"readable"};')
    assert class_maps(js, hashed) == {frozenset({"One", "Two"})}


def test_call_sites_inside_template_substitutions_and_after_postfix():
    js = (b"async function c(e,t){return `ws://${e}:${t}?secret=${await SteamClient.OpenVR.GetWebSecret()}`}\n"
          b"var s = `SteamClient.Apps.RunGame( ${x} )`;\n"            # template text: a mention, not a call
          b"for(;;)SteamClient.Input.SetVibration(i++/2,j/3);\n")      # postfix ++ then a division
    f = extract_facts([("ui.js", js)])
    assert f.arity == {"OpenVR.GetWebSecret": {0}, "Input.SetVibration": {2}}
    assert "Apps.RunGame" in f.steamclient and "Apps.RunGame" not in f.arity
