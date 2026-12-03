# SPDX-License-Identifier: GPL-2.0-or-later
import os
import shutil

import pytest

from bathys_compat.dfl import DflError, DflSource, class_filters, parse_interfaces, typed_methods

from conftest import DFL, git

EXPECTED = {
    "Apps.RunGame", "Apps.ScanForInstalledNonSteamApps", "Apps.SetAppHidden", "Apps.ContinueGameAction",
    "Apps.RaiseWindowForGame", "Apps.SetAppLaunchOptions", "Apps.RegisterForAppDetails",
    "Apps.RegisterForMessages",        # generic method <T extends string>(...)
    "Apps.OnShortcutChanged",          # function-typed optional property
    "Apps.NotUsedByValve",
    "Downloads.QueueAppUpdate", "Downloads.PauseAppUpdate",   # 2-space indentation
    "Input.TriggerHapticPulse",        # inherited through `extends`, imported under an alias
    "Input.SetControllerRumble",
    "System.CopyFile",                 # nested namespaces (System.UI) are not top-level methods
    "UI.GetDesiredSteamUIWindows",     # not merged with system/UI.ts's interface of the same name
    "URL.ExecuteSteamURL",
    "Window.BringToFront", "Window.SetWindowIcon",
}


def test_typed_methods(dfl_typed):
    assert dfl_typed == EXPECTED
    # commented-out code and doc comments are not typings
    assert "Apps.DownloadMovie" not in dfl_typed and "Apps.NotAMethod" not in dfl_typed
    assert "UI.CloseGameWindow" not in dfl_typed


def test_meta():
    assert DflSource(DFL).meta() == {"package": "@decky/ui", "version": "0.0.0-fixture", "commit": None}


def test_parse_interfaces_members():
    src = """
    export interface X extends Base<number>, Other {
        a(): void;
        b<T>(x: T): T;
        c?: (y: number) => void;
        d: Promise<string>;
        readonly e: (z: string) => number;
        f(
            cb: (inner: number) => void,
        ): void;
        "quoted": number;
    }
    """
    i = parse_interfaces(src)["X"]
    assert i.methods == {"a", "b", "c", "e", "f"}
    assert set(i.properties) == {"d"}
    assert i.extends == ["Base", "Other"]


def test_class_filters():
    f = class_filters(DflSource(DFL))
    assert [(x["all_of"], x["none_of"]) for x in f] == [
        (["TopCapsule"], []),
        (["HeaderLoaded"], ["Unrelated"]),
        (["Title", "quick-access-menu"], []),
    ]
    assert [x["id"] for x in f] == ["TopCapsule", "HeaderLoaded-Unrelated", "Title+quick-access-menu"]
    assert f[0]["source"] == "src/utils/static-classes.ts:4"


def test_reads_a_git_revision(tmp_path):
    repo = tmp_path / "dfl"
    shutil.copytree(DFL, repo)
    git("init", "-q", cwd=str(repo))
    git("add", "-A", cwd=str(repo))
    git("commit", "-q", "-m", "v1", cwd=str(repo))
    rev = git("rev-parse", "HEAD", cwd=str(repo)).strip()
    # change the work tree after the commit: a rev read must not see it
    p = repo / "src" / "globals" / "steam-client" / "URL.ts"
    p.write_text("export interface URL {\n    ExecuteSteamURL(url: string): void;\n    Added(): void;\n}\n")
    assert "URL.Added" in typed_methods(DflSource(str(repo)))
    at_rev = DflSource(str(repo), rev)
    assert at_rev.commit == rev and at_rev.meta()["commit"] == rev
    assert typed_methods(at_rev) == EXPECTED
    assert len(class_filters(at_rev)) == 3


def test_missing_typings_fail(tmp_path):
    os.makedirs(tmp_path / "src" / "globals" / "steam-client")
    (tmp_path / "src" / "globals" / "steam-client" / "index.ts").write_text("export const x = 1;\n")
    with pytest.raises(DflError):
        typed_methods(DflSource(str(tmp_path)))
    with pytest.raises(DflError):
        typed_methods(DflSource(str(tmp_path / "nope")))
