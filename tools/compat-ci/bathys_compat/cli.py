# SPDX-License-Identifier: GPL-2.0-or-later
"""Command line: python3 -m bathys_compat <command> ...

Exit codes: 0 ok, 1 the check/lint found breaking changes or violations, 2 the check could
not run (bad input, missing files, git errors). Failing to run is never a pass.
"""
from __future__ import annotations

import argparse
import json
import os
import sys

from . import __version__
from . import check as check_mod
from . import contract as contract_mod
from . import emit_ts, lint as lint_mod, replay as replay_mod
from . import anchors as anchors_mod, ghapi, l2evidence, l3check, l3replay, notify
from .builds import (Build, FactsReader, build_at, dir_build, iter_dir_files, iter_git_files, list_builds,
                     newest_build)
from .dfl import DflError, DflSource, class_filters, typed_methods
from .gitio import GitError, GitRepo


class UsageError(Exception):
    pass


def _err(msg: str) -> None:
    print(f"bathys_compat: {msg}", file=sys.stderr)


def _write(path: str | None, text: str) -> None:
    if path is None:
        return
    if path == "-":
        sys.stdout.write(text)
        return
    d = os.path.dirname(os.path.abspath(path))
    os.makedirs(d, exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)


def _progress(msg: str) -> None:
    print(msg, file=sys.stderr, flush=True)


# ---------------------------------------------------------------------------- build-contract
def _contract_for(build: Build, reader: FactsReader, dfl: DflSource) -> dict:
    facts = reader.facts(build)
    return contract_mod.build_contract(build, facts, typed_methods(dfl), dfl.meta())


def cmd_build_contract(a) -> int:
    dfl = DflSource(a.dfl, a.dfl_rev)
    if a.steamui:
        build = dir_build(a.steamui)
        reader = FactsReader()
    else:
        repo = GitRepo(a.steamtracking, allow_fetch=not a.offline)
        build = build_at(repo, a.rev) if a.rev else newest_build(repo)
        reader = FactsReader(repo, a.cache)
    c = _contract_for(build, reader, dfl)
    contract_mod.save(c, a.out) if a.out != "-" else sys.stdout.write(contract_mod.dumps(c))
    sb = c["steam_build"]
    no_arity = sum(1 for v in c["methods"].values() if not v["arity"])
    _progress(f"contract: CLSTAMP {sb['clstamp']} ({(sb['commit'] or build.id)[:8]}, {sb['bundler']}): "
              f"{len(c['methods'])} SteamClient methods ({no_arity} without an observed arity) of "
              f"{c['typings']['typed_methods']} typed by @decky/ui {c['typings']['version']}, "
              f"{len(c['stores'])}/{len(contract_mod.CORE_STORES)} core stores, {len(c['vgp_events'])} vgp events, "
              f"{len(c['gamepad_button'])} GamepadButton values" + (f" -> {a.out}" if a.out != "-" else ""))
    return 0


# ---------------------------------------------------------------------------- replay
def _read_samples(path: str) -> list[str]:
    out = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if line:
                out.append(line.split()[0])
    if not out:
        raise UsageError(f"{path}: no commits listed")
    return out


def _available(repo: GitRepo, builds: list[Build], l3: bool) -> list[Build]:
    """Builds whose scanned blobs are all local (for --offline replays of partial clones)."""
    from .builds import STEAMUI, _wanted
    keep, skipped = [], []
    prefix = STEAMUI + "/"
    for b in builds:
        tree = repo.tree_oid(b.commit, STEAMUI)
        want = {e.oid for e in repo.ls_tree(b.commit, STEAMUI) if e.type == "blob" and _wanted(e.path[len(prefix):], l3)}
        (skipped if repo.missing_in_tree(tree) & want else keep).append(b)
    if skipped:
        _progress(f"skipping {len(skipped)} build(s) whose blobs are not local: " + ", ".join(b.id for b in skipped))
    return keep


def cmd_replay(a) -> int:
    if a.steamui:
        builds = [dir_build(p) for p in a.steamui]
        repo = None
        reader = FactsReader()
    else:
        repo = GitRepo(a.steamtracking, allow_fetch=not a.offline)
        allb = list_builds(repo, a.rev)
        if not allb:
            raise UsageError(f"{a.steamtracking}: no Steam build commits found")
        if a.samples:
            wanted = _read_samples(a.samples)
            builds = []
            for w in wanted:
                match = [b for b in allb if b.commit.startswith(w)]
                if len(match) != 1:
                    raise UsageError(f"{a.samples}: {w} matches {len(match)} build commits")
                builds.append(match[0])
            builds.sort(key=lambda b: replay_mod.parse_date(b.date))
        else:
            win = replay_mod.window(allb, days=None if a.since else a.days, since=a.since, until=a.until)
            if len(win) < 2:
                raise UsageError(f"only {len(win)} build(s) in the window; need at least 2")
            if a.skip_unavailable:
                win = _available(repo, win, l3=not a.no_l3)
            builds = win if a.all else replay_mod.sample(win, a.builds, repo)
        reader = FactsReader(repo, a.cache)
    if len(builds) < 2:
        raise UsageError("need at least 2 builds to replay")
    if a.dfl:
        dfl = DflSource(a.dfl, a.dfl_rev)
        contract = _contract_for(builds[-1], reader, dfl)
        _progress(f"contract built at the newest replayed build: {len(contract['methods'])} methods")
    else:
        contract = contract_mod.load(a.contract)
    if a.no_l3:
        l3set = None
    elif a.l3_dfl:
        src = DflSource(a.l3_dfl, a.l3_dfl_rev)
        meta = src.meta()
        l3set = {"source": f"@decky/ui {meta['version']} findClassModule filters", "lookups": class_filters(src)}
    else:
        l3set = replay_mod.load_l3_set(a.l3_set)
    rep = replay_mod.run(builds, reader, contract, l3set, progress=None if a.quiet else _progress)
    rep["selection"] = {"mode": "samples" if a.samples else ("all" if a.all else f"builds={a.builds}"),
                        "skip_unavailable": bool(getattr(a, "skip_unavailable", False)),
                        "window": None if a.samples or a.steamui else {"days": a.days, "since": a.since,
                                                                         "until": a.until}}
    _write(a.json, json.dumps(rep, indent=1) + "\n")
    md = replay_mod.to_markdown(rep)
    _write(a.markdown, md)
    t = rep["totals"]["all"]
    l3 = rep["totals"]["by_kind"]
    vite = [k for k in l3 if k.startswith("webpack>") and not k.endswith("webpack")]
    l3_vite = sum(l3[k]["l3_lost"] for k in vite)
    l3_vite_of = sum(l3[k]["l3_resolved_before_max"] for k in vite)
    _progress(f"replay: {len(builds)} builds, {t['transitions']} transitions: {t['names_lost']} contract names lost, "
              f"{t['stores_lost'] + t['vgp_lost'] + t['gamepad_breaks']} store/vgp/GamepadButton breaks, "
              f"{t['arity_flags']} arity flags in {t['transitions_with_arity_flags']} transitions"
              + (f", L3 lookups broken at the bundler switch: {l3_vite}/{l3_vite_of}" if vite and l3set else ""))
    if not a.markdown and not a.json:
        sys.stdout.write(md)
    return 0


# ---------------------------------------------------------------------------- check
def cmd_check(a) -> int:
    old = contract_mod.load(a.old)
    new = contract_mod.load(a.new)
    r = check_mod.compare(old, new)
    if (a.steamtracking or a.steamui) and l2evidence.wanted(r):
        # where Valve's UI now does it: call sites, moved or similar names (for the report and the issue)
        try:
            if a.steamui:
                build = dir_build(a.steamui)
                files = iter_dir_files(build, l3=False)
            else:
                repo = GitRepo(a.steamtracking, allow_fetch=not a.offline)
                rev = a.rev or (new.get("steam_build") or {}).get("commit")
                build = build_at(repo, rev) if rev else newest_build(repo)
                files = iter_git_files(repo, build, l3=False)
            r["evidence"] = l2evidence.collect(files, r, new)
            r["evidence_build"] = build.meta()
            nb = new.get("steam_build") or {}
            if nb.get("commit") and build.commit and nb["commit"] != build.commit:
                r["evidence_error"] = f"evidence read from {build.id}, but the new contract is for {nb['commit'][:8]}"
        except (GitError, OSError) as e:
            r["evidence_error"] = str(e)
            _err(f"check: no call-site evidence: {e}")
    sys.stdout.write(check_mod.to_text(r))
    _write(a.json, check_mod.to_json(r))
    _write(a.markdown, check_mod.to_markdown(r))
    return 0 if r["ok"] else 1


# ---------------------------------------------------------------------------- emit-ts
def cmd_emit_ts(a) -> int:
    c = contract_mod.load(a.contract)
    text = emit_ts.render(c)
    if a.check:
        try:
            with open(a.out, encoding="utf-8") as f:
                cur = f.read()
        except OSError as e:
            _err(f"{a.out}: {e.strerror}")
            return 1
        if cur != text:
            _err(f"{a.out} is out of date with {a.contract}; regenerate it with emit-ts")
            return 1
        print(f"{a.out} is up to date with {a.contract}")
        return 0
    _write(a.out, text)
    if a.out != "-":
        _progress(f"wrote {a.out} ({len(c['methods'])} methods)")
    return 0


# ---------------------------------------------------------------------------- lint
def cmd_lint(a) -> int:
    c = contract_mod.load(a.contract)
    lists = None
    if (a.host_internal is None) != (a.plugin_callable is None):
        _err("--host-internal and --plugin-callable go together")
        return 2
    if a.host_internal is not None:
        try:
            lists = lint_mod.Lists.load(a.host_internal, a.plugin_callable)
        except lint_mod.ListError as e:
            _err(str(e))
            return 2
    rep = lint_mod.lint_paths(a.paths, c, default_layer=a.default_layer, max_layer=a.max_layer,
                              include_tests=a.include_tests, lists=lists)
    if a.format == "json":
        sys.stdout.write(lint_mod.to_json(rep))
    else:
        sys.stdout.write(lint_mod.to_text(rep, verbose=a.verbose))
    _write(a.json_out, lint_mod.to_json(rep))
    if rep["files"] == 0:
        _err("no source files found")
        return 2
    return 1 if rep["summary"]["errors"] else 0


# ---------------------------------------------------------------------------- fetch-builds / l3-set
def cmd_fetch_builds(a) -> int:
    from . import fetch
    res = fetch.run(a.dest, url=a.url, days=a.days, since=a.since, prefetch=a.prefetch, dfl_dest=a.dfl_dest,
                    sources_path=a.sources, log=_progress)
    print(json.dumps(res, indent=1))
    return 0


def cmd_l3_set(a) -> int:
    src = DflSource(a.dfl, a.dfl_rev)
    meta = src.meta()
    lookups = [{"id": x["id"], "all_of": x["all_of"], "none_of": x["none_of"],
                "origin": f"@decky/ui {meta['version']} {x['source']}"} for x in class_filters(src)]
    if not lookups:
        raise UsageError("no findClassModule filters found")
    if not a.no_enhancedgv:
        lookups.append({"id": "EnhancedGV basicAppDetailsSectionStylerClasses.AppDetailsContainer",
                        "all_of": ["AppDetailsContainer"], "none_of": [], "origin": "EnhancedGV game-page panel"})
    data = {
        "schema": "bathysphere.l3-comparison/1",
        "source": f"@decky/ui {meta['version']} ({(meta['commit'] or '')[:7]}) findClassModule filters"
                  + ("" if a.no_enhancedgv else " + EnhancedGV AppDetailsContainer"),
        "note": "Class-map lookups of the kind L3 code depends on (class key names only). Used by `replay` to "
                "show how L3-style seams fare next to the L2 contract; not part of the L2 contract.",
        "lookups": lookups,
    }
    _write(a.out, json.dumps(data, indent=1) + "\n")
    _progress(f"{len(lookups)} lookups -> {a.out}")
    return 0


# ---------------------------------------------------------------------------- l3-check / l3-replay
def _load_packs(paths: list[str]) -> list[tuple[str, dict]]:
    out = []
    for p in paths:
        out.append((p, anchors_mod.load(p)))
    ids = [p["id"] for _, p in out]
    if len(set(ids)) != len(ids):
        raise UsageError("two --pack files have the same pack id")
    return out


def _style_paths(a, repo, build) -> list[str]:
    """Known `.module.scss` paths, for proposing Vite CSS-module class names as candidates."""
    text = None
    if a.style_paths:
        with open(a.style_paths, encoding="utf-8", errors="replace") as f:
            text = f.read()
    elif repo is not None:
        for rev in ([build.commit] if build is not None and build.commit else []) + ["HEAD"]:
            try:
                data = repo.show_file(rev, l3replay.CHUNK_NAMES)
            except GitError:
                data = None
            if data:
                text = data.decode("utf-8", "replace")
                break
    return l3replay.parse_style_paths(text) if text else []


def _baselines(a, repo, packs, want, styles, build):
    """The last good build per pack, for candidates: --baseline/--baseline-steamui, else the
    newest build in the pack's `verified` list when the clone has it."""
    notes, out, indexes = [], {}, {}
    for _, p in packs:
        src = None
        if a.baseline_steamui:
            src = ("dir", a.baseline_steamui)
        elif a.baseline:
            src = ("rev", a.baseline)
        elif repo is not None and p.get("verified"):
            src = ("rev", p["verified"][-1]["commit"])
        if src is None or (src[0] == "rev" and repo is None):
            continue
        if src[0] == "rev" and build.commit and repo.rev_parse(src[1]) == build.commit:
            continue                       # checking the baseline itself
        try:
            if src not in indexes:
                if src[0] == "dir":
                    bb = dir_build(src[1])
                    fl = iter_dir_files(bb, l3=True)
                else:
                    bb = build_at(repo, src[1])
                    fl = iter_git_files(repo, bb, l3=True)
                indexes[src] = l3check.BuildIndex(bb, fl, want, style_paths=styles)
            out[p["id"]] = l3check.baseline_for(indexes[src], p)
        except (GitError, OSError) as e:
            notes.append(f"{p['id']}: baseline {src[1]} not readable ({e}); candidates use this build only")
    return out, notes


def cmd_l3_check(a) -> int:
    packs = _load_packs(a.pack)
    want = l3check.Want.for_packs([p for _, p in packs])
    if a.steamui:
        build = dir_build(a.steamui)
        repo = None
        files = iter_dir_files(build, l3=True)
    else:
        repo = GitRepo(a.steamtracking, allow_fetch=not a.offline)
        build = build_at(repo, a.rev) if a.rev else newest_build(repo)
        files = iter_git_files(repo, build, l3=True)
    styles = _style_paths(a, repo, build)        # each pack adds its own style files (l3check.Resolver)
    index = l3check.BuildIndex(build, files, want, style_paths=styles)
    if not index.js:
        raise UsageError(f"build {build.id}: no UI JavaScript files found")
    rep = l3check.run(index, packs)
    broken = {p["id"] for p in rep["packs"] if not p["ok"]}
    if broken:
        # only now read the last good build(s), for candidates
        baselines, notes = _baselines(a, repo, [x for x in packs if x[1]["id"] in broken], want, styles, build)
        if baselines or notes:
            rep = l3check.run(index, packs, baselines, notes)
    sys.stdout.write(l3check.to_text(rep))
    _write(a.json, l3check.to_json(rep))
    _write(a.markdown, l3check.to_markdown(rep))
    return 0 if rep["ok"] else 1


def cmd_l3_replay(a) -> int:
    packs = _load_packs(a.pack)
    repo = GitRepo(a.steamtracking, allow_fetch=not a.offline)
    allb = list_builds(repo, a.rev)
    if not allb:
        raise UsageError(f"{a.steamtracking}: no Steam build commits found")
    if a.samples:
        wanted = _read_samples(a.samples)
        builds = []
        for w in wanted:
            match = [b for b in allb if b.commit.startswith(w)]
            if len(match) != 1:
                raise UsageError(f"{a.samples}: {w} matches {len(match)} build commits")
            builds.append(match[0])
        builds.sort(key=lambda b: replay_mod.parse_date(b.date))
    else:
        win = replay_mod.window(allb, days=None if a.since else a.days, since=a.since, until=a.until)
        if not win:
            raise UsageError("no builds in the window")
        builds = win if a.all else replay_mod.sample(win, a.builds, repo) if len(win) > a.builds else win
    # --style-paths: one list for every build; else what tools/chunk_names.ts listed at each build
    styles = _style_paths(a, repo, None) if a.style_paths else (lambda b: l3replay.style_paths_at(repo, b.commit))
    rep = l3replay.run(repo, builds, packs, style_paths=styles, allow_partial=a.allow_partial,
                       cache_dir=a.cache, progress=None if a.quiet else _progress, jobs=max(1, a.jobs))
    _write(a.json, json.dumps(rep, indent=1, ensure_ascii=False) + "\n")
    md = l3replay.to_markdown(rep)
    _write(a.markdown, md)
    if not a.markdown and not a.json:
        sys.stdout.write(md)
    t = rep["totals"]
    _progress(f"l3-replay: {t['builds_checked']} builds checked ({t['builds_skipped']} skipped); "
              + "; ".join(f"{p['id']}: {p['breaks']} lookup break(s), {p['successors_found']} with the successor among "
                          f"the candidates" for p in rep["packs"]))
    return 0


def cmd_l3_gate(a) -> int:
    """The L3 gate over per-pack l3-check reports of one build: 0 when the pack that applies
    resolves every lookup, 1 when it is broken or no pack applies, 2 when a report is unusable."""
    reps = [notify.read_json(p, "l3-check report") for p in a.l3]
    try:
        snap = notify.snapshot({"schema": notify.CHECK_SCHEMA, "ok": True, "breaking": {
            k: [] for k in ("methods_removed", "arity_changed", "stores_removed", "vgp_events_removed",
                            "gamepad_button_removed", "gamepad_button_renumbered")}}, reps,
            ["(none)"] + [f"l3-check report {p}" for p in a.l3])
    except notify.InputError as e:
        raise UsageError(str(e)) from None
    b = snap.l3_build
    print(f"L3 gate: {l3check._build_line(b)}")
    for p in snap.applicable:
        print(f"  {p['id']} v{p.get('version')}: applies, {'OK' if p['ok'] else 'BROKEN'} "
              f"({sum(1 for r in p['lookups'] if r['status'] == 'resolved')}/{len(p['lookups'])} resolve)")
    for p in snap.report_only:
        print(f"  {p['id']} v{p.get('version')}: does not apply (report only), "
              f"{sum(1 for r in p['lookups'] if r['status'] == 'resolved')}/{len(p['lookups'])} would resolve")
    if not snap.applicable:
        print("FAIL: no anchor pack applies to this build")
        return 1
    if snap.problems:
        print(f"FAIL: {len(snap.problems)} lookup(s) of the applicable pack do not resolve")
        return 1
    print("PASS")
    return 0


def _actions_warning(msg: str) -> None:
    """A warning annotation on the run page when running in GitHub Actions."""
    if os.environ.get("GITHUB_ACTIONS") == "true":
        esc = msg.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print(f"::warning title=compat-ci notify::{esc}")


def _print_safe(text: str) -> None:
    """Print report-derived text; a line starting with '::' would be a workflow command."""
    sys.stdout.write("".join((" " + ln if ln.startswith("::") else ln) for ln in text.splitlines(True)))


def cmd_notify(a) -> int:
    """One steam-compat issue for this run's reports. Never fails the job unless --strict:
    a notifier problem is reported (stderr, job summary, a warning annotation) and exits 0."""
    res: dict = {"action": None, "issue": None, "problems": None, "fingerprint": None, "errors": [],
                 "dry_run": bool(a.dry_run)}

    def finish(code_on_error: int) -> int:
        out = json.dumps(res)
        print(out)
        if a.result:
            _write(a.result, out + "\n")
        if a.summary:
            try:
                with open(a.summary, "a", encoding="utf-8") as f:
                    f.write(notify.summary_markdown(res, repo, os.environ.get("GITHUB_SERVER_URL") or "https://github.com"))
            except OSError as e:
                _err(f"notify: cannot write the summary: {e.strerror}")
        if res["errors"]:
            for e in res["errors"]:
                _err(f"notify: {e}")
                _actions_warning(e)
            return code_on_error if a.strict else 0
        return 0

    repo = a.repo or os.environ.get("GITHUB_REPOSITORY")
    try:
        snap = notify.load(a.check, a.l3)
    except (notify.InputError, RecursionError) as e:
        res.update(action="skipped", errors=[f"{e or 'report nested too deeply'}; the issue was not changed"])
        return finish(2)
    res.update(problems=len(snap.keys), fingerprint=snap.fingerprint)
    run = notify.run_url(a.run_url)
    impact = notify.impact_sources(a.repo_root)
    token = os.environ.get("GITHUB_TOKEN")
    try:
        client = None
        if token and repo:
            client = ghapi.GitHubClient(a.api_url or os.environ.get("GITHUB_API_URL") or "https://api.github.com",
                                        repo, token, max_wait=a.max_wait)
        elif not a.dry_run:
            res.update(action="failed", errors=["GITHUB_TOKEN is not set" if not token else
                                                "no repository: pass --repo owner/name or set GITHUB_REPOSITORY"])
            return finish(2)
    except ghapi.ApiError as e:
        res.update(action="failed", errors=[str(e)])
        return finish(2)
    tracker = ghapi.DryRunTracker(client) if a.dry_run else client
    try:
        out = notify.sync(tracker, snap, label=a.label, bot=a.bot_login or None, run=run, impact=impact)
    except Exception as e:  # a bug or an input we did not foresee: report it, never fail the job for it
        import traceback
        traceback.print_exc()
        res.update(action="failed", errors=[f"internal error: {type(e).__name__}: {e}"])
        return finish(2)
    res.update({k: v for k, v in out.items() if k != "dry_run"})
    if a.dry_run:
        if client is None:
            _err("notify: dry run without GITHUB_TOKEN/--repo: assuming the repository has no open issue")
        for op, args in tracker.planned:
            print(f"--- would {op}: " + ", ".join(f"{k}={v}" for k, v in args.items() if k not in ("body",)))
            if args.get("body"):
                _print_safe(args["body"] if args["body"].endswith("\n") else args["body"] + "\n")
        if not tracker.planned:
            print("--- nothing to do")
    return finish(2)


# ---------------------------------------------------------------------------- parser
def parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="python3 -m bathys_compat",
                                description="Bathysphere compat CI (SPEC §7): L2 contract build, replay, check, emit, lint; "
                                            "L3 anchor-pack check and replay.")
    p.add_argument("--version", action="version", version=f"bathys_compat {__version__}")
    sub = p.add_subparsers(dest="cmd", required=True)

    def source(sp, many=False):
        g = sp.add_mutually_exclusive_group(required=True)
        g.add_argument("--steamtracking", metavar="CLONE", help="SteamTracking git clone (partial clones are fine)")
        if many:
            g.add_argument("--steamui", metavar="DIR", nargs="+", help="steamui directories, oldest first")
        else:
            g.add_argument("--steamui", metavar="DIR", help="a steamui directory (e.g. an installed client's)")
        sp.add_argument("--offline", action="store_true", help="never fetch missing blobs; fail instead")
        sp.add_argument("--cache", metavar="DIR", help="cache per-build facts here")

    b = sub.add_parser("build-contract", help="build contract.json for one Steam build")
    source(b)
    b.add_argument("--rev", help="commit to read (default: the newest build commit)")
    b.add_argument("--dfl", required=True, metavar="CLONE", help="decky-frontend-lib checkout (@decky/ui typings)")
    b.add_argument("--dfl-rev", metavar="REV", help="read the typings at this git revision instead of the work tree")
    b.add_argument("--out", "-o", default="contract.json", help="output path, '-' for stdout (default: contract.json)")
    b.set_defaults(func=cmd_build_contract)

    r = sub.add_parser("replay", help="replay the contract CI over past builds")
    source(r, many=True)
    sel = r.add_mutually_exclusive_group()
    sel.add_argument("--builds", type=int, default=23, metavar="N",
                     help="sample N builds evenly over the window (default 23), keeping both sides of bundle restructures")
    sel.add_argument("--all", action="store_true", help="every build in the window")
    sel.add_argument("--samples", metavar="FILE", help="replay exactly these build commits (one per line)")
    r.add_argument("--days", type=float, default=365, help="window length before the newest build (default 365)")
    r.add_argument("--since", help="window start (ISO date); overrides --days")
    r.add_argument("--until", help="window end (ISO date; default: the newest build)")
    r.add_argument("--rev", default="HEAD", help="history to replay (default HEAD)")
    r.add_argument("--skip-unavailable", action="store_true",
                   help="leave out builds whose blobs are not in the clone (use with --offline); reported")
    cg = r.add_mutually_exclusive_group()
    cg.add_argument("--contract", default=contract_mod.DEFAULT_CONTRACT,
                    help="contract whose names are replayed (default: the committed contract.json)")
    cg.add_argument("--dfl", metavar="CLONE", help="instead, build the contract at the newest replayed build")
    r.add_argument("--dfl-rev", metavar="REV")
    lg = r.add_mutually_exclusive_group()
    lg.add_argument("--l3-set", default=replay_mod.DEFAULT_L3_SET, help="L3 comparison set (JSON)")
    lg.add_argument("--l3-dfl", metavar="CLONE", help="take the L3 set from this decky-frontend-lib checkout")
    lg.add_argument("--no-l3", action="store_true", help="skip the L3 comparison (faster: no CSS parsing)")
    r.add_argument("--l3-dfl-rev", metavar="REV")
    r.add_argument("--json", metavar="FILE", help="write the full report as JSON")
    r.add_argument("--markdown", metavar="FILE", help="write the markdown summary")
    r.add_argument("--quiet", "-q", action="store_true")
    r.set_defaults(func=cmd_replay)

    c = sub.add_parser("check", help="CI gate: compare two contracts (exit 1 on breaking changes)")
    c.add_argument("--old", required=True, help="the committed contract.json")
    c.add_argument("--new", required=True, help="the contract built from the newest Steam build")
    c.add_argument("--json", metavar="FILE")
    c.add_argument("--markdown", metavar="FILE")
    ce = c.add_mutually_exclusive_group()
    ce.add_argument("--steamtracking", metavar="CLONE",
                    help="also read the new build here for evidence: Valve's call sites of each changed method, "
                         "where a removed name went (default build: the new contract's commit)")
    ce.add_argument("--steamui", metavar="DIR", help="the same, from a steamui directory")
    c.add_argument("--rev", help="with --steamtracking: the commit to read (default: the new contract's commit)")
    c.add_argument("--offline", action="store_true", help="with --steamtracking: never fetch missing blobs")
    c.set_defaults(func=cmd_check)

    e = sub.add_parser("emit-ts", help="write the contract as a TypeScript module for the shim")
    e.add_argument("contract", nargs="?", default=contract_mod.DEFAULT_CONTRACT)
    e.add_argument("--out", "-o", default="-", help="output path (default stdout)")
    e.add_argument("--check", action="store_true", help="exit 1 if --out differs from what would be written")
    e.set_defaults(func=cmd_emit_ts)

    li = sub.add_parser("lint", help="lint shim source against the L2 contract (exit 1 on violations)")
    li.add_argument("paths", nargs="+", metavar="PATH")
    li.add_argument("--contract", default=contract_mod.DEFAULT_CONTRACT)
    li.add_argument("--format", choices=("text", "json"), default="text")
    li.add_argument("--json-out", metavar="FILE", help="also write the JSON report here")
    li.add_argument("--default-layer", choices=lint_mod.LAYERS, default="L2",
                    help="layer of files without a // @layer marker (default L2)")
    li.add_argument("--max-layer", choices=("L2", "L3"), default="L3",
                    help="L2: a // @layer L3 file is itself an error (use for packages/shim)")
    li.add_argument("--include-tests", action="store_true", help="also lint test files (*.test.*, tests/)")
    li.add_argument("--host-internal", metavar="FILE",
                    help="the shim's host-internal list (packages/shim/src/host-internal.json); with "
                         "--plugin-callable, every contract key and core store an L2 file uses must be on one of them")
    li.add_argument("--plugin-callable", metavar="FILE",
                    help="the plugin-callable list (crates/bathys-steam/plugin-callable.json)")
    li.add_argument("--verbose", "-v", action="store_true", help="list allowed touchpoints too")
    li.set_defaults(func=cmd_lint)

    f = sub.add_parser("fetch-builds", help="clone/update SteamTracking (partial, shallow) and prefetch build blobs")
    f.add_argument("--dest", required=True, help="where the SteamTracking clone lives")
    f.add_argument("--url", help="SteamTracking URL (default from sources.json)")
    f.add_argument("--days", type=float, help="history to keep, in days (default 45)")
    f.add_argument("--since", help="history start (ISO date); overrides --days")
    f.add_argument("--prefetch", choices=("latest", "all", "none"), default="latest",
                   help="which builds' blobs to fetch now (default: the newest build)")
    f.add_argument("--dfl-dest", help="also check out decky-frontend-lib at the pinned revision here")
    f.add_argument("--sources", help="sources file with the repository URLs and pinned revisions "
                                     "(default: tools/compat-ci/sources.json)")
    f.set_defaults(func=cmd_fetch_builds)

    l3 = sub.add_parser("l3-set", help="(maintenance) regenerate the L3 comparison set from decky-frontend-lib")
    l3.add_argument("--dfl", required=True)
    l3.add_argument("--dfl-rev")
    l3.add_argument("--no-enhancedgv", action="store_true", help="leave out the EnhancedGV AppDetailsContainer lookup")
    l3.add_argument("--out", "-o", default=replay_mod.DEFAULT_L3_SET)
    l3.set_defaults(func=cmd_l3_set)

    lc = sub.add_parser("l3-check", help="resolve L3 anchor packs against one Steam build (exit 1 if broken)")
    source(lc)
    lc.add_argument("--rev", help="commit to read (default: the newest build commit)")
    lc.add_argument("--pack", action="append", required=True, metavar="FILE",
                    help="anchor pack (packages/shim-l3/anchors/*.json); repeat for several")
    lc.add_argument("--style-paths", metavar="FILE", help="known .module.scss paths for candidates (default: "
                                                          "the clone's tools/chunk_names.ts)")
    bl = lc.add_mutually_exclusive_group()
    bl.add_argument("--baseline", metavar="REV", help="the last good build, for candidates (default: the newest "
                                                      "build in each pack's `verified` list, if the clone has it)")
    bl.add_argument("--baseline-steamui", metavar="DIR", help="the last good build as a steamui directory")
    lc.add_argument("--json", metavar="FILE")
    lc.add_argument("--markdown", metavar="FILE")
    lc.set_defaults(func=cmd_l3_check)

    lr = sub.add_parser("l3-replay", help="resolve anchor packs over many past builds: when each lookup broke")
    lr.add_argument("--steamtracking", required=True, metavar="CLONE")
    lr.add_argument("--offline", action="store_true", help="never fetch missing blobs")
    lr.add_argument("--cache", metavar="DIR", help="cache per-build results here")
    lr.add_argument("--pack", action="append", required=True, metavar="FILE")
    sel2 = lr.add_mutually_exclusive_group()
    sel2.add_argument("--builds", type=int, default=23, metavar="N", help="sample N builds (default 23)")
    sel2.add_argument("--all", action="store_true", help="every build in the window")
    sel2.add_argument("--samples", metavar="FILE", help="exactly these build commits")
    lr.add_argument("--days", type=float, default=365)
    lr.add_argument("--since")
    lr.add_argument("--until")
    lr.add_argument("--rev", default="HEAD")
    lr.add_argument("--allow-partial", action="store_true",
                    help="check builds whose blobs are only partly local; lookups that do not resolve there are "
                         "reported as unknown, not missing")
    lr.add_argument("--style-paths", metavar="FILE")
    lr.add_argument("--jobs", "-j", type=int, default=1, help="check builds in N processes (default 1)")
    lr.add_argument("--json", metavar="FILE")
    lr.add_argument("--markdown", metavar="FILE")
    lr.add_argument("--quiet", "-q", action="store_true")
    lr.set_defaults(func=cmd_l3_replay)

    lg3 = sub.add_parser("l3-gate", help="the L3 gate over per-pack l3-check reports (exit 1 if the applicable "
                                         "pack is broken or none applies)")
    lg3.add_argument("--l3", action="append", required=True, metavar="FILE", help="l3-check --json report; repeat")
    lg3.set_defaults(func=cmd_l3_gate)

    no = sub.add_parser("notify", help="open, update or close the one steam-compat GitHub issue for this run's reports")
    no.add_argument("--check", required=True, metavar="FILE", help="check --json report (L2)")
    no.add_argument("--l3", action="append", required=True, metavar="FILE",
                    help="l3-check --json report, one per anchor pack; repeat")
    no.add_argument("--repo", help="owner/name (default: $GITHUB_REPOSITORY)")
    no.add_argument("--api-url", help="GitHub API base URL (default: $GITHUB_API_URL or https://api.github.com)")
    no.add_argument("--label", default=notify.LABEL, help=f"issue label (default {notify.LABEL})")
    no.add_argument("--bot-login", default=notify.BOT_LOGIN,
                    help=f"only issues and comments by this account are the notifier's (default {notify.BOT_LOGIN}, "
                         "the workflow token's identity; '' accepts any author)")
    no.add_argument("--run-url", help="the workflow run (default: from GITHUB_SERVER_URL, GITHUB_REPOSITORY, GITHUB_RUN_ID)")
    no.add_argument("--repo-root", default=os.path.dirname(os.path.dirname(os.path.dirname(contract_mod.DEFAULT_CONTRACT))),
                    help="checkout to read the shim's host-internal list and the plugin-callable allowlist from")
    no.add_argument("--max-wait", type=float, default=90.0, help="longest rate-limit wait before giving up (seconds)")
    no.add_argument("--summary", metavar="FILE", help="append a markdown summary here (e.g. $GITHUB_STEP_SUMMARY)")
    no.add_argument("--result", metavar="FILE", help="also write the JSON result here")
    no.add_argument("--dry-run", action="store_true",
                    help="change nothing: print what would be done (reads the open issues if GITHUB_TOKEN is set)")
    no.add_argument("--strict", action="store_true", help="exit 2 when the notifier fails (default: report and exit 0)")
    no.set_defaults(func=cmd_notify)
    return p


def main(argv: list[str] | None = None) -> int:
    a = parser().parse_args(argv)
    try:
        return a.func(a)
    except (UsageError, GitError, DflError, contract_mod.ContractError, FileNotFoundError, ValueError,
            anchors_mod.PackError, l3check.LimitError, notify.InputError) as e:
        _err(str(e))
        return 2
    except OSError as e:
        _err(f"{getattr(e, 'filename', '') or ''}: {e.strerror or e}")
        return 2
    except RecursionError:
        _err("input nested too deeply to scan")
        return 2
    except Exception:  # a bug or an input we did not foresee: cannot run, which is never a pass
        import traceback
        traceback.print_exc()
        _err("internal error (see the traceback above)")
        return 2
    finally:
        sys.stdout.flush()
