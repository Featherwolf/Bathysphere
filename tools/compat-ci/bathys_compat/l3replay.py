# SPDX-License-Identifier: GPL-2.0-or-later
"""Replay the L3 anchor check over many past Steam builds.

For each anchor pack and each of its lookups: in which builds it resolved, when it broke
(stopped resolving), what it was then (ambiguous, missing, blocked), and whether the
candidates proposed at the break found the successor, i.e. the binding, class or route that
another pack's lookup with the same id resolves to on that build (for the Webpack -> Vite
switch: does the webpack pack's candidate list point at what the vite pack uses?).
"""
from __future__ import annotations

import hashlib
import json
import os
import re

from . import __version__
from . import l3check
from .builds import STEAMUI, Build, _wanted
from .gitio import GitError, GitRepo

CHUNK_NAMES = "tools/chunk_names.ts"
REPLAY_SCHEMA = "bathysphere.l3-replay/1"
CACHE_VERSION = 2


def parse_style_paths(text: str) -> list[str]:
    """`.module.scss` paths named in SteamTracking's tools/chunk_names.ts (read as data:
    only quoted strings are taken), each with and without the `../` prefix of code outside
    the client's project folder."""
    out: list[str] = []
    seen = set()
    for m in re.finditer(r"[\"']([A-Za-z0-9_./~-]{1,300}\.module\.scss)[\"']", text or ""):
        p = m.group(1)
        if p.startswith("/"):
            continue
        p = p[3:] if p.startswith("../") else p[2:] if p.startswith("./") else p
        if "/../" in p or p.startswith(("/", "../")) or "/./" in p:
            continue
        for q in (p, "../" + p):
            if q not in seen:
                seen.add(q)
                out.append(q)
    return out


def style_paths_at(repo: GitRepo, commit: str) -> list[str]:
    """The style paths SteamTracking's tools/chunk_names.ts listed at `commit`: what the daily
    `l3-check` of that build would have known (it reads the file at the build's commit). Empty
    when the file did not exist yet or its blob is not local."""
    try:
        data = repo.show_file(commit, CHUNK_NAMES)
    except GitError:
        return []
    return parse_style_paths(data.decode("utf-8", "replace")) if data else []


def _entries(repo: GitRepo, b: Build):
    prefix = STEAMUI + "/"
    return [e for e in repo.ls_tree(b.commit, STEAMUI) if e.type == "blob" and _wanted(e.path[len(prefix):], True)]


def read_build(repo: GitRepo, b: Build, *, allow_partial: bool):
    """(files, missing file names) for a build. Without fetching, missing blobs either make
    the build unreadable (GitError) or, with allow_partial, are left out and listed."""
    prefix = STEAMUI + "/"
    tree = repo.tree_oid(b.commit, STEAMUI)
    if tree is None:
        raise GitError(f"{STEAMUI} missing at {b.commit}")
    b.tree = tree
    ents = _entries(repo, b)
    missing_oids = repo.missing_in_tree(tree) & {e.oid for e in ents}
    missing = []
    if missing_oids and not repo.allow_fetch:
        if not allow_partial:
            raise GitError(f"{len(missing_oids)} blob(s) of build {b.id} are not local")
        missing = sorted(e.path[len(prefix):] for e in ents if e.oid in missing_oids)
        ents = [e for e in ents if e.oid not in missing_oids]

    def files():
        for e, data in repo.iter_blobs(tree, ents):
            yield e.path[len(prefix):], data
    return files(), missing


def _summ(rep: dict) -> dict:
    """The compact per-build result kept by the replay."""
    out = {"build": rep["build"], "packs": {}}
    for p in rep["packs"]:
        look = {}
        for r in p["lookups"]:
            look[r["id"]] = {
                "status": r["status"],
                "result": l3check.identity_key(r.get("result")),
                "candidates": [{"rank": c.get("rank", i + 1), "key": l3check.identity_key(c.get("identity")),
                                "score": c.get("score"), "why": c.get("why"),
                                "where": (c.get("evidence") or [{}])[0]} for i, c in enumerate(r.get("candidates", []))],
                "matches": len(r.get("matches", [])),
            }
        out["packs"][p["id"]] = {"applies": p["applies"], "ok": p["ok"], "summary": p["summary"], "lookups": look}
    return out


def _cache_key(b: Build, packs, missing: list[str], baseline_key: str = "", style_paths=()) -> str:
    h = hashlib.sha256()
    h.update(f"{CACHE_VERSION}:{__version__}:{b.tree}:{','.join(missing)}:{baseline_key}".encode())
    h.update(("\0".join(style_paths)).encode())
    for _, p in packs:
        h.update(json.dumps(p, sort_keys=True).encode())
    return h.hexdigest()[:32]


def _check_one(repo: GitRepo, b: Build, packs, want, style_paths, allow_partial, cache_dir,
               baselines=None, baseline_key: str = ""):
    """One build's compact result (from the cache when possible), or ("skip", reason)."""
    try:
        files, missing = read_build(repo, b, allow_partial=allow_partial)
    except GitError as e:
        return "skip", str(e)
    cp = (os.path.join(cache_dir, f"l3-{_cache_key(b, packs, missing, baseline_key, style_paths)}.json")
          if cache_dir else None)
    if cp and os.path.exists(cp):
        try:
            with open(cp, encoding="utf-8") as f:
                return "row", json.load(f)
        except (OSError, ValueError):
            pass
    index = l3check.BuildIndex(b, files, want, style_paths=style_paths)
    row = _summ(l3check.run(index, packs, baselines(index) if baselines else None))
    row["missing_files"] = missing
    if cp:
        tmp = cp + f".{os.getpid()}.tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(row, f)
        os.replace(tmp, cp)
    return "row", row


def _worker(args):
    repo_path, allow_fetch, b, packs, style_paths, allow_partial, cache_dir = args
    repo = GitRepo(repo_path, allow_fetch=allow_fetch)
    try:
        want = l3check.Want.for_packs([p for _, p in packs])
        return _check_one(repo, b, packs, want, style_paths, allow_partial, cache_dir)
    finally:
        repo.close()


def run(repo: GitRepo, builds: list[Build], packs: list[tuple[str, dict]], *, style_paths,
        allow_partial: bool = False, cache_dir: str | None = None, progress=None, jobs: int = 1) -> dict:
    """Pass 1 checks every build on its own (in `jobs` processes); pass 2 re-checks, in order,
    the builds where a pack broke, with the last build where that pack resolved as the baseline
    for candidates. `style_paths` is one list for every build, or a function of the build (the
    list known at that build, so that candidates use no knowledge from later builds)."""
    paths_for = style_paths if callable(style_paths) else (lambda b, _p=list(style_paths or []): _p)
    per_build = [paths_for(b) for b in builds]
    want = l3check.Want.for_packs([p for _, p in packs])
    by_id = {p["id"]: p for _, p in packs}
    if cache_dir:
        os.makedirs(cache_dir, exist_ok=True)
    results: list = [None] * len(builds)
    args = [(repo.path, repo.allow_fetch, b, packs, sp, allow_partial, cache_dir) for b, sp in zip(builds, per_build)]
    if jobs > 1 and len(builds) > 1:
        from concurrent.futures import ProcessPoolExecutor
        with ProcessPoolExecutor(max_workers=jobs) as ex:
            for i, res in enumerate(ex.map(_worker, args)):
                results[i] = res
                if progress:
                    progress(f"[{i + 1}/{len(builds)}] {builds[i].id} {(builds[i].date or '')[:10]}")
    else:
        for i, b in enumerate(builds):
            if progress:
                progress(f"[{i + 1}/{len(builds)}] {b.id} {(b.date or '')[:10]}")
            results[i] = _check_one(repo, b, packs, want, per_build[i], allow_partial, cache_dir)
    rows, skipped = [], []
    last_ok: dict[str, Build] = {}      # per pack: the last build where it fully resolved
    bl_index: dict[str, l3check.BuildIndex] = {}   # at most one: the most recent baseline build
    for b, sp, (kind, val) in zip(builds, per_build, results):
        if kind == "skip":
            skipped.append({"id": b.id, "commit": b.commit, "date": b.date, "reason": val})
            continue
        row = val
        need = {pid: last_ok[pid] for pid in by_id if not row["packs"][pid]["ok"] and pid in last_ok}
        if need:
            if progress:
                progress(f"{b.id}: {', '.join(sorted(need))} broke; candidates against the last good build")

            def baselines(index, need=need):
                out = {}
                for pid, ob in need.items():
                    if ob.commit not in bl_index:
                        bl_index.clear()
                        ofiles, _ = read_build(repo, ob, allow_partial=False)
                        bl_index[ob.commit] = l3check.BuildIndex(ob, ofiles, want, style_paths=sp)
                    out[pid] = l3check.baseline_for(bl_index[ob.commit], by_id[pid])
                return out
            bkey = "|".join(f"{pid}={ob.tree or ob.id}" for pid, ob in sorted(need.items()))
            kind2, row2 = _check_one(repo, b, packs, want, sp, allow_partial, cache_dir, baselines, bkey)
            if kind2 == "row":
                row = row2
        rows.append(row)
        if not row.get("missing_files"):
            for pid in by_id:
                if row["packs"][pid]["ok"]:
                    last_ok[pid] = b
    return analyse(rows, skipped, packs)


def analyse(rows: list[dict], skipped: list[dict], packs: list[tuple[str, dict]]) -> dict:
    pack_out = []
    for _, pack in packs:
        pid = pack["id"]
        timeline = []
        for lk in pack["lookups"]:
            lid = lk["id"]
            seq = []
            for r in rows:
                x = r["packs"][pid]["lookups"][lid]
                st = x["status"]
                if st != "resolved" and r.get("missing_files"):
                    st = "unknown"           # some files were not readable: not proof of a break
                seq.append((r, st, x))
            events = []
            prev = None
            ever = False
            moved = 0
            for r, st, x in seq:
                if st == "unknown":
                    continue
                if prev is not None and prev[1] == "resolved" and st != "resolved":
                    events.append(_break_event(lid, pid, prev[0], r, st, x))
                elif st == "resolved" and (prev is None or prev[1] != "resolved"):
                    if ever:
                        events.append({"type": "recovered", "at": _bref(r["build"]), "result": x["result"]})
                    elif prev is not None:
                        events.append({"type": "first_resolved", "at": _bref(r["build"]), "result": x["result"]})
                elif prev is not None and st == "resolved" and prev[2]["result"] != x["result"]:
                    # the same lookup, now in another module or under another minified name: normal
                    # bundle churn, and what the markers are for
                    moved += 1
                ever = ever or st == "resolved"
                prev = (r, st, x)
            resolved_in = sum(1 for _, st, _ in seq if st == "resolved")
            timeline.append({"id": lid, "kind": lk["kind"], "eras": lk["eras"], "resolved_in": resolved_in,
                             "checked_in": sum(1 for _, st, _ in seq if st != "unknown"),
                             "first_status": seq[0][1] if seq else None, "last_status": seq[-1][1] if seq else None,
                             "moved": moved, "events": events})
        breaks = [e for t in timeline for e in t["events"] if e["type"] == "broke"]
        pack_out.append({"id": pid, "version": pack["version"], "appliesTo": pack["appliesTo"],
                         "applies_in": sum(1 for r in rows if r["packs"][pid]["applies"]),
                         "ok_in": sum(1 for r in rows if r["packs"][pid]["ok"]),
                         "ok_where_applies": sum(1 for r in rows if r["packs"][pid]["ok"] and r["packs"][pid]["applies"]),
                         "breaks": len(breaks), "successors_found": sum(1 for e in breaks if e.get("successor_rank")),
                         "successors_known": sum(1 for e in breaks if e.get("successor")),
                         "lookups": timeline})
    builds = [{**r["build"], "missing_files": len(r.get("missing_files") or []),
               "packs": {pid: {"applies": v["applies"], "ok": v["ok"], **v["summary"]}
                         for pid, v in r["packs"].items()}} for r in rows]
    return {"schema": REPLAY_SCHEMA, "generator": {"name": "bathys_compat", "version": __version__},
            "builds": builds, "skipped": skipped, "packs": pack_out,
            "totals": {"builds_checked": len(rows), "builds_skipped": len(skipped)}}


def _bref(b: dict) -> dict:
    return {"id": b["id"], "commit": b.get("commit"), "date": b.get("date"), "clstamp": b.get("clstamp"),
            "bundler": b.get("bundler")}


def _break_event(lid: str, pid: str, prev_row: dict, row: dict, st: str, x: dict) -> dict:
    ev = {"type": "broke", "last_resolved": _bref(prev_row["build"]), "at": _bref(row["build"]), "status": st,
          "was": prev_row["packs"][pid]["lookups"][lid]["result"], "matches": x["matches"],
          "candidates": x["candidates"][:5]}
    # the successor: what another pack's lookup with the same id resolves to on this build
    for opid, ov in row["packs"].items():
        if opid == pid:
            continue
        o = ov["lookups"].get(lid)
        if o and o["status"] == "resolved":
            ev["successor"] = {"pack": opid, "result": o["result"]}
            for c in x["candidates"]:
                if c["key"] == o["result"]:
                    ev["successor_rank"] = c["rank"]
                    break
            break
    return ev


# ---------------------------------------------------------------------------- markdown
_MD_ESC = re.compile(r"([\\`*_{}\[\]()<>#+!|~])")


def _md(s) -> str:
    """Text for the replay report, a maintainer document committed under replay/: markdown
    punctuation escaped, no word joiners (build ids stay greppable). The run's job summary and
    the issue escape with mdsafe instead."""
    return _MD_ESC.sub(r"\\\1", l3check.clean(str(s), 300)) if s is not None else ""


def to_markdown(rep: dict) -> str:
    rep = dict(rep)
    rep.pop("_rows", None)
    builds = rep["builds"]
    out = ["<!-- SPDX-License-Identifier: GPL-2.0-or-later -->", "# L3 anchor replay", ""]
    if builds:
        out.append(f"{len(builds)} builds from {(builds[0].get('date') or '')[:10]} (CLSTAMP {builds[0].get('clstamp')}) "
                   f"to {(builds[-1].get('date') or '')[:10]} (CLSTAMP {builds[-1].get('clstamp')}); "
                   f"{len(rep['skipped'])} skipped (blobs not local).")
    out += ["", "## Packs", "", "| pack | applies in | resolves fully in | fully where it applies | lookup breaks | "
            "successor among the candidates |", "|---|---|---|---|---|---|"]
    for p in rep["packs"]:
        out.append(f"| `{p['id']}` v{p['version']} | {p['applies_in']} | {p['ok_in']} | {p['ok_where_applies']} of "
                   f"{p['applies_in']} | {p['breaks']} | {p['successors_found']} of {p['successors_known']} breaks with "
                   f"a known successor |")
    out += ["", "## Builds", ""]
    ids = [p["id"] for p in rep["packs"]]
    out.append("| build | date | CLSTAMP | bundler | " + " | ".join(f"`{i}` resolved" for i in ids) + " |")
    out.append("|---|---|---|---|" + "---|" * len(ids))
    for b in builds:
        cells = []
        for i in ids:
            s = b["packs"][i]
            total = s["resolved"] + s["ambiguous"] + s["missing"] + s["blocked"]
            cells.append(f"{s['resolved']}/{total}" + (" (applies)" if s["applies"] else ""))
        miss = f" ({b['missing_files']} files not local)" if b.get("missing_files") else ""
        out.append(f"| {_md(b['id'])}{miss} | {(b.get('date') or '')[:10]} | {_md(b.get('clstamp'))} | "
                   f"{_md(b.get('bundler'))} | " + " | ".join(cells) + " |")
    for p in rep["packs"]:
        out += ["", f"## `{p['id']}`: lookups", "",
                "Resolved in: builds where it resolved, of the builds where it could be checked (in builds with "
                "files that are not local, a lookup that does not resolve is unknown). Moved: how often it resolved "
                "to another module or minified name than in the build before (bundle churn the markers absorb).", "",
                "| lookup | eras | resolved in | moved | events |", "|---|---|---|---|---|"]
        for t in p["lookups"]:
            evs = []
            for e in t["events"]:
                if e["type"] == "broke":
                    s = (f"broke at {_md(e['at']['id'])} ({(e['at'].get('date') or '')[:10]}, {_md(e['at'].get('bundler'))}): "
                         f"{e['status']}")
                    if e.get("successor"):
                        s += (f"; successor (from `{e['successor']['pack']}`) " +
                              (f"is candidate #{e['successor_rank']}" if e.get("successor_rank") else "not among the candidates"))
                    elif e.get("candidates"):
                        c = e["candidates"][0]
                        s += f"; top candidate {_md(c.get('key'))} (score {c.get('score')})"
                    else:
                        s += "; no candidates"
                    evs.append(s)
                elif e["type"] == "recovered":
                    evs.append(f"resolves again at {_md(e['at']['id'])} ({(e['at'].get('date') or '')[:10]})")
                elif e["type"] == "first_resolved":
                    evs.append(f"first resolves at {_md(e['at']['id'])} ({(e['at'].get('date') or '')[:10]}, "
                               f"{_md(e['at'].get('bundler'))})")
            out.append(f"| `{t['id']}` | {', '.join(t['eras'])} | {t['resolved_in']} of {t['checked_in']} | "
                       f"{t.get('moved', 0)} | {'<br>'.join(evs) if evs else 'never broke'} |")
    if rep["skipped"]:
        out += ["", "## Skipped builds", ""]
        for s in rep["skipped"]:
            out.append(f"- {_md(s['id'])} {(s.get('date') or '')[:10]}: {_md(s['reason'])}")
    return "\n".join(out).rstrip() + "\n"
