# SPDX-License-Identifier: GPL-2.0-or-later
"""release.yml's fork job installs the fork's npm packages without running anything of the fork
(SPEC §9.4). Its step runs here as GitHub runs it (bash -eo pipefail, with the real npm and jq), on
forks whose .npmrc names a program for npm to run as git."""
import json
import os
import subprocess
import textwrap

import pytest

WORKFLOW = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".github", "workflows", "release.yml")
STEP = "- name: Install the fork's npm packages (no token, nothing of the fork runs)"


def _install_step() -> str:
    lines = open(WORKFLOW, encoding="utf-8").read().split("\n")
    i = next(i for i, line in enumerate(lines) if line.strip() == STEP) + 1
    while lines[i].strip() != "run: |":
        i += 1
    indent = len(lines[i]) - len(lines[i].lstrip())
    block = []
    for line in lines[i + 1:]:
        if line.strip() and len(line) - len(line.lstrip()) <= indent:
            break
        block.append(line)
    return textwrap.dedent("\n".join(block))


def _install(tmp_path, spec=None, entry=None):
    fork = tmp_path / "fork"
    fork.mkdir()
    deps = {"x": spec} if spec else {}
    (fork / "package.json").write_text(json.dumps({"name": "f", "version": "1.0.0", "dependencies": deps}))
    packages = {"": {"name": "f", "version": "1.0.0", "dependencies": deps}}
    if entry:
        packages["node_modules/x"] = {"version": "1.0.0", **entry}
    (fork / "package-lock.json").write_text(json.dumps({"name": "f", "version": "1.0.0", "lockfileVersion": 3, "requires": True, "packages": packages}))
    (fork / ".npmrc").write_text("git=./.x\n")
    (fork / ".x").write_text('#!/bin/sh\ntouch "$RUNNER_TEMP/ran"\nexec git "$@"\n')
    (fork / ".x").chmod(0o755)
    env = {**os.environ, "RUNNER_TEMP": str(tmp_path), "NPM_CONFIG_UPDATE_NOTIFIER": "false"}
    r = subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", _install_step()], cwd=tmp_path, env=env, capture_output=True, text=True, timeout=300)
    assert not (tmp_path / "ran").exists(), "npm ran the fork's program"
    return r, fork


@pytest.mark.parametrize("spec, entry", [
    ("git+ssh://git@example.invalid/x.git", {"resolved": "git+ssh://git@example.invalid/x.git#0123456789abcdef0123456789abcdef01234567"}),
    ("https://example.invalid/x-1.0.0.tgz", {"resolved": "https://example.invalid/x-1.0.0.tgz", "integrity": "sha512-AAAA"}),
    ("1.0.0", {"resolved": "https://registry.npmjs.org/x/-/x-1.0.0.tgz"}),
    ("file:x", {"resolved": "x", "link": True}),
], ids=["git", "another host", "no integrity", "link"])
def test_a_package_from_anywhere_but_the_registry_is_refused(tmp_path, spec, entry):
    r, fork = _install(tmp_path, spec, entry)
    assert r.returncode == 1, r.stdout + r.stderr
    assert "::error::the fork's package-lock.json may hold only npm registry packages" in r.stdout
    assert not (fork / "node_modules").exists()


def test_a_fork_of_registry_packages_installs_without_its_npmrc(tmp_path):
    r, fork = _install(tmp_path)
    assert r.returncode == 0, r.stdout + r.stderr
    assert not (fork / ".npmrc").exists()
