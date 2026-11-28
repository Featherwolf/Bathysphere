#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""lint-workflows.py [--remote] [workflow dir]

Checks the rules every workflow of the catalog repository follows (README "Workflow rules"):

- top-level `permissions: {}`; every job states its own permissions;
- every third-party action is pinned to a full 40-hex commit with a `# vX.Y.Z` comment, and with
  --remote the commit is what `git ls-remote` gives for that tag (an annotated tag is peeled);
- no `${{ ... }}` expression inside a `run:` script (values reach scripts through `env:` only);
- every actions/checkout sets persist-credentials, and only jobs that push to the published branch
  set it to true;
- secrets appear only in jobs that run in an environment, never in pull_request-triggered jobs
  without one, and never in a `run:` line;
- actions/setup-node turns its automatic package-manager cache off (no cache in any job);
- no `pull_request_target` or `workflow_run` trigger (both run trusted code next to data or
  artifacts from an untrusted run, the usual artifact-poisoning setup);
- in a workflow that pull requests trigger, a job with an environment runs only when its `if:`
  requires `github.event_name == 'workflow_dispatch'` (an `if:` that is merely present, such as
  `always()`, would let pull_request runs request the environment).
Exit status 1 on any finding.
"""

import re
import subprocess
import sys
from pathlib import Path

import yaml

PIN = re.compile(r"^(?P<repo>[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)(?P<path>/[^@]*)?@(?P<sha>[0-9a-f]{40})$")
EXPR = re.compile(r"\$\{\{")
SECRET = re.compile(r"secrets\.[A-Za-z_]")


def main(argv: list[str]) -> int:
    remote = "--remote" in argv
    args = [a for a in argv if a != "--remote"]
    wdir = Path(args[0]) if args else Path(__file__).resolve().parent.parent / ".github/workflows"
    problems: list[str] = []
    pins: dict[tuple[str, str], str] = {}

    for wf in sorted(wdir.glob("*.yml")):
        text = wf.read_text()
        doc = yaml.safe_load(text)
        name = wf.name
        if not text.startswith("# SPDX-License-Identifier: GPL-2.0-or-later"):
            problems.append(f"{name}: no SPDX header")
        if doc.get("permissions") != {}:
            problems.append(f"{name}: top-level permissions must be {{}}")
        # PyYAML reads the key `on` as True.
        triggers = doc.get("on", doc.get(True, {})) or {}
        if isinstance(triggers, str):
            triggers = {triggers: None}
        elif isinstance(triggers, list):
            triggers = {t: None for t in triggers}
        for bad in ("pull_request_target", "workflow_run"):
            if bad in triggers:
                problems.append(f"{name}: {bad} trigger (trusted code next to untrusted data or artifacts)")
        for line_no, line in enumerate(text.splitlines(), 1):
            m = re.match(r"^\s*-?\s*uses:\s*(\S+)(\s*#\s*(\S+))?", line)
            if not m or m.group(1).startswith("./"):
                continue
            ref, tag = m.group(1), m.group(3)
            p = PIN.match(ref)
            if not p:
                problems.append(f"{name}:{line_no}: {ref} is not pinned to a full commit")
                continue
            if not tag or not re.match(r"^v\d+\.\d+\.\d+$", tag):
                problems.append(f"{name}:{line_no}: {ref} needs a '# vX.Y.Z' comment naming the tag")
                continue
            key = (p.group("repo"), tag)
            if pins.setdefault(key, p.group("sha")) != p.group("sha"):
                problems.append(f"{name}:{line_no}: {key[0]} {tag} pinned to two different commits")

        for job_id, job in (doc.get("jobs") or {}).items():
            where = f"{name}: job {job_id}"
            if "uses" in job:  # a reusable workflow call
                if "permissions" not in job:
                    problems.append(f"{where}: no permissions")
                continue
            if "permissions" not in job:
                problems.append(f"{where}: no permissions")
            env_name = job.get("environment")
            pushes = False
            job_text = yaml.safe_dump(job)
            for step in job.get("steps") or []:
                run = step.get("run")
                if isinstance(run, str):
                    if EXPR.search(run):
                        problems.append(f"{where}: an expression inside run: ({step.get('name', run.splitlines()[0])})")
                    if SECRET.search(run):
                        problems.append(f"{where}: a secret inside run:")
                    if "with-published.sh" in run:
                        pushes = True
                uses = step.get("uses", "")
                with_ = step.get("with") or {}
                if uses.startswith("actions/checkout@"):
                    pc = with_.get("persist-credentials")
                    if pc is None:
                        problems.append(f"{where}: actions/checkout without persist-credentials")
                    elif pc is True and with_.get("ref") != "published":
                        problems.append(f"{where}: persist-credentials true on a checkout other than the published branch")
                if uses.startswith("actions/setup-node@") and with_.get("package-manager-cache") is not False:
                    problems.append(f"{where}: setup-node must set package-manager-cache: false")
                if uses.startswith("actions/cache"):
                    problems.append(f"{where}: no caches in catalog workflows")
            if SECRET.search(job_text) and not env_name:
                problems.append(f"{where}: uses a secret but runs in no environment")
            cond = str(job.get("if") or "")
            if env_name and "pull_request" in triggers and not re.search(
                r"github\.event_name\s*==\s*'workflow_dispatch'", cond
            ):
                problems.append(f"{where}: an environment job that pull requests can start (its if: must require workflow_dispatch)")
            creds = [s for s in job.get("steps") or [] if (s.get("with") or {}).get("persist-credentials") is True]
            if creds and not pushes:
                problems.append(f"{where}: persists credentials but never pushes")

    if remote:
        for (repo, tag), sha in sorted(pins.items()):
            out = subprocess.run(["git", "ls-remote", f"https://github.com/{repo}", f"refs/tags/{tag}", f"refs/tags/{tag}^{{}}"],
                                 capture_output=True, text=True, timeout=60, check=False).stdout.split("\n")
            refs = dict(reversed(line.split("\t")) for line in out if "\t" in line)
            want = refs.get(f"refs/tags/{tag}^{{}}") or refs.get(f"refs/tags/{tag}")
            if want != sha:
                problems.append(f"{repo} {tag}: pinned {sha}, git ls-remote says {want}")
            else:
                print(f"{repo} {tag} = {sha}")

    for p in problems:
        print(f"lint: {p}", file=sys.stderr)
    print(f"workflows: {len(list(wdir.glob('*.yml')))} files, {len(pins)} pinned actions, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
