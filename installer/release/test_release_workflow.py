# SPDX-License-Identifier: GPL-2.0-or-later
"""release.yml's steps run here as GitHub runs them (bash -eo pipefail, with the real npm and jq): the
fork job installs the fork's npm packages without running anything of the fork (SPEC §9.4), on forks
whose .npmrc names a program for npm to run as git; one step alone puts EnhancedGV's Hasheous key
into the fork's package; and the draft carries the test plugin and says what it lacks."""
import json
import os
import subprocess
import textwrap

import pytest

WORKFLOW = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".github", "workflows", "release.yml")
INSTALL = "- name: Install the fork's npm packages (no token, nothing of the fork runs)"
KEY = "- name: Add EnhancedGV's Hasheous key (the only step with it; runs nothing)"
DRAFT = "- name: Make the draft"


def _step(name: str) -> str:
    lines = open(WORKFLOW, encoding="utf-8").read().split("\n")
    i = next(i for i, line in enumerate(lines) if line.strip() == name) + 1
    while lines[i].strip() != "run: |":
        i += 1
    indent = len(lines[i]) - len(lines[i].lstrip())
    block = []
    for line in lines[i + 1:]:
        if line.strip() and len(line) - len(line.lstrip()) <= indent:
            break
        block.append(line)
    return textwrap.dedent("\n".join(block))


def _run(name, tmp_path, env):
    return subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", _step(name)], cwd=tmp_path, env=env, capture_output=True, text=True, timeout=300)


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
    r = _run(INSTALL, tmp_path, env)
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


def _key(tmp_path, secret):
    (tmp_path / "fork" / "dist").mkdir(parents=True)
    out = tmp_path / "output"
    out.touch()
    r = _run(KEY, tmp_path, {**os.environ, "RUNNER_TEMP": str(tmp_path), "GITHUB_OUTPUT": str(out), "HASHEOUS_KEY": secret})
    assert "k3y" not in r.stdout + r.stderr, "the step printed the key"
    key = tmp_path / "fork" / "dist" / "hasheous_client_key"
    return r, key.read_text() if key.exists() else None, out.read_text()


@pytest.mark.parametrize("secret", ["k3y.Az09_~+/=-", " k3y.Az09_~+/=-\n"])
def test_the_hasheous_key_goes_into_the_fork_package_where_its_backend_reads_it(tmp_path, secret):
    r, key, out = _key(tmp_path, secret)
    assert r.returncode == 0, r.stdout + r.stderr
    assert (key, out) == ("k3y.Az09_~+/=-", "hasheous=yes\n")


def test_without_the_secret_the_package_has_no_key(tmp_path):
    r, key, out = _key(tmp_path, "")
    assert (r.returncode, key, out) == (0, None, "")
    assert "::notice::ENHANCEDGV_HASHEOUS_KEY is not set" in r.stdout


@pytest.mark.parametrize("secret", ["k3y", "k3y two words", "k3y-line\nnext-line", "k3y$(touch x)"])
def test_a_secret_that_is_not_a_key_fails_the_run(tmp_path, secret):
    r, key, out = _key(tmp_path, secret)
    assert (r.returncode, key, out) == (1, None, "")
    assert "::error::ENHANCEDGV_HASHEOUS_KEY is not a Hasheous key" in r.stdout


def test_only_the_key_step_gets_the_key_and_it_runs_no_program():
    workflow = open(WORKFLOW, encoding="utf-8").read()
    assert workflow.count("secrets.ENHANCEDGV_HASHEOUS_KEY") == 1
    assert "HASHEOUS_KEY: ${{ secrets.ENHANCEDGV_HASHEOUS_KEY }}" in workflow.split(KEY)[1].split("- name:")[0]
    words = set(_step(KEY).replace("(", " ").replace("$", " ").split())
    assert not words & {"npm", "npx", "node", "git", "python3", "bash", "sh", "make", "cargo", "jq"}


@pytest.mark.parametrize("package, hasheous", [("", ""), ("io.example.fork-1.0.0.bpk", ""), ("io.example.fork-1.0.0.bpk", "yes")])
def test_the_draft_carries_the_test_plugin_and_says_what_it_lacks(tmp_path, package, hasheous):
    test = "bathysphere-0.1.0-test-plugin.bpk"
    built = ["bathysphere-0.1.0-x86_64.tar.gz", "bathysphere-0.1.0-src.tar.gz", test, "SHA256SUMS"]
    (tmp_path / "release").mkdir()
    for f in built + ["build-info.txt"] + ([package] if package else []):
        (tmp_path / "release" / f).write_text(f)
    (tmp_path / "bin").mkdir()
    (tmp_path / "bin" / "gh").write_text('#!/bin/sh\n[ "$1 $2" = "release create" ] || exit 1\nprintf "%s\\n" "$@" >"$RUNNER_TEMP/args"\n')
    (tmp_path / "bin" / "gh").chmod(0o755)
    env = {**os.environ, "PATH": f"{tmp_path / 'bin'}:{os.environ['PATH']}", "RUNNER_TEMP": str(tmp_path), "GITHUB_STEP_SUMMARY": str(tmp_path / "summary"),
           "GITHUB_REPOSITORY": "o/r", "GITHUB_SHA": "c0ffee", "GITHUB_SERVER_URL": "https://github.com", "FORK_REPO": "o/fork",
           "VERSION": "0.1.0", "FORK_REF": "main", "PACKAGE": package, "FORK_COMMIT": "f00d" if package else "", "HASHEOUS": hasheous}
    r = _run(DRAFT, tmp_path, env)
    assert r.returncode == 0, r.stdout + r.stderr
    args = (tmp_path / "args").read_text().splitlines()
    assert args[args.index("--notes-file") + 2:] == built + ([package] if package else [])
    notes = (tmp_path / "notes.md").read_text()
    assert f"{test} is a test plugin, not a real one" in notes
    assert f"bathys install --file ../{test}" in notes
    assert ("It has no EnhancedGV package" in notes) == (not package)
    assert ("It has no Hasheous key: the repository secret ENHANCEDGV_HASHEOUS_KEY is not set" in notes) == (bool(package) and not hasheous)
