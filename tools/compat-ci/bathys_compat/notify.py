# SPDX-License-Identifier: GPL-2.0-or-later
"""Tell maintainers what a Steam beta build breaks, in one GitHub issue (`notify`).

Inputs are the reports of one compat-ci run: `check.json` (the L2 contract gate) and one
`l3-check` report per anchor pack. They become a *problem set*: every breaking L2 item (a
removed method, store or vgp event, an arity change, a GamepadButton change) and every L3 lookup
of a pack that applies to the build and does not resolve (or "no pack applies"). Packs for the
other bundler era are shown in the issue but are not problems: they serve the stable client.

The fingerprint is a hash of the sorted problem keys. Keys name the item and the change, never
the build, line numbers or candidates, so the same break on the next beta build has the same
fingerprint. The issue (label `steam-compat`, authored by the workflow's bot) carries it in hidden
comments on its first lines, with the revision and the problem keys:

* no problems: an open issue gets one "resolved" comment and is closed; otherwise nothing;
* no open issue: the label is created if missing, and a new issue is opened;
* an open issue with the same fingerprint: nothing;
* an open issue with another fingerprint: one comment saying what changed since its last state
  (new, resolved, still open), then its title and body are replaced;
* more than one open issue: the one with the current fingerprint (else the oldest) is kept, the
  others are closed with a comment pointing to it.

Comments carry a hidden marker with the revision they announce, and the notifier looks for it
before commenting, so a run that failed half-way (comment posted, update or close not) does not
comment twice. Any API failure is reported, not raised: `notify` exits 0 unless `--strict`.
A missing or malformed report means the state is unknown: nothing is changed.
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
import re
from dataclasses import dataclass, field

from . import ghapi, issue as issue_mod, mdsafe
from .l3check import REPORT_SCHEMA as L3_SCHEMA

CHECK_SCHEMA = "bathysphere.compat-check/1"
LABEL = "steam-compat"
LABEL_COLOR = "d93f0b"
LABEL_DESCRIPTION = "A Steam beta change breaks the L2 contract or an L3 anchor pack (opened by compat-ci)"
BOT_LOGIN = "github-actions[bot]"
MARK = "<!-- bathysphere:steam-compat"
STATE_KEYS_MAX = 80
MAX_BODY = 60_000          # GitHub's limit is 65,536 characters
MAX_COMMENT = 30_000
_FP_SALT = "bathysphere.steam-compat/1"
_HEAD = re.compile(r"<!-- bathysphere:steam-compat v=1 fp=([0-9a-f]{24}) rev=([0-9]{1,9}) -->\r?\n"
                   r"(?:<!-- bathysphere:steam-compat-state ([A-Za-z0-9+/=]{0,40000}) -->\r?\n)?")
_STATUSES = ("resolved", "ambiguous", "missing", "blocked")


class InputError(ValueError):
    """A report is missing or malformed: the state is unknown."""


# ---------------------------------------------------------------------------- inputs
def _req(cond: bool, where: str, msg: str) -> None:
    if not cond:
        raise InputError(f"{where}: {msg}")


def _strlist(x, where: str, name: str) -> list[str]:
    _req(isinstance(x, list) and all(isinstance(v, str) for v in x), where, f"'{name}' must be a list of strings")
    return x


def _intlist(x, where: str, name: str) -> list[int]:
    _req(isinstance(x, list) and all(isinstance(v, int) and not isinstance(v, bool) for v in x), where,
         f"'{name}' must be a list of integers")
    return x


def validate_check(rep: object, where: str = "check report") -> dict:
    _req(isinstance(rep, dict), where, "not a JSON object")
    _req(rep.get("schema") == CHECK_SCHEMA, where, f"schema is {rep.get('schema')!r}, expected {CHECK_SCHEMA!r}")
    br = rep.get("breaking")
    _req(isinstance(br, dict), where, "'breaking' must be an object")
    for k in ("methods_removed", "stores_removed", "vgp_events_removed", "gamepad_button_removed"):
        _strlist(br.get(k), where, f"breaking.{k}")
    _req(isinstance(br.get("arity_changed"), list), where, "'breaking.arity_changed' must be a list")
    for a in br["arity_changed"]:
        _req(isinstance(a, dict) and isinstance(a.get("method"), str), where, "bad arity_changed entry")
        _intlist(a.get("old"), where, "arity_changed.old")
        _intlist(a.get("new"), where, "arity_changed.new")
    _req(isinstance(br.get("gamepad_button_renumbered"), list), where, "'gamepad_button_renumbered' must be a list")
    for g in br["gamepad_button_renumbered"]:
        _req(isinstance(g, dict) and isinstance(g.get("name"), str) and isinstance(g.get("old"), int)
             and isinstance(g.get("new"), int), where, "bad gamepad_button_renumbered entry")
    for k in ("old", "new"):
        _req(rep.get(k) is None or isinstance(rep.get(k), dict), where, f"'{k}' must be an object")
    _req(isinstance(rep.get("ok"), bool), where, "'ok' must be a boolean")
    n = sum(len(v) for v in br.values() if isinstance(v, list))
    _req(rep["ok"] == (n == 0), where, "'ok' contradicts the breaking lists")
    for k in ("evidence", "warnings"):
        _req(k not in rep or isinstance(rep[k], dict), where, f"'{k}' must be an object")
    return rep


def validate_l3(rep: object, where: str = "l3 report") -> dict:
    _req(isinstance(rep, dict), where, "not a JSON object")
    _req(rep.get("schema") == L3_SCHEMA, where, f"schema is {rep.get('schema')!r}, expected {L3_SCHEMA!r}")
    _req(isinstance(rep.get("build"), dict), where, "'build' must be an object")
    _req(isinstance(rep.get("packs"), list) and rep["packs"], where, "'packs' must be a non-empty list")
    for p in rep["packs"]:
        _req(isinstance(p, dict) and isinstance(p.get("id"), str) and isinstance(p.get("applies"), bool)
             and isinstance(p.get("ok"), bool), where, "bad pack entry")
        _req(isinstance(p.get("lookups"), list) and isinstance(p.get("points"), dict), where,
             f"pack {p['id']!r}: 'lookups' and 'points' are required")
        for r in p["lookups"]:
            _req(isinstance(r, dict) and isinstance(r.get("id"), str) and r.get("status") in _STATUSES, where,
                 f"pack {p['id']!r}: bad lookup entry")
            for k in ("evidence", "matches", "candidates"):
                _req(isinstance(r.get(k, []), list), where, f"lookup {r['id']!r}: '{k}' must be a list")
        for name, pt in p["points"].items():
            _req(isinstance(pt, dict) and isinstance(pt.get("ok"), bool), where, f"point {name!r}: bad entry")
            _strlist(pt.get("lookups"), where, f"points.{name}.lookups")
            _strlist(pt.get("broken"), where, f"points.{name}.broken")
        broken = any(r["status"] != "resolved" for r in p["lookups"])
        _req(p["ok"] == (not broken), where, f"pack {p['id']!r}: 'ok' contradicts its lookups")
    _req(isinstance(rep.get("ok"), bool), where, "'ok' must be a boolean")
    return rep


def read_json(path: str, what: str):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        raise InputError(f"{what} {path}: not found (the job that writes it did not finish)") from None
    except OSError as e:
        raise InputError(f"{what} {path}: {e.strerror}") from None
    except ValueError as e:
        raise InputError(f"{what} {path}: invalid JSON ({e})") from None


# ---------------------------------------------------------------------------- problems
@dataclass(frozen=True)
class Problem:
    key: str       # stable: names the item and the change, never the build
    area: str      # "l2" | "l3"
    kind: str      # l2: removed|arity|store|vgp|gamepad-removed|gamepad-renumbered; l3: a status, or no-pack
    ref: tuple     # what the renderer needs to find the item again


def _arity(a: list[int]) -> str:
    return ",".join(str(x) for x in sorted(set(a)))


describe = issue_mod.describe


@dataclass
class Snapshot:
    check: dict
    l3: list[dict]
    problems: list[Problem]
    applicable: list[dict]
    report_only: list[dict]
    l2_build: dict
    l3_build: dict
    notes: list[str] = field(default_factory=list)

    @property
    def keys(self) -> list[str]:
        return sorted({p.key for p in self.problems})

    @property
    def fingerprint(self) -> str:
        return fingerprint(self.keys)

    @property
    def build(self) -> dict:
        """The build the issue is about: the newer of the two (normally they are the same)."""
        a, b = self.l2_build or {}, self.l3_build or {}
        return max((b, a), key=lambda x: (str(x.get("date") or ""), str(x.get("clstamp") or "")))


def fingerprint(keys) -> str:
    return hashlib.sha256((_FP_SALT + "\n" + "\n".join(sorted(set(keys)))).encode()).hexdigest()[:24]


def snapshot(check: dict, l3_reports: list[dict], where: list[str] | None = None) -> Snapshot:
    where = where or ["check report"] + [f"l3 report {i + 1}" for i in range(len(l3_reports))]
    validate_check(check, where[0])
    _req(bool(l3_reports), "inputs", "at least one l3-check report is needed")
    for rep, w in zip(l3_reports, where[1:]):
        validate_l3(rep, w)
    commits = {(r["build"].get("commit") or r["build"].get("id")) for r in l3_reports}
    _req(len(commits) == 1, "l3 reports", "they are for different Steam builds")
    seen = set()
    for r in l3_reports:
        for p in r["packs"]:
            _req(p["id"] not in seen, "l3 reports", f"pack {p['id']!r} appears in two reports")
            seen.add(p["id"])
    problems: list[Problem] = []
    br = check["breaking"]
    for m in br["methods_removed"]:
        problems.append(Problem(f"l2:removed:{m}", "l2", "removed", ("methods", m)))
    for a in br["arity_changed"]:
        problems.append(Problem(f"l2:arity:{a['method']}:{_arity(a['old'])}>{_arity(a['new'])}", "l2", "arity",
                                ("methods", a["method"])))
    for s in br["stores_removed"]:
        problems.append(Problem(f"l2:store:{s}", "l2", "store", ("stores", s)))
    for v in br["vgp_events_removed"]:
        problems.append(Problem(f"l2:vgp:{v}", "l2", "vgp", ("vgp_events", v)))
    for g in br["gamepad_button_removed"]:
        problems.append(Problem(f"l2:gamepad-removed:{g}", "l2", "gamepad-removed", ("gamepad_button", g)))
    for g in br["gamepad_button_renumbered"]:
        problems.append(Problem(f"l2:gamepad-renumbered:{g['name']}:{g['old']}>{g['new']}", "l2",
                                "gamepad-renumbered", ("gamepad_button", g["name"])))
    applicable, report_only = [], []
    for rep in l3_reports:
        for p in rep["packs"]:
            (applicable if p["applies"] else report_only).append(p)
    l3_build = l3_reports[0]["build"]
    if not applicable:
        bundler = l3_build.get("bundler") if isinstance(l3_build.get("bundler"), str) else "unknown"
        problems.append(Problem(f"l3:no-pack:{bundler}", "l3", "no-pack", ("build", bundler)))
    for p in applicable:
        for r in p["lookups"]:
            if r["status"] != "resolved":
                problems.append(Problem(f"l3:{p['id']}:{r['id']}:{r['status']}", "l3", r["status"], (p["id"], r["id"])))
    notes = []
    l2_build = check.get("new") or {}
    c2, c3 = l2_build.get("commit"), l3_build.get("commit")
    if c2 and c3 and c2 != c3:
        notes.append("The L2 check and the L3 check read different builds (SteamTracking moved between the two "
                     "jobs); each section says which build it is about.")
    return Snapshot(check, l3_reports, problems, applicable, report_only, l2_build, l3_build, notes)


def load(check_path: str, l3_paths: list[str]) -> Snapshot:
    check = read_json(check_path, "check report")
    reps = [read_json(p, "l3-check report") for p in l3_paths]
    return snapshot(check, reps, [f"check report {check_path}"] + [f"l3-check report {p}" for p in l3_paths])


# ---------------------------------------------------------------------------- where plugins depend on L2
def impact_sources(repo_root: str | None) -> dict:
    """The shim's host-internal list and the plugin-callable allowlist (SPEC §7.2), when the
    checkout has them."""
    out: dict = {"host_internal": None, "plugin_callable": None}
    if not repo_root:
        return out
    hi = os.path.join(repo_root, "packages", "shim", "src", "host-internal.json")
    pc = os.path.join(repo_root, "crates", "bathys-steam", "plugin-callable.json")
    try:
        with open(hi, encoding="utf-8") as f:
            data = json.load(f)
        methods = data if isinstance(data, list) else (data.get("methods") if isinstance(data, dict) else None)
        if isinstance(methods, dict):
            methods = list(methods)
        if isinstance(methods, list):
            out["host_internal"] = {m for m in methods if isinstance(m, str)}
    except (OSError, ValueError):
        pass
    try:
        with open(pc, encoding="utf-8") as f:
            data = json.load(f)
        if isinstance(data, dict) and isinstance(data.get("methods"), dict):
            out["plugin_callable"] = {k: (v.get("permission") if isinstance(v, dict) else None)
                                      for k, v in data["methods"].items() if isinstance(k, str)}
    except (OSError, ValueError):
        pass
    return out


# ---------------------------------------------------------------------------- run link
_RUN_URL = re.compile(r"https://[A-Za-z0-9.-]{1,253}(?::[0-9]{1,5})?/[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}"
                      r"/actions/runs/[0-9]{1,20}(?:/attempts/[0-9]{1,5})?")


def run_url(explicit: str | None, env=os.environ) -> str | None:
    """The workflow run's URL: --run-url, else built from GITHUB_SERVER_URL, GITHUB_REPOSITORY and
    GITHUB_RUN_ID. Anything that is not a plain https Actions run URL is dropped."""
    url = explicit
    if not url and env.get("GITHUB_RUN_ID") and env.get("GITHUB_REPOSITORY"):
        url = (f"{(env.get('GITHUB_SERVER_URL') or 'https://github.com').rstrip('/')}/{env['GITHUB_REPOSITORY']}"
               f"/actions/runs/{env['GITHUB_RUN_ID']}")
    return url if url and _RUN_URL.fullmatch(url) else None


# ---------------------------------------------------------------------------- hidden state
@dataclass
class IssueState:
    fp: str | None
    rev: int
    keys: list[str] | None      # None: unknown (no or damaged state line)
    truncated: bool = False


def header(fp: str, rev: int, keys: list[str]) -> str:
    keys = sorted(set(keys))
    state = {"v": 1, "keys": [k[:200] for k in keys[:STATE_KEYS_MAX]], "n": len(keys)}
    b64 = base64.b64encode(json.dumps(state, separators=(",", ":")).encode()).decode()
    return f"{MARK} v=1 fp={fp} rev={rev} -->\n<!-- bathysphere:steam-compat-state {b64} -->\n"


def parse_state(body: str) -> IssueState | None:
    """The state on an issue's first lines; None if the body does not start with the marker.
    Only the very start counts, so a snippet quoted further down cannot pose as the state."""
    m = _HEAD.match(body or "")
    if not m:
        return IssueState(None, 0, None) if (body or "").startswith(MARK + " ") else None
    keys, truncated = None, False
    if m.group(3):
        try:
            st = json.loads(base64.b64decode(m.group(3), validate=True))
            if isinstance(st, dict) and isinstance(st.get("keys"), list) and \
                    all(isinstance(k, str) and len(k) <= 200 for k in st["keys"]):
                keys = st["keys"][:STATE_KEYS_MAX]
                truncated = isinstance(st.get("n"), int) and st["n"] > len(keys)
        except (ValueError, TypeError):
            keys = None
    return IssueState(m.group(1), int(m.group(2)), keys, truncated)


def event_marker(event: str, rev: int, fp: str | None = None, extra: str = "") -> str:
    return f"{MARK} event={event} rev={rev}" + (f" fp={fp}" if fp else "") + (f" {extra}" if extra else "") + " -->"


# ---------------------------------------------------------------------------- the state machine
def _ours(i: dict, bot: str | None) -> bool:
    return parse_state(i.get("body") or "") is not None and (not bot or i.get("author") == bot)


def _commented(tracker: ghapi.IssueTracker, number: int, marker: str, bot: str | None) -> bool:
    for c in tracker.comments(number):
        if (c.get("body") or "").startswith(marker) and (not bot or c.get("author") == bot):
            return True
    return False


def _cap(body: str, limit: int) -> str:
    if len(body) <= limit:
        return body
    return body[:limit - 120].rsplit("\n", 1)[0] + "\n\n(cut: the full reports are in the run's artifacts)\n"


def _issue_text(snap: Snapshot, fp: str, rev: int, run: str | None, impact: dict | None) -> tuple[str, str]:
    head = header(fp, rev, snap.keys)
    title, body = issue_mod.render(snap, run=run, impact=impact, budget=MAX_BODY - len(head) - 200)
    return title, _cap(head + body, MAX_BODY)


def sync(tracker: ghapi.IssueTracker, snap: Snapshot, *, label: str = LABEL, bot: str | None = BOT_LOGIN,
         run: str | None = None, impact: dict | None = None) -> dict:
    """Bring the repository's steam-compat issue in line with `snap`. Never raises ApiError:
    failures are in the result's `errors` (and `action` is "failed" when the main step failed)."""
    fp = snap.fingerprint
    res = {"action": None, "issue": None, "fingerprint": fp, "problems": len(snap.keys), "duplicates_closed": [],
           "label_created": False, "errors": []}
    try:
        mine = [i for i in tracker.open_issues(label) if _ours(i, bot)]
    except ghapi.ApiError as e:
        res.update(action="failed", errors=[f"listing open {label} issues: {e}"])
        return res
    states = {i["number"]: parse_state(i["body"]) for i in mine}
    same = [i for i in mine if states[i["number"]].fp == fp]
    keeper = (same or mine or [None])[0]
    dupes = [i for i in mine if i is not keeper]

    try:
        if not snap.problems:
            if keeper is None:
                res["action"] = "none"
            else:
                _resolve(tracker, keeper, states[keeper["number"]], snap, run, bot)
                res.update(action="resolved", issue=keeper["number"])
        elif keeper is None:
            try:
                res["label_created"] = tracker.ensure_label(label, LABEL_COLOR, LABEL_DESCRIPTION)
            except ghapi.ApiError as e:
                res["errors"].append(f"creating the {label} label: {e}")
            title, body = _issue_text(snap, fp, 1, run, impact)
            created = tracker.create_issue(title, body, [label])
            res.update(action="created", issue=created.get("number"))
        elif states[keeper["number"]].fp == fp:
            res.update(action="unchanged", issue=keeper["number"])
        else:
            st = states[keeper["number"]]
            rev = st.rev + 1
            marker = event_marker("changed", rev, fp)
            if not _commented(tracker, keeper["number"], marker, bot):
                tracker.add_comment(keeper["number"],
                                    _cap(marker + "\n" + issue_mod.render_change(st, snap, run=run), MAX_COMMENT))
            title, body = _issue_text(snap, fp, rev, run, impact)
            tracker.update_issue(keeper["number"], title=title, body=body)
            res.update(action="updated", issue=keeper["number"])
    except ghapi.ApiError as e:
        res["action"] = "failed"
        res["issue"] = keeper["number"] if keeper else None
        res["errors"].append(str(e))

    for d in dupes:
        try:
            if not snap.problems:
                _resolve(tracker, d, states[d["number"]], snap, run, bot)
            else:
                marker = event_marker("duplicate", states[d["number"]].rev + 1, extra=f"of={keeper['number']}")
                if not _commented(tracker, d["number"], marker, bot):
                    tracker.add_comment(d["number"], marker + "\n" + issue_mod.render_duplicate(keeper["number"]))
                tracker.close_issue(d["number"], "not_planned")
            res["duplicates_closed"].append(d["number"])
        except ghapi.ApiError as e:
            res["errors"].append(f"closing duplicate #{d['number']}: {e}")
    return res


def _resolve(tracker, i: dict, st: IssueState, snap: Snapshot, run: str | None, bot: str | None) -> None:
    marker = event_marker("resolved", st.rev + 1)
    if not _commented(tracker, i["number"], marker, bot):
        tracker.add_comment(i["number"], _cap(marker + "\n" + issue_mod.render_resolved(st, snap, run=run), MAX_COMMENT))
    tracker.close_issue(i["number"], "completed")


def summary_markdown(res: dict, repo: str | None, server: str = "https://github.com") -> str:
    """The notify job's summary (only our own data, plus escaped error text)."""
    n = res.get("issue")
    ok_repo = isinstance(repo, str) and ghapi._REPO.fullmatch(repo) is not None
    link = (f"[#{n}]({server.rstrip('/')}/{repo}/issues/{n})" if isinstance(n, int) and n > 0 and ok_repo
            else (f"#{n}" if n else "none"))
    words = {"created": "opened a new issue", "updated": "commented on what changed and updated the issue",
             "unchanged": "the open issue already describes this state; nothing changed",
             "resolved": "commented that it is resolved and closed the issue", "none": "nothing to report",
             "failed": "FAILED (see the errors)", "skipped": "skipped: the reports could not be read"}
    out = ["### Steam compat notifier", "",
           f"- result: {words.get(res.get('action'), res.get('action'))}" + (" (dry run)" if res.get("dry_run") else ""),
           f"- issue: {link}",
           f"- problems: {res.get('problems')}" + (f", fingerprint `{res['fingerprint']}`" if res.get("fingerprint") else "")]
    if res.get("duplicates_closed"):
        out.append("- closed duplicates: " + ", ".join(f"#{x}" for x in res["duplicates_closed"]))
    for e in res.get("errors") or []:
        out.append(f"- error: {mdsafe.text(e, 400)}")
    return "\n".join(out) + "\n"
