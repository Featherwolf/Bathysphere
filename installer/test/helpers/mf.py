#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
#
# mf.py: install-manifest helpers for installer/test (never used on a device).
#
#   mf.py check FILE               exit 0 if FILE is a manifest in a known form; print the
#                                  number of entries; exit 3 if two entries record one path
#   mf.py paths FILE               print every recorded path, one per line (repr)
#   mf.py has FILE PATH            exit 0 if an entry records PATH
#   mf.py hostd-add FILE PATH      append {"path": PATH} like hostd does (form kept)
#   mf.py add-raw FILE JSON        append the entry JSON (a JSON object) as written
#   mf.py convert FILE FORM        rewrite FILE in FORM: array-compact, array-pretty,
#                                  object, object-first, lines, lines-crlf, shuffled, single
#   mf.py set FILE TEXT            replace FILE's content with TEXT (for corrupt manifests)
#   mf.py outside FILE DIR...      exit 1 (and print them) if entries record paths outside DIRs

import json
import os
import random
import sys


def parse(text):
    t = text.strip()
    if not t:
        return "array", [], []
    try:
        v = json.loads(t)
        if isinstance(v, list):
            return "array", v, list(v)
        if isinstance(v, dict):
            if "entries" in v:
                return "object", v, list(v["entries"])
            return "lines", None, [v]
        raise ValueError("not an array or object")
    except ValueError:
        out = []
        for line in [x[:-1] if x.endswith("\r") else x for x in t.split("\n")]:
            if line.strip():
                v = json.loads(line)
                if not isinstance(v, dict):
                    raise ValueError("line is not an object")
                out.append(v)
        return "lines", None, out


def read(path):
    with open(path, encoding="utf-8") as f:
        return parse(f.read())


def write(path, text):
    tmp = path + ".mf-tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.chmod(tmp, 0o600)
    os.rename(tmp, path)


def entry_path(e):
    for k in ("path", "file", "dir"):
        if isinstance(e, dict) and isinstance(e.get(k), str):
            return e[k]
    return None


def dump(form, doc, entries):
    if form == "array":
        return json.dumps(entries, indent=2, sort_keys=True, ensure_ascii=False) + "\n"
    if form == "object":
        doc["entries"] = entries
        return json.dumps(doc, indent=2, sort_keys=True, ensure_ascii=False) + "\n"
    return "".join(json.dumps(e, separators=(",", ":"), sort_keys=True, ensure_ascii=False) + "\n" for e in entries)


def main(a):
    cmd, path = a[0], a[1]
    if cmd == "check":
        form, doc, entries = read(path)
        seen = set()
        for e in entries:
            p = entry_path(e)
            if p is not None:
                if p in seen:
                    print("duplicate: %r" % p)
                    return 3
                seen.add(p)
        print(len(entries))
        return 0
    if cmd == "paths":
        for e in read(path)[2]:
            p = entry_path(e)
            if p is not None:
                print(repr(p))
        return 0
    if cmd == "has":
        return 0 if any(entry_path(e) == a[2] for e in read(path)[2]) else 1
    if cmd in ("hostd-add", "add-raw"):
        e = {"path": a[2]} if cmd == "hostd-add" else json.loads(a[2])
        form, doc, entries = read(path) if os.path.exists(path) else ("array", [], [])
        if e not in entries:
            entries.append(e)
        write(path, dump(form, doc, entries))
        return 0
    if cmd == "outside":
        dirs = [d.rstrip("/") + "/" for d in a[2:]]
        bad = [p for p in (entry_path(e) for e in read(path)[2]) if p is not None and not any(p.startswith(d) for d in dirs)]
        for p in bad:
            print(repr(p))
        return 1 if bad else 0
    if cmd == "set":
        write(path, a[2])
        return 0
    if cmd == "convert":
        form, doc, entries = read(path)
        how = a[2]
        if how == "array-compact":
            text = json.dumps(entries, separators=(",", ":"), ensure_ascii=False)
        elif how == "array-pretty":
            text = json.dumps(entries, indent=4, ensure_ascii=True) + "\n\n"
        elif how == "object":
            text = json.dumps({"version": 1, "entries": entries, "note": "made by \"mf.py\""}, indent=2, ensure_ascii=False) + "\n"
        elif how == "object-first":
            text = json.dumps({"entries": entries, "z": [1, {"a": None}]}, ensure_ascii=True)
        elif how == "lines":
            text = "".join(json.dumps(e, ensure_ascii=False) + "\n" for e in entries)
        elif how == "lines-crlf":
            text = "\r\n".join(json.dumps(e, ensure_ascii=True) for e in entries) + "\r\n\r\n"
        elif how == "shuffled":
            rnd = random.Random(7)
            out = []
            for e in entries:
                items = list(e.items()) + [("zz-extra", {"k": [1, 2.5, True, None]})]
                rnd.shuffle(items)
                out.append(dict(items))
            rnd.shuffle(out)
            text = json.dumps(out, ensure_ascii=False, indent=1)
        elif how == "single":
            if len(entries) != 1:
                return 2
            text = json.dumps(entries[0], indent=2) + "\n"
        else:
            return 2
        write(path, text)
        return 0
    return 2


sys.exit(main(sys.argv[1:]))
