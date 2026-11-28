# SPDX-License-Identifier: GPL-2.0-or-later
"""Read-only access to a git clone through plumbing commands.

Nothing from the clone is ever executed: we list trees (`ls-tree`), read blobs
(`cat-file --batch`) and history (`log`), and that is all. The SteamTracking clone
used by CI is a partial clone (`--filter=blob:none`), so blobs may be missing;
`prefetch()` fetches them in one batch, the same way git's own promisor code does,
instead of letting `cat-file` fault them in one round trip at a time.
"""
from __future__ import annotations

import os
import subprocess
from dataclasses import dataclass
from typing import Iterable, Iterator
import datetime as _dt

# Hardening for plumbing calls on a clone we did not create: never run an fsmonitor
# hook, never page, never prompt for credentials.
_GIT_BASE = ["git", "-c", "core.fsmonitor=false", "-c", "core.pager=cat", "--no-pager"]



def normalize_iso_date(s: str) -> str:
    """Canonical form of a strict ISO 8601 date from git (%aI).

    git releases disagree on UTC: older ones print "+00:00", newer ones "Z". Reports and
    contract.json must not depend on the git version, so both become "+00:00". The offset
    of other time zones is kept. Unparseable input is returned unchanged.
    """
    try:
        return _dt.datetime.fromisoformat(s.replace("Z", "+00:00") if s.endswith("Z") else s).isoformat()
    except ValueError:
        return s

class GitError(RuntimeError):
    """A git command failed or the repository is not usable."""


@dataclass(frozen=True)
class TreeEntry:
    mode: str
    type: str
    oid: str
    path: str


class GitRepo:
    """A git repository opened for reading.

    `allow_fetch=False` (offline mode) makes any missing blob an error instead of a
    network fetch.
    """

    def __init__(self, path: str, *, allow_fetch: bool = True, remote: str = "origin"):
        self.path = os.path.abspath(path)
        self.allow_fetch = allow_fetch
        self.remote = remote
        self._cat: subprocess.Popen | None = None
        env = dict(os.environ)
        env["GIT_TERMINAL_PROMPT"] = "0"
        if not allow_fetch:
            # Honoured by git >= 2.44; older gits rely on our explicit missing-blob check.
            env["GIT_NO_LAZY_FETCH"] = "1"
        self._env = env
        try:
            self._run("rev-parse", "--git-dir")
        except GitError as e:
            raise GitError(f"{path}: not a git repository ({e})") from None

    # ------------------------------------------------------------------ basics
    def _run(self, *args: str, input: bytes | None = None, check: bool = True) -> bytes:
        cmd = _GIT_BASE + ["-C", self.path, *args]
        try:
            p = subprocess.run(cmd, input=input, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               env=self._env, check=False)
        except OSError as e:  # git not installed
            raise GitError(f"cannot run git: {e}") from None
        if check and p.returncode != 0:
            msg = p.stderr.decode("utf-8", "replace").strip().splitlines()
            raise GitError(f"git {' '.join(args[:3])}: {msg[-1] if msg else 'exit %d' % p.returncode}")
        return p.stdout

    def run_text(self, *args: str) -> str:
        return self._run(*args).decode("utf-8", "replace")

    def rev_parse(self, rev: str) -> str:
        return self.run_text("rev-parse", "--verify", "--quiet", "--end-of-options", rev + "^{commit}").strip()

    def tree_oid(self, commit: str, path: str) -> str | None:
        try:
            out = self.run_text("rev-parse", "--verify", "--quiet", f"{commit}:{path}").strip()
        except GitError:
            return None
        return out or None

    def commit_date(self, commit: str) -> str:
        return normalize_iso_date(self.run_text("log", "-1", "--format=%aI", commit, "--").strip())

    def shallow_boundary(self) -> set[str]:
        """Commits at the shallow boundary: their diff against a parent is unknown."""
        p = self.run_text("rev-parse", "--git-path", "shallow").strip()
        p = p if os.path.isabs(p) else os.path.join(self.path, p)
        try:
            with open(p, encoding="ascii") as f:
                return {line.strip() for line in f if line.strip()}
        except OSError:
            return set()

    def is_partial(self) -> bool:
        out = self._run("config", "--get-regexp", r"^(remote\..*\.promisor|extensions\.partialclone)$",
                        check=False).decode("utf-8", "replace")
        for line in out.splitlines():
            key, _, val = line.partition(" ")
            if key.lower() == "extensions.partialclone" and val:
                return True
            if key.endswith(".promisor") and val.lower() in ("true", "1", "yes", "on"):
                return True
        return False

    def log_path(self, rev: str, path: str, *, since: str | None = None) -> list[tuple[str, str]]:
        """Commits reachable from `rev` that changed `path`, newest first, as (oid, author date)."""
        args = ["log", "--format=%H %aI"]
        if since:
            args.append(f"--since={since}")
        args += [rev, "--", path]
        res = []
        for line in self.run_text(*args).splitlines():
            parts = line.split()
            if len(parts) == 2:
                res.append((parts[0], normalize_iso_date(parts[1])))
        return res

    def ls_tree(self, commit: str, path: str) -> list[TreeEntry]:
        out = self._run("ls-tree", "-r", "-z", "--full-tree", commit, "--", path)
        res = []
        for rec in out.split(b"\0"):
            if not rec:
                continue
            meta, name = rec.split(b"\t", 1)
            mode, typ, oid = meta.decode().split()
            res.append(TreeEntry(mode, typ, oid, name.decode("utf-8", "replace")))
        return res

    # ------------------------------------------------------------------ partial clones
    def missing_in_tree(self, tree_oid: str) -> set[str]:
        """Blob ids under this tree (recursively) that are not in the local object store.

        `rev-list --missing=print` never lazy-fetches, unlike `cat-file --batch-check`,
        which would fault each missing blob in from the promisor one round trip at a time.
        """
        out = self._run("rev-list", "--objects", "--no-object-names", "--missing=print", tree_oid)
        return {line[1:].strip() for line in out.decode().splitlines() if line.startswith("?")}

    def prefetch(self, oids: Iterable[str]) -> int:
        """Fetch missing blobs in one batch from the promisor remote. Returns how many were missing."""
        oids = sorted(set(oids))
        if not oids:
            return 0
        if not self.allow_fetch:
            raise GitError(f"{len(oids)} blob(s) missing from {self.path} and fetching is disabled "
                           f"(--offline); run `python3 -m bathys_compat fetch-builds` first")
        if not self.is_partial():
            raise GitError(f"{len(oids)} blob(s) missing from {self.path}, which is not a partial clone")
        # Same invocation as git's promisor-remote.c fetch_objects().
        for i in range(0, len(oids), 5000):
            chunk = oids[i:i + 5000]
            self._run("-c", "fetch.negotiationAlgorithm=noop", "fetch", self.remote, "--no-tags",
                      "--no-write-fetch-head", "--recurse-submodules=no", "--filter=blob:none", "--stdin",
                      input=("\n".join(chunk) + "\n").encode())
        return len(oids)

    def ensure_blobs(self, tree_oid: str, oids: Iterable[str] | None = None) -> int:
        """Make sure the blobs under `tree_oid` (or just `oids` among them) are local.

        Missing ones are fetched in one batch if fetching is allowed. Returns how many
        were fetched.
        """
        missing = self.missing_in_tree(tree_oid)
        if oids is not None:
            missing &= set(oids)
        if not missing:
            return 0
        n = self.prefetch(missing)
        still = self.missing_in_tree(tree_oid) & missing
        if still:
            raise GitError(f"{len(still)} blob(s) still missing after fetch, e.g. {sorted(still)[0]}")
        return n

    # ------------------------------------------------------------------ blobs
    def _cat_proc(self) -> subprocess.Popen:
        if self._cat is None or self._cat.poll() is not None:
            self._cat = subprocess.Popen(_GIT_BASE + ["-C", self.path, "cat-file", "--batch"],
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                         stderr=subprocess.DEVNULL, env=self._env)
        return self._cat

    def blob(self, oid: str) -> bytes:
        p = self._cat_proc()
        assert p.stdin and p.stdout
        p.stdin.write((oid + "\n").encode())
        p.stdin.flush()
        header = p.stdout.readline().decode("ascii", "replace").split()
        if len(header) < 3 or header[1] == "missing":
            raise GitError(f"missing object {oid} in {self.path}")
        if header[1] != "blob":
            raise GitError(f"object {oid} is a {header[1]}, not a blob")
        size = int(header[2])
        data = p.stdout.read(size)
        p.stdout.read(1)  # trailing LF
        if len(data) != size:
            raise GitError(f"short read for {oid}")
        return data

    def show_file(self, rev: str, path: str) -> bytes | None:
        """Contents of `path` at `rev`, or None if it does not exist there."""
        oid = self.tree_oid(rev, path)
        if oid is None:
            return None
        parent = os.path.dirname(path.rstrip("/"))
        parent_tree = self.tree_oid(rev, parent) if parent else self.tree_oid(rev, "")
        if parent_tree:
            self.ensure_blobs(parent_tree, [oid])
        return self.blob(oid)

    def iter_blobs(self, tree_oid: str, entries: Iterable[TreeEntry]) -> Iterator[tuple[TreeEntry, bytes]]:
        """Read the blobs of `entries` (all under `tree_oid`), prefetching missing ones in one batch."""
        entries = [e for e in entries if e.type == "blob"]
        self.ensure_blobs(tree_oid, {e.oid for e in entries})
        for e in entries:
            yield e, self.blob(e.oid)

    def close(self) -> None:
        if self._cat is not None:
            try:
                if self._cat.stdin:
                    self._cat.stdin.close()
                self._cat.wait(timeout=10)
            except (OSError, subprocess.TimeoutExpired):
                self._cat.kill()
            self._cat = None

    def __enter__(self) -> "GitRepo":
        return self

    def __exit__(self, *exc) -> None:
        self.close()
