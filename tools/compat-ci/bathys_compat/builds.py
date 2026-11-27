# SPDX-License-Identifier: GPL-2.0-or-later
"""Steam client builds: where they come from and how to read their `steamui` files.

Two sources:

* a SteamTracking clone (https://github.com/SteamDatabase/SteamTracking): every commit
  that changed `ClientExtracted/steamui/changelist.txt` is one Linux client build
  (SteamTracking extracts the public-beta Linux client; the file holds the CLSTAMP);
* a plain `steamui` directory, e.g. the one inside an installed Steam client
  (`~/.local/share/Steam/steamui`) or a test fixture.
"""
from __future__ import annotations

import datetime as _dt
import hashlib
import json
import os
from dataclasses import dataclass
from typing import Iterator

from .facts import FACTS_VERSION, BuildFacts, extract_facts, is_ui_css, is_ui_js
from .gitio import GitError, GitRepo

STEAMUI = "ClientExtracted/steamui"
CHANGELIST = STEAMUI + "/changelist.txt"
STEAMTRACKING_URL = "https://github.com/SteamDatabase/SteamTracking.git"


@dataclass
class Build:
    """One Steam UI build. `commit` is None for a directory build."""
    id: str                    # short label used in reports
    commit: str | None
    date: str | None           # ISO 8601
    clstamp: str | None
    source: str                # "steamtracking" | "dir"
    path: str                  # clone or directory
    tree: str | None = None    # steamui tree oid (git builds)
    js_names_cache: frozenset | None = None   # JS file names (sampling hint)

    def meta(self) -> dict:
        return {"id": self.id, "commit": self.commit, "date": self.date, "clstamp": self.clstamp,
                "source": self.source}


# ---------------------------------------------------------------------------- git builds
def list_builds(repo: GitRepo, rev: str = "HEAD", *, since: str | None = None) -> list[Build]:
    """All builds reachable from `rev`, oldest first. Shallow-boundary commits are left
    out: their diff is unknown, so we cannot tell whether they are a build."""
    boundary = repo.shallow_boundary()
    out = []
    for oid, date in repo.log_path(rev, CHANGELIST, since=since):
        if oid in boundary:
            continue
        out.append(Build(id=oid[:8], commit=oid, date=date, clstamp=None, source="steamtracking", path=repo.path))
    out.reverse()
    return out


def newest_build(repo: GitRepo, rev: str = "HEAD") -> Build:
    """The newest build at or before `rev`. If the (shallow) history holds no build commit,
    the tree at `rev` itself is used: it still contains the newest build's files."""
    builds = list_builds(repo, rev)
    if builds:
        return builds[-1]
    commit = repo.rev_parse(rev)
    if repo.tree_oid(commit, STEAMUI) is None:
        raise GitError(f"{repo.path}: {STEAMUI} not found at {rev}; is this a SteamTracking clone?")
    return Build(id=commit[:8], commit=commit, date=repo.commit_date(commit), clstamp=None,
                 source="steamtracking", path=repo.path)


def build_at(repo: GitRepo, rev: str) -> Build:
    commit = repo.rev_parse(rev)
    if repo.tree_oid(commit, STEAMUI) is None:
        raise GitError(f"{repo.path}: {STEAMUI} not found at {rev}")
    return Build(id=commit[:8], commit=commit, date=repo.commit_date(commit), clstamp=None,
                 source="steamtracking", path=repo.path)


def js_names(repo: GitRepo, b: Build) -> frozenset[str]:
    """The UI JS file names of a build (tree listing only, no blob reads)."""
    if b.js_names_cache is None:
        prefix = STEAMUI + "/"
        names = frozenset(e.path[len(prefix):] for e in repo.ls_tree(b.commit, STEAMUI)
                          if e.type == "blob" and is_ui_js(e.path[len(prefix):])) if b.commit else frozenset()
        b.js_names_cache = names
    return b.js_names_cache


def restructured(repo: GitRepo, a: Build, b: Build, threshold: float = 0.5) -> bool:
    """Did the bundle get restructured between a and b (>= threshold of a's JS file names
    gone)? Bundler switches (webpack -> Vite) and chunk reshuffles both show up this way."""
    na, nb = js_names(repo, a), js_names(repo, b)
    if not na:
        return bool(nb)
    return len(na - nb) / len(na) >= threshold


def _wanted(rel: str, l3: bool) -> bool:
    return is_ui_js(rel) or (l3 and is_ui_css(rel)) or rel == "changelist.txt"


def iter_git_files(repo: GitRepo, b: Build, *, l3: bool) -> Iterator[tuple[str, bytes]]:
    tree = b.tree or repo.tree_oid(b.commit, STEAMUI)
    if tree is None:
        raise GitError(f"{STEAMUI} missing at {b.commit}")
    b.tree = tree
    prefix = STEAMUI + "/"
    entries = [e for e in repo.ls_tree(b.commit, STEAMUI) if e.type == "blob"
               and _wanted(e.path[len(prefix):], l3)]
    for e, data in repo.iter_blobs(tree, entries):
        yield e.path[len(prefix):], data


# ---------------------------------------------------------------------------- directory builds
def dir_build(path: str) -> Build:
    if not os.path.isdir(path):
        raise FileNotFoundError(f"{path}: not a directory")
    clstamp = None
    cl = os.path.join(path, "changelist.txt")
    if os.path.isfile(cl):
        with open(cl, encoding="utf-8", errors="replace") as f:
            clstamp = (f.readline().strip() or None)
    mtime = max((os.path.getmtime(os.path.join(d, f)) for d, _, fs in os.walk(path) for f in fs), default=None)
    date = _dt.datetime.fromtimestamp(mtime, _dt.timezone.utc).isoformat(timespec="seconds") if mtime else None
    label = os.path.basename(os.path.normpath(path))
    return Build(id=label, commit=None, date=date, clstamp=clstamp, source="dir", path=os.path.abspath(path))


def iter_dir_files(b: Build, *, l3: bool) -> Iterator[tuple[str, bytes]]:
    for d, dirs, files in os.walk(b.path):
        dirs.sort()
        for f in sorted(files):
            p = os.path.join(d, f)
            rel = os.path.relpath(p, b.path).replace(os.sep, "/")
            if _wanted(rel, l3) and not os.path.islink(p):
                with open(p, "rb") as fh:
                    yield rel, fh.read()


# ---------------------------------------------------------------------------- facts with cache
class FactsReader:
    """Reads BuildFacts for builds, with an optional on-disk cache keyed by content."""

    def __init__(self, repo: GitRepo | None = None, cache_dir: str | None = None):
        self.repo = repo
        self.cache_dir = cache_dir
        if cache_dir:
            os.makedirs(cache_dir, exist_ok=True)

    def _cache_path(self, b: Build, l3: bool) -> str | None:
        if not self.cache_dir or b.source != "steamtracking" or not self.repo:
            return None
        tree = b.tree or self.repo.tree_oid(b.commit, STEAMUI)
        b.tree = tree
        key = hashlib.sha256(f"{tree}:{FACTS_VERSION}:{int(l3)}".encode()).hexdigest()[:32]
        return os.path.join(self.cache_dir, f"facts-{key}.json")

    def facts(self, b: Build, *, l3: bool = False) -> BuildFacts:
        cp = self._cache_path(b, l3)
        # Facts extracted with L3 data are a superset: reuse them for a plain request.
        for cand in ([cp] if l3 else [self._cache_path(b, True), cp]):
            if cand and os.path.exists(cand):
                try:
                    with open(cand, encoding="utf-8") as f:
                        cached = json.load(f)
                    b.clstamp = b.clstamp or cached.get("clstamp")
                    got = BuildFacts.from_json(cached["facts"])
                    if not l3:
                        got.classmaps = None
                    return got
                except (ValueError, KeyError, OSError):
                    pass  # stale or corrupt: recompute
        files = iter_git_files(self.repo, b, l3=l3) if b.source == "steamtracking" else iter_dir_files(b, l3=l3)
        captured: dict[str, bytes] = {}

        def tap():
            for rel, data in files:
                if rel == "changelist.txt":
                    captured["changelist"] = data
                    continue
                yield rel, data

        facts = extract_facts(tap(), l3=l3)
        if "changelist" in captured and not b.clstamp:
            b.clstamp = captured["changelist"].decode("utf-8", "replace").strip().split()[0] if captured["changelist"].strip() else None
        if cp:
            tmp = cp + ".tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump({"clstamp": b.clstamp, "facts": facts.to_json()}, f)
            os.replace(tmp, cp)
        return facts
