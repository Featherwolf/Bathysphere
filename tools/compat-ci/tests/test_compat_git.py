# SPDX-License-Identifier: GPL-2.0-or-later
"""Builds from a SteamTracking-shaped git repo, partial clones, fetch-builds."""
import json
import os
import shutil

import pytest

from bathys_compat import builds as builds_mod
from bathys_compat import contract as C
from bathys_compat import fetch
from bathys_compat.builds import STEAMUI, FactsReader, build_at, list_builds, newest_build
from bathys_compat.cli import main
from bathys_compat.dfl import DflSource, typed_methods
from bathys_compat.gitio import GitError, GitRepo

from conftest import DFL, git, make_steamtracking


def allow_partial_fetches(repo):
    git("config", "uploadpack.allowFilter", "true", cwd=repo)
    git("config", "uploadpack.allowAnySHA1InWant", "true", cwd=repo)


def test_build_commits_only(steamtracking):
    root, commits = steamtracking
    repo = GitRepo(root)
    bs = list_builds(repo)
    assert [b.commit for b in bs] == commits                       # "web files" commits are not builds
    assert [b.date[:10] for b in bs] == ["2026-01-02", "2026-01-04", "2026-01-06", "2026-01-08", "2026-01-10",
                                         "2026-01-12"]
    assert newest_build(repo).commit == commits[-1]
    assert list_builds(repo, commits[2])[-1].commit == commits[2]
    assert not repo.is_partial()


def test_facts_from_git_and_cache(steamtracking, tmp_path, monkeypatch):
    root, commits = steamtracking
    repo = GitRepo(root)
    b = build_at(repo, commits[3])
    r = FactsReader(repo, str(tmp_path / "cache"))
    f = r.facts(b)
    assert b.clstamp == "1004"
    assert f.arity["Downloads.QueueAppUpdate"] == {2}
    assert len(os.listdir(tmp_path / "cache")) == 1

    def boom(*a, **k):
        raise AssertionError("cache not used")
    monkeypatch.setattr(builds_mod, "extract_facts", boom)
    b2 = build_at(repo, commits[3])
    assert r.facts(b2).to_json() == f.to_json() and b2.clstamp == "1004"


def test_build_contract_cli_on_git(steamtracking, tmp_path, capsys):
    root, commits = steamtracking
    out = tmp_path / "c.json"
    assert main(["build-contract", "--steamtracking", root, "--dfl", DFL, "--out", str(out), "--offline"]) == 0
    c = C.load(str(out))
    assert c["steam_build"]["commit"] == commits[-1] and c["steam_build"]["clstamp"] == "1006"
    assert c["steam_build"]["bundler"] == "vite"
    assert main(["build-contract", "--steamtracking", root, "--rev", commits[0], "--dfl", DFL, "--out", str(out)]) == 0
    c0 = C.load(str(out))
    assert c0["steam_build"]["clstamp"] == "1001" and "Apps.SetAppHidden" in c0["methods"]
    assert "contract: CLSTAMP 1001" in capsys.readouterr().err
    assert main(["build-contract", "--steamtracking", str(tmp_path), "--dfl", DFL, "--out", str(out)]) == 2
    assert main(["build-contract", "--steamtracking", root, "--rev", "nope", "--dfl", DFL, "--out", str(out)]) == 2


def test_shallow_boundary_is_not_a_build(steamtracking, tmp_path):
    root, commits = steamtracking
    shallow = str(tmp_path / "shallow")
    git("clone", "-q", "--depth", "2", "--no-checkout", f"file://{root}", shallow, cwd=str(tmp_path))
    repo = GitRepo(shallow)
    assert repo.shallow_boundary() == {commits[-1]}        # HEAD~1 is the build v6 commit, at the boundary
    assert list_builds(repo) == []
    b = newest_build(repo)                                 # falls back to the tree at HEAD
    assert b.commit != commits[-1]
    f = FactsReader(repo).facts(b)
    assert b.clstamp == "1006" and f.bundler == "vite"


@pytest.fixture()
def remote(tmp_path):
    """A SteamTracking-like 'remote' and a decky-frontend-lib 'remote', served over file://."""
    st = str(tmp_path / "remote-st")
    commits = make_steamtracking(st)
    allow_partial_fetches(st)
    dfl = str(tmp_path / "remote-dfl")
    shutil.copytree(DFL, dfl)
    git("init", "-q", cwd=dfl)
    git("add", "-A", cwd=dfl)
    git("commit", "-q", "-m", "typings", cwd=dfl)
    allow_partial_fetches(dfl)
    rev = git("rev-parse", "HEAD", cwd=dfl).strip()
    sources = tmp_path / "sources.json"
    sources.write_text(json.dumps({"steamtracking": {"url": f"file://{st}"},
                                   "decky_frontend_lib": {"url": f"file://{dfl}", "rev": rev}}))
    return {"st": st, "commits": commits, "dfl": dfl, "dfl_rev": rev, "sources": str(sources)}


def test_fetch_builds_partial_clone(remote, tmp_path):
    dest = str(tmp_path / "SteamTracking")
    dfl_dest = str(tmp_path / "dfl")
    res = fetch.run(dest, since="2025-01-01", prefetch="latest", dfl_dest=dfl_dest, sources_path=remote["sources"],
                    log=lambda *_: None)
    commits = remote["commits"]
    assert res["builds_in_history"] == 6
    assert res["newest_build"] == {"commit": commits[-1], "date": "2026-01-12T00:00:00+00:00", "clstamp": "1006"}
    assert res["blobs_fetched"] > 0
    assert res["dfl"]["commit"] == remote["dfl_rev"]
    assert len(typed_methods(DflSource(dfl_dest))) == 19

    repo = GitRepo(dest, allow_fetch=False)
    assert repo.is_partial()
    newest_tree = repo.tree_oid(commits[-1], STEAMUI)
    oldest_tree = repo.tree_oid(commits[0], STEAMUI)
    assert not repo.missing_in_tree(newest_tree)
    assert repo.missing_in_tree(oldest_tree)                    # older builds were not fetched

    out = str(tmp_path / "c.json")
    # newest build: everything needed is local, so --offline works
    assert main(["build-contract", "--steamtracking", dest, "--dfl", dfl_dest, "--offline", "--out", out]) == 0
    # an older build in offline mode fails closed...
    assert main(["build-contract", "--steamtracking", dest, "--rev", commits[0], "--dfl", dfl_dest,
                 "--offline", "--out", out]) == 2
    # ...and online it fetches the missing blobs in one batch
    assert main(["build-contract", "--steamtracking", dest, "--rev", commits[0], "--dfl", dfl_dest, "--out", out]) == 0
    assert C.load(out)["steam_build"]["clstamp"] == "1001"
    css = {e.oid for e in repo.ls_tree(commits[0], STEAMUI) if e.path.endswith(".css")}
    assert repo.missing_in_tree(oldest_tree) == css             # build-contract reads JS only, not CSS

    # update in place, then prefetch every build
    res2 = fetch.run(dest, since="2025-01-01", prefetch="all", dfl_dest=dfl_dest, sources_path=remote["sources"],
                     log=lambda *_: None)
    assert res2["builds_in_history"] == 6
    for c in commits:
        assert not repo.missing_in_tree(repo.tree_oid(c, STEAMUI))


def test_fetch_builds_deepens_until_a_build_is_found(remote, tmp_path):
    dest = str(tmp_path / "SteamTracking")
    # only the final "web files" commit is newer than this
    res = fetch.run(dest, since="2026-01-12T12:00:00", prefetch="latest", sources_path=remote["sources"],
                    log=lambda *_: None)
    assert res["builds_in_history"] >= 1
    assert res["newest_build"]["clstamp"] == "1006"


def test_cli_fetch_builds(remote, tmp_path, capsys):
    dest = str(tmp_path / "st")
    assert main(["fetch-builds", "--dest", dest, "--sources", remote["sources"], "--since", "2025-01-01",
                 "--prefetch", "none"]) == 0
    out = json.loads(capsys.readouterr().out)
    assert out["blobs_fetched"] == 0 and out["builds_in_history"] == 6


def test_not_a_repo(tmp_path):
    with pytest.raises(GitError):
        GitRepo(str(tmp_path))


def test_normalize_iso_date_is_independent_of_git_version():
    from bathys_compat.gitio import normalize_iso_date
    # git 2.43 prints "+00:00" for UTC, git 2.56 prints "Z"; both must give the same string.
    assert normalize_iso_date("2026-01-12T00:00:00Z") == "2026-01-12T00:00:00+00:00"
    assert normalize_iso_date("2026-01-12T00:00:00+00:00") == "2026-01-12T00:00:00+00:00"
    assert normalize_iso_date("2026-01-12T09:30:00-08:00") == "2026-01-12T09:30:00-08:00"
    assert normalize_iso_date("not a date") == "not a date"
