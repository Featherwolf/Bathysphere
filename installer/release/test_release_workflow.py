# SPDX-License-Identifier: GPL-2.0-or-later
"""release.yml's steps run here as GitHub runs them (bash -eo pipefail, with the real npm and jq): the
fork job installs the fork's npm packages without running anything of the fork (SPEC §9.4), on forks
whose .npmrc names a program for npm to run as git; one step alone puts EnhancedGV's Hasheous key
into the package build made, never through a link the fork planted, and the pack fails unless
tools/review checked a package with that key; and the draft carries the test plugin and says what it
lacks."""
import json
import os
import subprocess
import textwrap

import pytest

WORKFLOW = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".github", "workflows", "release.yml")
INSTALL = "- name: Install the fork's npm packages (no token, nothing of the fork runs)"
BUILD = "- name: Build it with this commit's bathys-plugin (no token)"
KEY = "- name: Add EnhancedGV's Hasheous key (the only step with it; runs nothing)"
PACK = "- name: Pack it (no token, no key in its environment)"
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


def _stand_ins(tmp_path, **scripts):
    (tmp_path / "bin").mkdir()
    for name, body in scripts.items():
        (tmp_path / "bin" / name).write_text(f"#!/bin/sh\n{body}\n")
        (tmp_path / "bin" / name).chmod(0o755)
    return f"{tmp_path / 'bin'}:{os.environ['PATH']}"


@pytest.mark.parametrize("settings", [None, {"outDir": "out"}, {"entry": "../x.tsx"}], ids=["none", "outDir", "entry"])
def test_the_build_refuses_a_fork_that_names_its_own_build_folder(tmp_path, settings):
    (tmp_path / "fork").mkdir()
    (tmp_path / "fork" / "package.json").write_text(json.dumps({"name": "f", **({"bathysphere": settings} if settings else {})}))
    ran = 'echo "$0" >>"$RUNNER_TEMP/ran"'
    r = _run(BUILD, tmp_path, {**os.environ, "PATH": _stand_ins(tmp_path, rustup=ran, npm=ran, node=ran), "RUNNER_TEMP": str(tmp_path)})
    assert r.returncode == (1 if settings else 0), r.stdout + r.stderr
    assert ("::error::the fork's package.json may not have \"bathysphere\" settings" in r.stdout) == bool(settings)
    assert (tmp_path / "ran").exists() != bool(settings), "bathys-plugin runs only on a fork that leaves dist/ to it"


def _key(tmp_path, secret, plant=None):
    (tmp_path / "fork" / "dist").mkdir(parents=True)
    (tmp_path / "fork" / "dist" / "manifest.json").write_text("{}")
    if plant:
        plant(tmp_path)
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


def _link(at, to):
    return lambda tmp_path: os.symlink(tmp_path / to, tmp_path / at)


def _dist_link(tmp_path):
    os.rename(tmp_path / "fork" / "dist", tmp_path / "elsewhere")
    os.symlink(tmp_path / "elsewhere", tmp_path / "fork" / "dist")


@pytest.mark.parametrize("plant", [
    _link("fork/dist/hasheous_client_key", "target"),
    _link("fork/dist/hasheous_client_key", "elsewhere"),
    lambda t: (t / "fork" / "dist" / "hasheous_client_key").write_text("x"),
    lambda t: (t / "fork" / "dist" / "manifest.json").unlink(),
    _dist_link,
], ids=["a link to a file", "a link to nothing", "a file", "no manifest", "dist a link"])
def test_the_key_goes_only_into_a_new_file_of_the_package_build_made(tmp_path, plant):
    (tmp_path / "target").write_text("x")
    r, _, out = _key(tmp_path, "k3y.Az09_~+/=-", plant)
    assert (r.returncode, out) == (1, ""), r.stdout + r.stderr
    assert "is not the package build made" in r.stdout
    assert (tmp_path / "target").read_text() == "x"
    assert not (tmp_path / "elsewhere").is_file() and not (tmp_path / "elsewhere" / "hasheous_client_key").exists()


@pytest.mark.parametrize("source, files, hasheous, ok", [
    ("tools/review", ["manifest.json", "hasheous_client_key"], "yes", True),
    ("tools/review", ["manifest.json"], "", True),
    ("tools/review", ["manifest.json"], "yes", False),
    (None, ["manifest.json", "hasheous_client_key"], "yes", False),
], ids=["with the key", "without a key", "the key left out", "review failed or stale"])
def test_the_pack_needs_tools_review_and_the_key_it_was_given(tmp_path, source, files, hasheous, ok):
    (tmp_path / "fork").mkdir()
    (tmp_path / "fork" / "manifest.json").write_text(json.dumps({"id": "io.example.fork", "version": "1.0.0"}))
    (tmp_path / "fork.key").write_text("k")
    node = 'while [ "$#" -gt 0 ]; do [ "$1" != --out ] || echo bpk >"$2"; shift; done; echo "$PACK_JSON"'
    out = tmp_path / "output"
    out.touch()
    pack = json.dumps({"ok": True, "files": files, "permissionSource": source, "diagnostics": []})
    env = {**os.environ, "PATH": _stand_ins(tmp_path, node=node), "RUNNER_TEMP": str(tmp_path), "GITHUB_OUTPUT": str(out), "HASHEOUS": hasheous, "PACK_JSON": pack}
    r = _run(PACK, tmp_path, env)
    assert r.returncode == (0 if ok else 1), r.stdout + r.stderr
    assert ("::error::tools/review did not check the fork's package" in r.stdout) != ok
    assert (tmp_path / "fork.bpk.enc").exists() == ok
    assert ("package=io.example.fork-1.0.0.bpk" in out.read_text()) == ok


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
    gh = '[ "$1 $2" = "release create" ] || exit 1\nprintf "%s\\n" "$@" >"$RUNNER_TEMP/args"'
    env = {**os.environ, "PATH": _stand_ins(tmp_path, gh=gh), "RUNNER_TEMP": str(tmp_path), "GITHUB_STEP_SUMMARY": str(tmp_path / "summary"),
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
