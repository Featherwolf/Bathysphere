# SPDX-License-Identifier: GPL-2.0-or-later
"""notify: problem set, fingerprint and the issue state machine, against fakes (never the real API)."""
import copy
import json

import pytest

from bathys_compat import ghapi, notify
from bathys_compat.cli import main

from fake_github import BOT, FakeServer, FakeTracker

OLD = {"clstamp": "11229305", "commit": "7857b7d4634423f6343942d07bf53ff6913a8b75",
       "date": "2026-11-12T09:27:08+00:00", "bundler": "webpack", "source": "steamtracking"}
BETA = {"id": "a1743f64", "clstamp": "11255874", "commit": "a1743f649c5d368e7461d95620f84501749bd87b",
        "date": "2026-11-19T01:21:27+00:00", "bundler": "vite", "source": "steamtracking",
        "js_files": 73, "css_files": 31, "js_bytes": 22731423}
BETA2 = dict(BETA, id="eadba96c", clstamp="11272995", commit="eadba96ce7ebbf78f2932ade104b968595ca8543",
             date="2026-11-25T10:40:26+00:00")
EMPTY_BREAKING = {"methods_removed": [], "arity_changed": [], "stores_removed": [], "vgp_events_removed": [],
                  "gamepad_button_removed": [], "gamepad_button_renumbered": []}
POINTS = {"quickAccessTab": ["core.react", "qam.tabsHost"],
          "gamePageSection": ["core.react", "gamePage.anchor", "gamePage.containerClass"],
          "libraryContextMenu": ["core.react", "contextMenu.libraryApp"],
          "themes": ["theme.qamContainer"]}
LOOKUPS = ["core.react", "qam.tabsHost", "gamePage.anchor", "gamePage.containerClass", "contextMenu.libraryApp",
           "theme.qamContainer"]


def check_report(removed=(), arity=(), build=BETA, evidence=None):
    br = copy.deepcopy(EMPTY_BREAKING)
    br["methods_removed"] = list(removed)
    br["arity_changed"] = [{"method": m, "old": o, "new": n} for m, o, n in arity]
    n = sum(len(v) for v in br.values())
    rep = {"schema": "bathysphere.compat-check/1", "ok": n == 0, "old": OLD, "new": build, "breaking": br,
           "breaking_count": n, "warnings": {"arity_unobservable": [], "gamepad_button_value_reused": []},
           "additions": {"methods": [], "arity_now_observed": [], "stores": [], "vgp_events": [],
                         "gamepad_button": []}}
    if evidence is not None:
        rep["evidence"] = evidence
    return rep


def lookup(lid, status="resolved", *, line=10, snippet="x", cand=None):
    r = {"id": lid, "kind": "cssClass" if "Class" in lid or lid.startswith("theme") else "component",
         "description": f"what {lid} finds", "eras": ["vite"], "era_ok": True, "status": status,
         "result": {"file": "ui.js"} if status == "resolved" else None,
         "evidence": [{"file": "ui.js", "line": line, "column": 1, "offset": 5, "snippet": snippet}]
         if status == "resolved" else [],
         "matches": [], "candidates": []}
    if status == "missing":
        r["hint"] = f"{lid}: no class map has the key"
        r["candidates"] = [cand or {"rank": 1, "score": 0.89, "identity": {"class": "hKFZHHtKR24-"},
                                    "evidence": [{"file": "css/sp.css", "line": line, "column": 1, "offset": 9,
                                                  "snippet": ".BasicUI .hKFZHHtKR24- {"}],
                                    "why": "its CSS rules match", "suggest": {"observedClass": "hKFZHHtKR24-"}}]
    if status == "ambiguous":
        r["matches"] = [{"identity": {"file": "a.js", "binding": "Xa"},
                         "evidence": [{"file": "a.js", "line": 1, "column": 1, "offset": 0, "snippet": "Xa"}]},
                        {"identity": {"file": "b.js", "binding": "Xb"},
                         "evidence": [{"file": "b.js", "line": 2, "column": 1, "offset": 0, "snippet": "Xb"}]}]
        r["match_count"] = 2
    if status == "blocked":
        r["blocked_by"] = ["core.react"]
    return r


def l3_report(pack_id="steamui-vite", applies=True, statuses=None, build=BETA, line=10, version=1):
    statuses = statuses or {}
    lks = [lookup(x, statuses.get(x, "resolved"), line=line) for x in LOOKUPS]
    by = {r["id"]: r for r in lks}
    points = {name: {"ok": all(by[x]["status"] == "resolved" for x in ids), "lookups": ids,
                     "broken": [x for x in ids if by[x]["status"] != "resolved"], "description": name}
              for name, ids in POINTS.items()}
    ok = all(r["status"] == "resolved" for r in lks)
    bundler = "vite" if pack_id.endswith("vite") else "webpack"
    pack = {"path": f"/w/packages/shim-l3/anchors/{bundler}.json", "id": pack_id, "version": version,
            "appliesTo": {"bundler": bundler}, "applies": applies,
            "applies_reason": "bundler matches" if applies else f"pack is for {bundler} builds",
            "ok": ok, "summary": {s: sum(1 for r in lks if r["status"] == s) for s in
                                  ("resolved", "ambiguous", "missing", "blocked")},
            "points": points, "lookups": lks}
    rep = {"schema": "bathysphere.l3-check/1", "build": build, "packs": [pack], "ok": applies and ok,
           "applicable_packs": [pack_id] if applies else []}
    if not applies:
        rep["problem"] = "no anchor pack applies to this build"
    return rep


def snap(check=None, vite=None, webpack=None):
    return notify.snapshot(check or check_report(), [webpack or l3_report("steamui-webpack", applies=False),
                                                     vite or l3_report()])


BROKEN = dict(check=check_report(arity=[("Installs.OpenInstallWizard", [1], [2])]),
              vite=l3_report(statuses={"gamePage.containerClass": "missing"}))
RUN = "https://github.com/owner/repo/actions/runs/42"


# ---------------------------------------------------------------------------- problem set and fingerprint
def test_fingerprint_ignores_build_lines_and_candidates_but_not_the_change():
    a = snap(**BROKEN)
    other_build = snap(check=check_report(arity=[("Installs.OpenInstallWizard", [1], [2])], build=BETA2),
                       vite=l3_report(statuses={"gamePage.containerClass": "missing"}, build=BETA2, line=999),
                       webpack=l3_report("steamui-webpack", applies=False, build=BETA2))
    assert a.keys == other_build.keys and a.fingerprint == other_build.fingerprint
    assert a.keys == ["l2:arity:Installs.OpenInstallWizard:1>2", "l3:steamui-vite:gamePage.containerClass:missing"]
    other_arity = snap(check=check_report(arity=[("Installs.OpenInstallWizard", [1], [3])]), vite=BROKEN["vite"])
    other_status = snap(check=BROKEN["check"], vite=l3_report(statuses={"gamePage.containerClass": "ambiguous"}))
    assert len({a.fingerprint, other_arity.fingerprint, other_status.fingerprint}) == 3
    # the pack for the other era is report only: its breaks are not problems
    wp_broken = l3_report("steamui-webpack", applies=False, statuses={"theme.qamContainer": "missing"})
    assert snap(webpack=wp_broken).problems == [] and snap().fingerprint == notify.fingerprint([])


def test_no_pack_applies_is_a_problem():
    s = notify.snapshot(check_report(), [l3_report("steamui-webpack", applies=False)])
    assert s.keys == ["l3:no-pack:vite"]
    title, body = notify.issue_mod.render(s)
    assert "no L3 anchor pack for vite" in title and "No anchor pack applies to this build" in body
    assert "add a pack for this bundler" in body


def test_no_pack_applies_shows_the_closest_pack_with_its_candidates():
    """A bundler switch (the real 2026-11-19 case): no pack applies; the maintainer writes the
    new pack from the closest one, so the issue must show that pack's broken lookups with their
    candidates and suggested changes, not just their ids."""
    wp = l3_report("steamui-webpack", applies=False, statuses={"gamePage.containerClass": "missing",
                                                               "theme.qamContainer": "missing"})
    s = notify.snapshot(check_report(), [wp])
    title, body = notify.issue_mod.render(s)
    assert "`steamui-webpack` v1 (does not apply to this build; the closest pack" in body
    assert "4 of 6 lookups resolve" in body
    assert "<details><summary>gamePage.containerClass: missing, 1 candidate</summary>" in body
    assert "Candidate 1 (score 0.89): `hKFZHHtKR24-`" in body and "Suggested change:" in body
    steps = body.split("## Next steps", 1)[1]
    assert "Copy `packages/shim-l3/anchors/webpack.json` (4 of 6 lookups resolve on this build) to " \
           "`packages/shim-l3/anchors/vite.json`" in steps
    assert "- `gamePage.containerClass` (missing): candidate 1: `hKFZHHtKR24-`" in steps
    assert "- `theme.qamContainer` (missing): candidate 1: `hKFZHHtKR24-`" in steps
    assert '"clstamp": "11255874"' in steps                     # the verified entry to add
    # every point is unavailable, so nothing "keeps working"
    users = body.split("## What users would see", 1)[1].split("## L2", 1)[0]
    assert "Every L3 point is unavailable" in users and "keep working" not in users
    assert "Packs for the other bundler era" not in body       # the only pack is shown in full instead
    # a second pack for another era stays a one-line, report-only entry
    other = l3_report("steamui-other", applies=False, statuses={"core.react": "missing", "qam.tabsHost": "missing",
                                                                "gamePage.anchor": "missing"})
    other["packs"][0]["path"] = "/w/packages/shim-l3/anchors/other.json"
    s2 = notify.snapshot(check_report(), [wp, other])
    _, body2 = notify.issue_mod.render(s2)
    assert "`steamui-webpack` v1 (does not apply to this build; the closest pack" in body2
    assert "- `steamui-other` v1 does not apply to this build" in body2


@pytest.mark.parametrize("mutate, msg", [
    (lambda c, l: c.update(ok=True), "contradicts"),
    (lambda c, l: c.update(schema="x"), "schema"),
    (lambda c, l: c["breaking"].update(methods_removed=[1]), "list of strings"),
    (lambda c, l: l["packs"][0]["lookups"][0].update(status="weird"), "bad lookup"),
    (lambda c, l: l["packs"][0].update(ok=True), "contradicts"),
    (lambda c, l: l.update(packs=[]), "non-empty"),
])
def test_malformed_reports_are_refused(mutate, msg):
    c, l = check_report(removed=["Apps.X"]), l3_report(statuses={"gamePage.anchor": "missing"})
    mutate(c, l)
    with pytest.raises(notify.InputError, match=msg):
        notify.snapshot(c, [l])


def test_reports_for_different_builds_or_duplicate_packs_are_refused():
    with pytest.raises(notify.InputError, match="different Steam builds"):
        notify.snapshot(check_report(), [l3_report(build=BETA), l3_report("steamui-webpack", False, build=BETA2)])
    with pytest.raises(notify.InputError, match="two reports"):
        notify.snapshot(check_report(), [l3_report(), l3_report()])
    # L2 and L3 on different builds: allowed, with a note
    s = notify.snapshot(check_report(build=BETA2), [l3_report()])
    assert s.notes and s.build["clstamp"] == "11272995"


# ---------------------------------------------------------------------------- the state machine
def test_new_issue_then_unchanged():
    t = FakeTracker()
    s = snap(**BROKEN)
    r = notify.sync(t, s, run=RUN)
    assert r["action"] == "created" and r["issue"] == 1 and r["label_created"] and not r["errors"]
    i = t.issues[1]
    assert i["labels"] == ["steam-compat"]
    assert i["title"] == ("Steam beta CLSTAMP 11255874 (2026-11-19): 1 L2 signature change, "
                          "1 game-page lookup missing")
    st = notify.parse_state(i["body"])
    assert st.fp == s.fingerprint and st.rev == 1 and st.keys == s.keys
    assert RUN in i["body"] and "#artifacts" in i["body"]
    n = len(t.calls)
    # the same problems on the next beta build: nothing happens
    s2 = snap(check=check_report(arity=[("Installs.OpenInstallWizard", [1], [2])], build=BETA2),
              vite=l3_report(statuses={"gamePage.containerClass": "missing"}, build=BETA2, line=77),
              webpack=l3_report("steamui-webpack", applies=False, build=BETA2))
    assert notify.sync(t, s2) == dict(r, action="unchanged", label_created=False)
    assert t.calls[n:] == [("open_issues", "steam-compat")]
    assert len(t.open()) == 1


def test_changed_state_comments_once_and_replaces_the_body():
    t = FakeTracker()
    notify.sync(t, snap(**BROKEN))
    s = snap(check=check_report(removed=["Apps.GetCachedAppDetails"]),
             vite=l3_report(statuses={"gamePage.containerClass": "missing", "qam.tabsHost": "ambiguous"}))
    r = notify.sync(t, s, run=RUN)
    assert r["action"] == "updated" and r["issue"] == 1
    (c,) = t.comments_[1]
    assert c["body"].startswith(notify.event_marker("changed", 2, s.fingerprint))
    body = c["body"]
    new = body[body.index("New:"):body.index("Resolved since")]
    assert "Apps.GetCachedAppDetails removed" in new and "qam.tabsHost ambiguous" in new
    assert "Installs.OpenInstallWizard argument counts \\[1\\] → \\[2\\]" in body[body.index("Resolved since"):]
    assert "Still open: 1." in body
    st = notify.parse_state(t.issues[1]["body"])
    assert st.rev == 2 and st.fp == s.fingerprint
    assert "Quick Access lookup ambiguous" in t.issues[1]["title"]
    assert notify.sync(t, s)["action"] == "unchanged" and len(t.comments_[1]) == 1


def test_resolved_comments_once_and_closes():
    t = FakeTracker()
    notify.sync(t, snap(**BROKEN))
    r = notify.sync(t, snap(), run=RUN)
    assert r["action"] == "resolved" and r["issue"] == 1
    assert t.issues[1]["state"] == "closed" and t.issues[1]["state_reason"] == "completed"
    (c,) = t.comments_[1]
    assert c["body"].startswith(notify.event_marker("resolved", 2)) and "**Resolved**" in c["body"]
    assert "Installs.OpenInstallWizard" in c["body"]
    # clean and nothing open: nothing to do; a later break opens a new issue
    assert notify.sync(t, snap())["action"] == "none"
    assert notify.sync(t, snap(**BROKEN))["issue"] == 2


def test_clean_without_an_issue_does_nothing():
    t = FakeTracker()
    assert notify.sync(t, snap())["action"] == "none"
    assert t.writes() == []


def test_two_open_issues_keep_the_current_one():
    t = FakeTracker()
    s = snap(**BROKEN)
    old = t.add("old", notify.header(notify.fingerprint(["l2:removed:Apps.X"]), 3, ["l2:removed:Apps.X"]) + "old")
    cur = t.add("current", notify.header(s.fingerprint, 1, s.keys) + "current")
    r = notify.sync(t, s)
    assert r["action"] == "unchanged" and r["issue"] == cur and r["duplicates_closed"] == [old]
    assert t.issues[old]["state"] == "closed" and t.issues[old]["state_reason"] == "not_planned"
    assert f"#{cur}" in t.comments_[old][0]["body"] and t.issues[cur]["state"] == "open"
    # neither has the current state: the oldest is kept and updated
    t = FakeTracker()
    a = t.add("a", notify.header(notify.fingerprint(["x"]), 1, ["x"]))
    b = t.add("b", notify.header(notify.fingerprint(["y"]), 1, ["y"]))
    r = notify.sync(t, s)
    assert (r["action"], r["issue"], r["duplicates_closed"]) == ("updated", a, [b])
    assert len(t.open()) == 1
    # both open and the build is clean: both get resolved
    t = FakeTracker()
    a = t.add("a", notify.header(notify.fingerprint(["x"]), 1, ["x"]))
    b = t.add("b", notify.header(notify.fingerprint(["y"]), 1, ["y"]))
    r = notify.sync(t, snap())
    assert (r["action"], r["issue"], r["duplicates_closed"]) == ("resolved", a, [b]) and not t.open()


def test_only_the_bots_marked_issues_are_its_own():
    t = FakeTracker()
    s = snap(**BROKEN)
    human = t.add("a human's steam-compat issue", "please look at this", author="maintainer")
    forged = t.add("forged", notify.header(s.fingerprint, 1, s.keys), author="someone")   # would silence it
    quoted = t.add("quoted", "text\n" + notify.header(s.fingerprint, 1, s.keys))           # marker not at the start
    r = notify.sync(t, s)
    assert r["action"] == "created" and r["issue"] == 4
    assert all(t.issues[n]["state"] == "open" and t.comments_[n] == [] for n in (human, forged, quoted))
    assert t.issues[human]["body"] == "please look at this"
    # a forged "resolved" comment by someone else does not stop the real one
    t.comment_as(4, notify.event_marker("resolved", 2) + " forged", "someone")
    notify.sync(t, snap())
    assert [c["author"] for c in t.comments_[4]] == ["someone", BOT]
    # --bot-login '' accepts any author (e.g. a maintainer's own token while testing)
    t2 = FakeTracker(author="maintainer")
    notify.sync(t2, s, bot=None)
    assert notify.sync(t2, s, bot=None)["action"] == "unchanged"


def test_damaged_state_still_updates():
    t = FakeTracker()
    t.add("x", notify.MARK + " v=1 fp=zzz rev=oops -->\nedited by hand")
    r = notify.sync(t, snap(**BROKEN))
    assert r["action"] == "updated" and r["issue"] == 1
    assert "previous state of this issue could not be read" in t.comments_[1][0]["body"]
    assert notify.parse_state(t.issues[1]["body"]).rev == 1


# ---------------------------------------------------------------------------- API failures
def err(msg="HTTP 502", status=502):
    return ghapi.ApiError(msg, status)


def test_listing_failure_changes_nothing():
    t = FakeTracker()
    t.fail["open_issues"] = [ghapi.RateLimited("rate limited (HTTP 403, retry in 3000 s)", 403)]
    r = notify.sync(t, snap(**BROKEN))
    assert r["action"] == "failed" and "rate limited" in r["errors"][0] and t.writes() == []


def test_create_failure_and_label_failure():
    t = FakeTracker()
    t.fail["ensure_label"] = [err("HTTP 403 (the token lacks permission)", 403)]
    r = notify.sync(t, snap(**BROKEN))
    assert r["action"] == "created" and "label" in r["errors"][0]     # issue still opened
    t = FakeTracker()
    t.fail["create_issue"] = [err()]
    r = notify.sync(t, snap(**BROKEN))
    assert r["action"] == "failed" and r["issue"] is None and not t.open()
    assert notify.sync(t, snap(**BROKEN))["action"] == "created"       # the next run retries


def test_half_done_change_is_completed_without_a_second_comment():
    t = FakeTracker()
    notify.sync(t, snap(**BROKEN))
    s = snap(check=check_report(removed=["Apps.X"]))
    t.fail["update_issue"] = [err()]
    r = notify.sync(t, s)
    assert r["action"] == "failed" and len(t.comments_[1]) == 1
    assert notify.parse_state(t.issues[1]["body"]).rev == 1            # not updated yet
    r = notify.sync(t, s)
    assert r["action"] == "updated" and len(t.comments_[1]) == 1       # same comment, not a second one
    assert notify.parse_state(t.issues[1]["body"]).rev == 2
    # a comment failure leaves the body alone, so the next run comments and updates
    t.fail["add_comment"] = [err()]
    s3 = snap(check=check_report(removed=["Apps.Y"]))
    assert notify.sync(t, s3)["action"] == "failed" and notify.parse_state(t.issues[1]["body"]).rev == 2
    assert notify.sync(t, s3)["action"] == "updated" and len(t.comments_[1]) == 2


def test_half_done_resolve_is_completed_without_a_second_comment():
    t = FakeTracker()
    notify.sync(t, snap(**BROKEN))
    t.fail["close_issue"] = [err()]
    assert notify.sync(t, snap())["action"] == "failed" and t.issues[1]["state"] == "open"
    assert notify.sync(t, snap())["action"] == "resolved" and t.issues[1]["state"] == "closed"
    assert len(t.comments_[1]) == 1


def test_duplicate_close_failure_is_reported_not_fatal():
    t = FakeTracker()
    s = snap(**BROKEN)
    t.add("a", notify.header(s.fingerprint, 1, s.keys))
    t.add("b", notify.header(s.fingerprint, 1, s.keys))
    t.fail["close_issue"] = [err()]
    r = notify.sync(t, s)
    assert r["action"] == "unchanged" and r["duplicates_closed"] == [] and "duplicate #2" in r["errors"][0]


def test_comment_listing_failure_is_a_failed_step():
    t = FakeTracker()
    notify.sync(t, snap(**BROKEN))
    t.fail["comments"] = [err()]
    r = notify.sync(t, snap())
    assert r["action"] == "failed" and t.issues[1]["state"] == "open" and t.comments_[1] == []


# ---------------------------------------------------------------------------- size
def test_huge_problem_sets_fit():
    removed = [f"Apps.Method{i:04d}WithALongName" for i in range(700)]
    statuses = {x: "missing" for x in LOOKUPS}
    s = snap(check=check_report(removed=removed), vite=l3_report(statuses=statuses))
    t = FakeTracker()
    r = notify.sync(t, s, run=RUN)
    i = t.issues[r["issue"]]
    assert len(i["body"]) <= notify.MAX_BODY and len(i["title"]) <= 256
    st = notify.parse_state(i["body"])
    assert st.fp == s.fingerprint and len(st.keys) == notify.STATE_KEYS_MAX and st.truncated
    assert "more" in i["body"]
    s2 = snap(check=check_report(removed=removed[:-1]), vite=l3_report(statuses=statuses))
    notify.sync(t, s2)
    assert "possibly more" in t.comments_[r["issue"]][0]["body"]


# ---------------------------------------------------------------------------- CLI
def write(tmp_path, name, obj):
    p = tmp_path / name
    p.write_text(json.dumps(obj))
    return str(p)


def reports(tmp_path, check=None, vite=None, webpack=None):
    return ["--check", write(tmp_path, "check.json", check or BROKEN["check"]),
            "--l3", write(tmp_path, "l3-webpack.json", webpack or l3_report("steamui-webpack", applies=False)),
            "--l3", write(tmp_path, "l3-vite.json", vite or BROKEN["vite"])]


@pytest.fixture()
def server():
    s = FakeServer()
    yield s
    s.close()


def last_json(out):
    return json.loads([ln for ln in out.splitlines() if ln.startswith("{")][-1])


def test_cli_against_the_fake_api(server, tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("GITHUB_TOKEN", "test-token")
    monkeypatch.setenv("GITHUB_RUN_ID", "77")
    monkeypatch.setenv("GITHUB_SERVER_URL", "https://github.com")
    monkeypatch.setenv("GITHUB_REPOSITORY", "owner/repo")
    monkeypatch.delenv("GITHUB_ACTIONS", raising=False)
    summary = tmp_path / "summary.md"
    args = ["notify", *reports(tmp_path), "--api-url", server.url, "--summary", str(summary),
            "--result", str(tmp_path / "res.json")]
    assert main(args) == 0
    res = last_json(capsys.readouterr().out)
    assert res["action"] == "created" and res["issue"] == 1 and res["problems"] == 2
    assert "steam-compat" in server.labels
    assert "https://github.com/owner/repo/actions/runs/77" in server.issues[1]["body"]
    assert "[#1](https://github.com/owner/repo/issues/1)" in summary.read_text()
    assert json.loads((tmp_path / "res.json").read_text())["action"] == "created"
    assert main(args) == 0 and last_json(capsys.readouterr().out)["action"] == "unchanged"
    clean = reports(tmp_path, check=check_report(), vite=l3_report())
    assert main(["notify", *clean, "--api-url", server.url]) == 0
    assert last_json(capsys.readouterr().out)["action"] == "resolved" and server.issues[1]["state"] == "closed"
    assert all(r["headers"].get("Authorization") == "Bearer test-token" for r in server.requests)


def test_cli_never_fails_the_job_unless_strict(server, tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("GITHUB_TOKEN", "test-token")
    monkeypatch.setenv("GITHUB_ACTIONS", "true")
    base = ["notify", *reports(tmp_path), "--repo", "owner/repo", "--api-url", server.url]
    server.inject.append(("GET", "/repos/owner/repo/issues", 500, {}, {"message": "boom"}))
    server.inject.append(("GET", "/repos/owner/repo/issues", 500, {}, {"message": "boom"}))
    server.inject.append(("GET", "/repos/owner/repo/issues", 500, {}, {"message": "boom"}))
    server.inject.append(("GET", "/repos/owner/repo/issues", 500, {}, {"message": "boom"}))
    monkeypatch.setattr(ghapi.time, "sleep", lambda s: None)
    assert main(base) == 0
    out = capsys.readouterr().out
    assert last_json(out)["action"] == "failed" and "::warning title=compat-ci notify::" in out
    assert not server.issues
    monkeypatch.setenv("GITHUB_TOKEN", "wrong")
    assert main(base + ["--strict"]) == 2
    # a missing report: nothing is touched, exit 0 (2 with --strict)
    monkeypatch.setenv("GITHUB_TOKEN", "test-token")
    n = len(server.requests)
    missing = ["notify", "--check", str(tmp_path / "nope.json"), "--l3", str(tmp_path / "l3-vite.json"),
               "--repo", "owner/repo", "--api-url", server.url]
    assert main(missing) == 0
    assert last_json(capsys.readouterr().out)["action"] == "skipped" and len(server.requests) == n
    assert main(missing + ["--strict"]) == 2
    monkeypatch.delenv("GITHUB_TOKEN")
    assert main(base) == 0 and "GITHUB_TOKEN is not set" in capsys.readouterr().err


def test_cli_reports_internal_errors_without_failing(tmp_path, monkeypatch, capsys):
    monkeypatch.delenv("GITHUB_TOKEN", raising=False)

    def boom(*a, **k):
        raise KeyError("bug")
    monkeypatch.setattr(notify, "sync", boom)
    assert main(["notify", *reports(tmp_path), "--dry-run"]) == 0
    assert "internal error: KeyError" in last_json(capsys.readouterr().out)["errors"][0]
    assert main(["notify", *reports(tmp_path), "--dry-run", "--strict"]) == 2
    deep = tmp_path / "deep.json"
    deep.write_text("[" * 100_000 + "]" * 100_000)
    assert main(["notify", "--check", str(deep), "--l3", str(deep), "--dry-run"]) == 0
    assert last_json(capsys.readouterr().out)["action"] == "skipped"


def test_cli_dry_run(server, tmp_path, monkeypatch, capsys):
    monkeypatch.delenv("GITHUB_TOKEN", raising=False)
    assert main(["notify", *reports(tmp_path), "--dry-run"]) == 0
    out = capsys.readouterr().out
    assert "--- would create_issue: title=Steam beta CLSTAMP 11255874" in out
    assert last_json(out)["dry_run"] is True
    # with a token it reads the real state, and still writes nothing
    monkeypatch.setenv("GITHUB_TOKEN", "test-token")
    s = snap(**BROKEN)
    server.add("old", notify.header(notify.fingerprint(["x"]), 1, ["x"]))
    assert main(["notify", *reports(tmp_path), "--dry-run", "--repo", "owner/repo", "--api-url", server.url]) == 0
    out = capsys.readouterr().out
    assert "--- would add_comment: number=1" in out and "--- would update_issue: number=1" in out
    assert all(r["method"] == "GET" for r in server.requests) and server.issues[1]["title"] == "old"
    assert s.fingerprint in out


def test_cli_dry_run_cannot_emit_workflow_commands(tmp_path, monkeypatch, capsys):
    monkeypatch.delenv("GITHUB_TOKEN", raising=False)
    ev = {"methods": {"Apps.X": {"calls": [{"args": 1, "spread": False, "count": 1, "sites": [
        {"file": "ui.js", "line": 1, "column": 1, "snippet": "::add-mask::x\n::error::pwned"}]}]}}}
    c = check_report(arity=[("Apps.X", [0], [1])], evidence=ev)
    assert main(["notify", *reports(tmp_path, check=c), "--dry-run"]) == 0
    assert not [ln for ln in capsys.readouterr().out.splitlines() if ln.startswith("::")]


# ---------------------------------------------------------------------------- l3-gate
def test_l3_gate(tmp_path, capsys):
    def gate(*reps):
        return main(["l3-gate"] + [x for i, r in enumerate(reps) for x in ("--l3", write(tmp_path, f"r{i}.json", r))])
    wp_report_only = l3_report("steamui-webpack", applies=False, statuses={"theme.qamContainer": "missing"})
    assert gate(wp_report_only, l3_report()) == 0
    assert gate(wp_report_only, l3_report(statuses={"gamePage.anchor": "missing"})) == 1
    assert gate(wp_report_only) == 1 and "no anchor pack applies" in capsys.readouterr().out
    assert gate(l3_report(), l3_report("steamui-webpack", applies=False, build=BETA2)) == 2
    assert main(["l3-gate", "--l3", str(tmp_path / "missing.json")]) == 2
