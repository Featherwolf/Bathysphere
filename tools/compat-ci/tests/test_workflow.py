# SPDX-License-Identifier: GPL-2.0-or-later
"""The compat-ci workflow keeps its safety properties: pinned actions, no expressions inside
shell scripts, one job with a write permission and only where it is meant to run, and no
third-party package in the jobs whose reports that job acts on. Read as text (standard library
only); the layout is the one GitHub's YAML uses for this file."""
import os
import re

from conftest import REPO_ROOT

WORKFLOW = os.path.join(REPO_ROOT, ".github", "workflows", "compat-ci.yml")


def _text() -> str:
    with open(WORKFLOW, encoding="utf-8") as f:
        return f.read()


def _jobs(text: str) -> dict[str, str]:
    """Job name -> the job's lines (two-space indented keys under `jobs:`)."""
    body = text.split("\njobs:\n", 1)[1]
    out, name, lines = {}, None, []
    for line in body.split("\n"):
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if m:
            if name:
                out[name] = "\n".join(lines)
            name, lines = m.group(1), []
        elif name:
            lines.append(line)
    if name:
        out[name] = "\n".join(lines)
    return out


def _run_blocks(text: str) -> list[str]:
    """The shell scripts of every `run:` (block scalars and one-liners)."""
    lines = text.split("\n")
    out = []
    for i, line in enumerate(lines):
        m = re.match(r"^(\s*)(?:- )?run:\s*(.*)$", line)
        if not m:
            continue
        indent, rest = len(m.group(1)), m.group(2)
        if rest and rest[0] not in "|>":
            out.append(rest)
            continue
        block = []
        for nxt in lines[i + 1:]:
            if nxt.strip() and len(nxt) - len(nxt.lstrip()) <= indent:
                break
            block.append(nxt)
        out.append("\n".join(block))
    return out


def test_every_action_is_pinned_by_commit_with_a_version_comment():
    uses = re.findall(r"^\s*(?:- )?uses:\s*(\S+)(.*)$", _text(), re.M)
    assert uses
    for ref, rest in uses:
        assert re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_./-]+)?@[0-9a-f]{40}", ref), ref
        assert re.fullmatch(r"\s*# v[0-9]+\.[0-9]+\.[0-9]+\s*", rest), f"{ref}: no version comment"


def test_no_expression_inside_a_shell_script():
    blocks = _run_blocks(_text())
    assert len(blocks) > 10
    for b in blocks:
        assert "${{" not in b, b          # untrusted values go through env:, never into the script text


def test_triggers_and_permissions():
    text = _text()
    assert "pull_request_target" not in text and "workflow_run" not in text
    top = text.split("\njobs:\n", 1)[0]
    assert re.search(r"^permissions:\n  contents: read\n", top, re.M)
    jobs = _jobs(text)
    assert {"selftest", "contract", "l3", "notify"} <= set(jobs)
    writers = {n for n, body in jobs.items() if re.search(r":\s*write\b", body)}
    assert writers == {"notify"}
    perms = re.search(r"\n    permissions:\n((?:      .*\n)+)", jobs["notify"] + "\n").group(1)
    assert sorted(re.findall(r"^\s+([a-z-]+):\s*(\w+)", perms, re.M)) == [("contents", "read"), ("issues", "write")]
    for n in ("selftest", "contract", "l3"):
        assert "permissions:" not in jobs[n]          # the workflow's contents: read
    assert "secrets." not in text


def test_notify_runs_only_on_the_default_branch_of_this_repository():
    jobs = _jobs(_text())
    n = jobs["notify"]
    cond = re.search(r"\n    if: >-\n((?:      .*\n)+)", n + "\n").group(1)
    cond = " ".join(cond.split())
    assert "github.repository == 'Featherwolf/bathysphere'" in cond
    assert "github.event_name == 'schedule'" in cond
    assert "github.ref == format('refs/heads/{0}', github.event.repository.default_branch)" in cond
    assert "pull_request" not in cond and "!cancelled()" in cond
    assert re.search(r"\n    concurrency:.*\n      group: compat-ci-notify\n      cancel-in-progress: false", n)
    assert "GITHUB_TOKEN: ${{ github.token }}" in n
    script = [b for b in _run_blocks(n) if "bathys_compat notify" in b]
    assert len(script) == 1 and "--strict" in script[0]       # a lost notification fails the job
    assert "setup-python" not in n and not any("pip" in b for b in _run_blocks(n))   # nothing next to the token


def test_report_jobs_run_no_third_party_package():
    jobs = _jobs(_text())
    for n in ("contract", "l3", "notify"):
        assert not any(re.search(r"\bpip3? install|\bnpm |\bnpx |curl |wget ", b) for b in _run_blocks(jobs[n])), n
    assert any("pip install" in b for b in _run_blocks(jobs["selftest"]))
    for n in ("selftest", "contract", "l3", "notify"):
        assert "persist-credentials: false" in jobs[n], n
