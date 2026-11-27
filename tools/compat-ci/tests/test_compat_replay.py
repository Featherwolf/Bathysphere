# SPDX-License-Identifier: GPL-2.0-or-later
import datetime as dt
import json

import pytest

from bathys_compat import replay
from bathys_compat.builds import Build, FactsReader, dir_build
from bathys_compat.cli import main

from conftest import BUILD_ORDER, DFL, L3_SET, build_path, fixture_contract, git


def run_dirs(names=BUILD_ORDER, contract=None):
    builds = [dir_build(build_path(n)) for n in names]
    return replay.run(builds, FactsReader(), contract or fixture_contract(), replay.load_l3_set(L3_SET))


def test_year_in_six_builds():
    rep = run_dirs()
    t = {(x["from"], x["to"]): x for x in rep["transitions"]}
    pretty_to_min = t[("w1-pretty", "w2-minified")]
    assert not pretty_to_min["red"] and pretty_to_min["arity_changes"] == []   # trailing commas are not args
    assert t[("w2-minified", "w3-removed")]["names_lost"] == ["Apps.SetAppHidden"]
    assert t[("w3-removed", "w4-arity")]["arity_changes"] == [
        {"method": "Downloads.QueueAppUpdate", "from": [1], "to": [2]}]
    assert t[("w4-arity", "w5-renumbered")]["gamepad_renumbered"] == ["DIR_DOWN: 10 -> 9", "DIR_UP: 9 -> 10"]
    vite = t[("w5-renumbered", "v6-vite")]
    assert vite["kind"] == "webpack>vite"
    assert not vite["red"]                                      # the L2 contract survives the bundler switch
    # "AppDetailsRoot && !AppDetailsContainer" never resolves (its only map has both keys); NeverThere neither
    assert vite["l3_resolved_before"] == 3 and vite["l3_resolved_after"] == 0
    assert vite["l3_lost"] == ["AppDetailsContainer && !Unrelated", "TopCapsule", "TopCapsule && HeaderLoaded"]
    tot = rep["totals"]["all"]
    assert tot == {"transitions": 5, "names_lost": 1, "stores_lost": 0, "vgp_lost": 0, "gamepad_breaks": 2,
                   "arity_flags": 1, "transitions_with_arity_flags": 1, "red_transitions": 3, "l3_lost": 3,
                   "l3_resolved_before_max": 3}
    assert rep["totals"]["by_kind"]["webpack>vite"]["l3_lost"] == 3
    assert [b["l3_resolved"] for b in rep["builds"]] == [3, 3, 3, 3, 3, 0]
    assert all(b["l3_total"] == 5 for b in rep["builds"])


def test_markdown_summary():
    md = replay.to_markdown(run_dirs())
    assert md.startswith("<!-- SPDX-License-Identifier: GPL-2.0-or-later -->\n# L2 contract replay\n")
    assert "| webpack>vite | 1 | 0 | 0 | 0 in 0 transitions | 0 | 3 (at most 3 resolved before) |" in md
    assert "- contract names lost: Apps.SetAppHidden" in md
    assert "- arity `Downloads.QueueAppUpdate`: [1] → [2]" in md
    assert "- GamepadButton renumbered: DIR_DOWN: 10 -> 9, DIR_UP: 9 -> 10" in md


def test_unobservable_arity_is_reported_not_red():
    c = fixture_contract()
    rep = run_dirs(["w1-pretty", "w2-minified"], c)
    assert rep["transitions"][0]["arity_unobservable"] == []
    # w3 drops the SetAppHidden reference; QueueAppUpdate still called -> nothing unobservable
    rep = run_dirs(["w2-minified", "w3-removed"], c)
    assert rep["transitions"][0]["arity_unobservable"] == []


def _b(i, day):
    d = dt.datetime(2026, 1, 1, tzinfo=dt.timezone.utc) + dt.timedelta(days=day)
    return Build(id=f"b{i}", commit=None, date=d.isoformat(), clstamp=str(i), source="dir", path="/")


def test_sample_and_window():
    bs = [_b(i, i * 3) for i in range(30)]
    s = replay.sample(bs, 5)
    assert [b.id for b in s] == ["b0", "b7", "b14", "b22", "b29"]
    assert replay.sample(bs, 100) == bs
    with pytest.raises(ValueError):
        replay.sample(bs, 1)
    assert [b.id for b in replay.window(bs, days=9)] == ["b26", "b27", "b28", "b29"]
    assert [b.id for b in replay.window(bs, since="2026-01-04", until="2026-01-10")] == ["b1", "b2", "b3"]


def test_sample_keeps_both_sides_of_a_restructure(steamtracking, tmp_path):
    from bathys_compat.builds import list_builds
    from bathys_compat.gitio import GitRepo
    root, _ = steamtracking
    repo = GitRepo(root)
    bs = list_builds(repo)
    assert [b.id for b in replay.sample(bs, 2)] == [bs[0].id, bs[-1].id]
    # 3 builds: evenly spaced would be 0, 2(or 3), 5; the w5 -> v6 restructure forces 4 and 5 in
    picked = [bs.index(b) for b in replay.sample(bs, 3, repo)]
    assert 4 in picked and 5 in picked and len(picked) == 3


def test_cli_replay_dirs(tmp_path, fx_contract_path, capsys):
    js, md = tmp_path / "r.json", tmp_path / "r.md"
    args = ["replay", "--steamui", *[build_path(n) for n in BUILD_ORDER], "--contract", fx_contract_path,
            "--l3-set", L3_SET, "--json", str(js), "--markdown", str(md), "-q"]
    assert main(args) == 0
    err = capsys.readouterr().err
    assert "1 contract names lost" in err and "1 arity flags in 1 transitions" in err
    assert "L3 lookups broken at the bundler switch: 3/3" in err
    rep = json.loads(js.read_text())
    assert rep["schema"] == "bathysphere.compat-replay/1" and len(rep["builds"]) == 6
    assert "# L2 contract replay" in md.read_text()
    # the L3 set can come straight from a decky-frontend-lib checkout
    assert main(["replay", "--steamui", build_path("w1-pretty"), build_path("v6-vite"), "--contract",
                 fx_contract_path, "--l3-dfl", DFL, "--json", str(js), "-q"]) == 0
    rep = json.loads(js.read_text())
    assert rep["transitions"][0]["l3_lost"] == ["findClassModule((m) => m.HeaderLoaded && !m.Unrelated)",
                                                "findClassModule((m) => m.TopCapsule)"]
    assert main(["replay", "--steamui", build_path("w1-pretty"), "--contract", fx_contract_path]) == 2


def test_cli_replay_git(steamtracking, tmp_path, capsys):
    root, commits = steamtracking
    js = tmp_path / "r.json"
    base = ["replay", "--steamtracking", root, "--dfl", DFL, "--l3-set", L3_SET, "--offline", "--json", str(js), "-q"]
    assert main(base + ["--all", "--cache", str(tmp_path / "cache")]) == 0
    rep = json.loads(js.read_text())
    assert [b["clstamp"] for b in rep["builds"]] == ["1001", "1002", "1003", "1004", "1005", "1006"]
    assert rep["totals"]["all"]["names_lost"] == 0          # contract built at the newest build: SetAppHidden is not in it
    assert rep["totals"]["all"]["arity_flags"] == 1
    assert rep["contract"]["steam_build"]["clstamp"] == "1006"
    # cached facts give the same answer
    assert main(base + ["--all", "--cache", str(tmp_path / "cache")]) == 0
    assert json.loads(js.read_text())["totals"] == rep["totals"]
    # explicit samples, by short commit id
    samples = tmp_path / "samples.txt"
    samples.write_text(f"# comment\n{commits[0][:10]}  # first\n{commits[5]}\n")
    assert main(base + ["--samples", str(samples)]) == 0
    rep = json.loads(js.read_text())
    assert [b["clstamp"] for b in rep["builds"]] == ["1001", "1006"]
    assert rep["selection"]["mode"] == "samples"
    samples.write_text("deadbeef\n")
    assert main(base + ["--samples", str(samples)]) == 2
    assert main(base + ["--builds", "3"]) == 0
    assert len(json.loads(js.read_text())["builds"]) == 3
    # a window with fewer than two builds cannot be replayed
    assert main(base + ["--since", "2026-01-12"]) == 2
