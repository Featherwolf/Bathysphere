# SPDX-License-Identifier: GPL-2.0-or-later
"""release.yml's draft step runs here as GitHub runs it (bash -eo pipefail), with a stand-in gh: the draft
carries both tarballs and SHA256SUMS, and the test plugin only in a device-test release (Bathysphere
releases bundle no plugins), and its notes say where EnhancedGV comes from. The
workflow reads no secret: a plugin's keys and tokens live with the plugin (SPEC §9.4)."""
import hashlib
import os
import re
import subprocess
import textwrap

import pytest

WORKFLOW = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".github", "workflows", "release.yml")
DRAFT = "- name: Make the draft"
SUMS = "- name: The test plugin (device-test releases only) and the hash of SHA256SUMS"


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


@pytest.mark.parametrize("with_test_plugin", [True, False])
def test_the_draft_carries_the_release_and_only_a_device_test_release_the_test_plugin(tmp_path, with_test_plugin):
    test = "bathysphere-0.1.0-test-plugin.bpk"
    built = ["bathysphere-0.1.0-x86_64.tar.gz", "bathysphere-0.1.0-src.tar.gz"] + ([test] if with_test_plugin else []) + ["SHA256SUMS"]
    (tmp_path / "release").mkdir()
    for f in built + ["build-info.txt"]:
        (tmp_path / "release" / f).write_text(f)
    (tmp_path / "bin").mkdir()
    (tmp_path / "bin" / "gh").write_text('#!/bin/sh\n[ "$1 $2" = "release create" ] || exit 1\nprintf "%s\\n" "$@" >"$RUNNER_TEMP/args"\n')
    (tmp_path / "bin" / "gh").chmod(0o755)
    env = {**os.environ, "PATH": f"{tmp_path / 'bin'}:{os.environ['PATH']}", "RUNNER_TEMP": str(tmp_path), "GITHUB_STEP_SUMMARY": str(tmp_path / "summary"),
           "GITHUB_REPOSITORY": "o/r", "GITHUB_SHA": "c0ffee", "GITHUB_SERVER_URL": "https://github.com", "VERSION": "0.1.0",
           "TEST_PLUGIN": "true" if with_test_plugin else "false"}
    r = subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", _step(DRAFT)], cwd=tmp_path, env=env, capture_output=True, text=True, timeout=60)
    assert r.returncode == 0, r.stdout + r.stderr
    args = (tmp_path / "args").read_text().splitlines()
    assert args[args.index("--notes-file") + 2:] == built
    notes = (tmp_path / "notes.md").read_text()
    assert (f"{test} is a test plugin, not a real one" in notes) == with_test_plugin
    assert (f"bathys install --file ../{test}" in notes) == with_test_plugin
    assert "test-plugin" in notes if with_test_plugin else "test-plugin" not in notes
    assert "EnhancedGV is not in it: it comes from the draft release of Featherwolf/EnhancedGV-Bathysphere" in notes


def test_the_workflow_reads_no_secret():
    reads = re.compile(r"\$\{\{(?:(?!\}\}).)*?\bsecrets\b", re.S)  # the secrets context in an expression
    for read in ["secrets.X", "secrets['X']", "toJSON(secrets)", "format('{0}', secrets.X)"]:
        assert reads.search("x: ${{ %s }}" % read), read
    assert not reads.search(open(WORKFLOW, encoding="utf-8").read())


@pytest.mark.parametrize("with_test_plugin", [True, False])
def test_the_build_packs_and_sums_the_test_plugin_only_for_a_device_test_release(tmp_path, with_test_plugin):
    out = tmp_path / "out"
    out.mkdir()
    (out / "bathysphere-0.1.0-x86_64.tar.gz").write_text("x")
    subprocess.run("sha256sum bathysphere-0.1.0-x86_64.tar.gz >SHA256SUMS", shell=True, cwd=out, check=True)
    (tmp_path / "bin").mkdir()
    (tmp_path / "bin" / "npm").write_text('#!/bin/sh\necho npm >>"$RUNNER_TEMP/calls"\n')
    (tmp_path / "bin" / "node").write_text('#!/bin/sh\necho node >>"$RUNNER_TEMP/calls"\nwhile [ $# -gt 0 ]; do [ "$1" = --out ] && echo bpk >"$2"; shift; done\n')
    for f in ("npm", "node"):
        (tmp_path / "bin" / f).chmod(0o755)
    env = {**os.environ, "PATH": f"{tmp_path / 'bin'}:{os.environ['PATH']}", "RUNNER_TEMP": str(tmp_path), "GITHUB_OUTPUT": str(tmp_path / "output"),
           "GITHUB_STEP_SUMMARY": str(tmp_path / "summary"), "VERSION": "0.1.0", "TEST_PLUGIN": "true" if with_test_plugin else "false"}
    r = subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", _step(SUMS)], cwd=tmp_path, env=env, capture_output=True, text=True, timeout=60)
    assert r.returncode == 0, r.stdout + r.stderr
    test = out / "bathysphere-0.1.0-test-plugin.bpk"
    assert test.exists() == with_test_plugin
    assert (tmp_path / "calls").exists() == with_test_plugin
    sums = (out / "SHA256SUMS").read_text()
    assert ("bathysphere-0.1.0-test-plugin.bpk" in sums) == with_test_plugin
    assert (tmp_path / "output").read_text() == f"sums={hashlib.sha256(sums.encode()).hexdigest()}\n"
