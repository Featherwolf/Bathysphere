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
from .builds import Build, FactsReader, build_at, dir_build, list_builds, newest_build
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
    rep = lint_mod.lint_paths(a.paths, c, default_layer=a.default_layer, max_layer=a.max_layer,
                              include_tests=a.include_tests)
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


# ---------------------------------------------------------------------------- parser
def parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="python3 -m bathys_compat",
                                description="Bathysphere L2 contract CI (SPEC §7): build, replay, check, emit, lint.")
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
    return p


def main(argv: list[str] | None = None) -> int:
    a = parser().parse_args(argv)
    try:
        return a.func(a)
    except (UsageError, GitError, DflError, contract_mod.ContractError, FileNotFoundError, ValueError) as e:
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
