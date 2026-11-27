# SPDX-License-Identifier: GPL-2.0-or-later
"""Shared fixtures: synthetic Steam builds, a synthetic @decky/ui, git repos built from them."""
import os
import shutil
import subprocess

import pytest

from bathys_compat import contract as contract_mod
from bathys_compat.builds import FactsReader, dir_build
from bathys_compat.dfl import DflSource, typed_methods

HERE = os.path.dirname(os.path.abspath(__file__))
FIXTURES = os.path.join(HERE, "fixtures")
BUILDS = os.path.join(FIXTURES, "builds")
DFL = os.path.join(FIXTURES, "dfl")
SHIM = os.path.join(FIXTURES, "shim")
L3_SET = os.path.join(FIXTURES, "l3-set.json")
PKG = os.path.dirname(HERE)
REPO_ROOT = os.path.dirname(os.path.dirname(PKG))
# Oldest first: pretty webpack, the same minified, a removed method, an arity change,
# a renumbered GamepadButton, then the same UI built with Vite.
BUILD_ORDER = ["w1-pretty", "w2-minified", "w3-removed", "w4-arity", "w5-renumbered", "v6-vite"]


def build_path(name):
    return os.path.join(BUILDS, name)


def git(*args, cwd=None, env=None):
    e = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.invalid", GIT_COMMITTER_NAME="t",
             GIT_COMMITTER_EMAIL="t@example.invalid", GIT_CONFIG_NOSYSTEM="1", HOME=cwd or os.getcwd())
    if env:
        e.update(env)
    # The stat cache must notice same-size rewrites (e.g. changelist.txt 1003 -> 1004), whatever
    # the machine's git config says about checkStat/trustctime.
    return subprocess.run(["git", "-c", "core.checkStat=default", "-c", "core.trustctime=true", *args], cwd=cwd,
                          env=e, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout.decode()


def make_steamtracking(root, names=BUILD_ORDER, *, start_day=1):
    """A SteamTracking-shaped repo: each build is a commit replacing ClientExtracted/steamui,
    with an unrelated commit in between (which is not a build)."""
    os.makedirs(root)
    git("init", "-q", "-b", "master", cwd=root)
    with open(os.path.join(root, "README.md"), "w") as f:
        f.write("fixture\n")
    git("add", "-A", cwd=root)
    date = f"2026-01-{start_day:02d}T00:00:00+00:00"
    git("commit", "-q", "-m", "init", cwd=root, env={"GIT_AUTHOR_DATE": date, "GIT_COMMITTER_DATE": date})
    commits = []
    for i, name in enumerate(names):
        dst = os.path.join(root, "ClientExtracted", "steamui")
        shutil.rmtree(dst, ignore_errors=True)
        shutil.copytree(build_path(name), dst, copy_function=shutil.copyfile)
        date = f"2026-01-{start_day + 2 * i + 1:02d}T00:00:00+00:00"
        env = {"GIT_AUTHOR_DATE": date, "GIT_COMMITTER_DATE": date}
        git("add", "-A", cwd=root)
        git("commit", "-q", "-m", f"build {name}", cwd=root, env=env)
        commits.append(git("rev-parse", "HEAD", cwd=root).strip())
        with open(os.path.join(root, "store.txt"), "a") as f:   # a non-build commit
            f.write(name + "\n")
        date = f"2026-01-{start_day + 2 * i + 2:02d}T00:00:00+00:00"
        git("add", "-A", cwd=root)
        git("commit", "-q", "-m", "web files", cwd=root,
            env={"GIT_AUTHOR_DATE": date, "GIT_COMMITTER_DATE": date})
    return commits


@pytest.fixture(scope="session")
def dfl_typed():
    return typed_methods(DflSource(DFL))


def fixture_contract(name="w1-pretty"):
    b = dir_build(build_path(name))
    facts = FactsReader().facts(b)
    src = DflSource(DFL)
    return contract_mod.build_contract(b, facts, typed_methods(src), src.meta())


@pytest.fixture()
def fx_contract():
    return fixture_contract()


@pytest.fixture()
def fx_contract_path(tmp_path):
    p = tmp_path / "contract.json"
    contract_mod.save(fixture_contract(), str(p))
    return str(p)


@pytest.fixture(scope="session")
def steamtracking(tmp_path_factory):
    root = str(tmp_path_factory.mktemp("st") / "SteamTracking")
    commits = make_steamtracking(root)
    return root, commits
