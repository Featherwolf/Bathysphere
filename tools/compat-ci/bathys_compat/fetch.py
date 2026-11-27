# SPDX-License-Identifier: GPL-2.0-or-later
"""fetch-builds: get the inputs the contract CI reads, from public git repositories.

* SteamTracking (https://github.com/SteamDatabase/SteamTracking): a partial
  (`--filter=blob:none`), shallow (`--shallow-since`), checkout-less clone. Only the blobs
  the scanner reads (`ClientExtracted/steamui/**/*.js|css`, `changelist.txt`) are fetched,
  in one batch per build. A fresh clone for the newest build is about 40 MB of JS.
* decky-frontend-lib (@decky/ui typings) at the revision pinned in `sources.json`, so a
  typings change upstream never turns the daily check red by itself.

Nothing fetched is executed. Re-running updates an existing clone in place.
"""
from __future__ import annotations

import datetime as _dt
import json
import os
import subprocess

from .builds import STEAMUI, list_builds
from .facts import is_ui_css, is_ui_js
from .gitio import GitError, GitRepo

SOURCES = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "sources.json")


def load_sources(path: str | None = None) -> dict:
    with open(path or SOURCES, encoding="utf-8") as f:
        return json.load(f)


def _git(*args: str, cwd: str | None = None) -> str:
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0")
    p = subprocess.run(["git", "-c", "core.fsmonitor=false", *args], cwd=cwd, env=env,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if p.returncode != 0:
        err = p.stderr.decode("utf-8", "replace").strip().splitlines()
        raise GitError(f"git {' '.join(args[:2])}: {err[-1] if err else 'exit %d' % p.returncode}")
    return p.stdout.decode("utf-8", "replace")


def _since(days: float | None, since: str | None) -> str:
    if since:
        return since
    d = _dt.datetime.now(_dt.timezone.utc) - _dt.timedelta(days=days if days is not None else 45)
    return d.strftime("%Y-%m-%d")


def clone_or_update(dest: str, url: str, since: str, log=print) -> GitRepo:
    if not os.path.exists(dest):
        log(f"cloning {url} (blob:none, since {since}) into {dest}")
        _git("clone", "--filter=blob:none", "--no-checkout", "--single-branch", "--no-tags",
             f"--shallow-since={since}", url, dest)
    else:
        repo = GitRepo(dest)
        branch = repo.run_text("symbolic-ref", "--short", "HEAD").strip()
        log(f"updating {dest} ({branch}, since {since})")
        _git("-C", dest, "fetch", "--filter=blob:none", "--no-tags", "--update-head-ok",
             f"--shallow-since={since}", "origin", f"+refs/heads/{branch}:refs/heads/{branch}")
    repo = GitRepo(dest)
    # Make sure at least one build commit is in the history (no new Steam build may have
    # shipped within the window).
    for _ in range(10):
        if list_builds(repo):
            break
        log("no build commit in the shallow history yet; deepening by 100 commits")
        _git("-C", dest, "fetch", "--filter=blob:none", "--no-tags", "--update-head-ok", "--deepen=100", "origin")
    return repo


def prefetch_builds(repo: GitRepo, which: str, *, since: str | None = None, l3: bool = True, log=print) -> int:
    """Fetch the scanner's blobs for the newest build ('latest'), every build since `since`
    ('all') or none. Returns the number of blobs fetched."""
    if which == "none":
        return 0
    builds = list_builds(repo, since=since if which == "all" else None)
    if not builds:
        raise GitError("no Steam build commits found")
    chosen = builds[-1:] if which == "latest" else builds
    total = 0
    prefix = STEAMUI + "/"
    for b in chosen:
        tree = repo.tree_oid(b.commit, STEAMUI)
        want = {e.oid for e in repo.ls_tree(b.commit, STEAMUI)
                if e.type == "blob" and (is_ui_js(e.path[len(prefix):]) or (l3 and is_ui_css(e.path[len(prefix):]))
                                         or e.path == prefix + "changelist.txt")}
        missing = repo.missing_in_tree(tree) & want
        if missing:
            log(f"build {b.id} ({b.date[:10]}): fetching {len(missing)} blob(s)")
            total += repo.prefetch(missing)
    return total


def fetch_dfl(dest: str, url: str, rev: str, log=print) -> str:
    """A depth-1 checkout of decky-frontend-lib at `rev` (a full commit id)."""
    if not os.path.isdir(os.path.join(dest, ".git")):
        os.makedirs(dest, exist_ok=True)
        _git("init", "-q", dest)
        _git("-C", dest, "remote", "add", "origin", url)
    head = ""
    try:
        head = _git("-C", dest, "rev-parse", "HEAD").strip()
    except GitError:
        pass
    if head != rev:
        log(f"fetching {url} at {rev[:12]} into {dest}")
        _git("-C", dest, "fetch", "--depth=1", "--no-tags", "origin", rev)
        _git("-C", dest, "-c", "advice.detachedHead=false", "checkout", "-q", "--force", "--detach", "FETCH_HEAD")
    return _git("-C", dest, "rev-parse", "HEAD").strip()


def run(dest: str, *, url: str | None = None, days: float | None = None, since: str | None = None,
        prefetch: str = "latest", dfl_dest: str | None = None, sources_path: str | None = None,
        log=print) -> dict:
    src = load_sources(sources_path)
    since_s = _since(days, since)
    repo = clone_or_update(dest, url or src["steamtracking"]["url"], since_s, log=log)
    fetched = prefetch_builds(repo, prefetch, since=since_s, log=log)
    builds = list_builds(repo)
    newest = builds[-1]
    clstamp = repo.show_file(newest.commit, STEAMUI + "/changelist.txt")
    res = {"steamtracking": repo.path, "builds_in_history": len(builds), "newest_build": {
        "commit": newest.commit, "date": newest.date,
        "clstamp": clstamp.decode().strip().split()[0] if clstamp and clstamp.strip() else None},
        "blobs_fetched": fetched}
    if dfl_dest:
        d = src["decky_frontend_lib"]
        res["dfl"] = {"path": os.path.abspath(dfl_dest), "commit": fetch_dfl(dfl_dest, d["url"], d["rev"], log=log)}
    repo.close()
    return res
