#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Summarise the syscalls bathys-sandbox makes after its seccomp allowlist is installed.

Input: `strace -f -qq -o FILE` outputs (the integration tests write one per launch when
BATHYS_SANDBOX_STRACE=<dir> is set). A thread counts as filtered after its second
seccomp(SECCOMP_SET_MODE_FILTER) call (the clone3 filter goes first, the allowlist second) and so
does every thread it clones afterwards. Prints each syscall with its call count and the files it
was seen in, plus the ioctl requests, prctl options and clone flags used, and the syscalls that are
not on the allowlist given with --allowlist (one name per line).

Usage: seccomp-measure.py [--allowlist names.txt] FILE...
"""
import collections
import re
import sys

LINE = re.compile(r"^(\d+)\s+(.*)$")
CALL = re.compile(r"^([a-z0-9_]+)\((.*)")
RESUMED = re.compile(r"^<\.\.\. ([a-z0-9_]+) resumed>(.*)")
RET = re.compile(r"\)\s+=\s+(-?\d+|\?)")


def main(argv):
    allow = None
    if len(argv) > 1 and argv[0] == "--allowlist":
        allow = set(open(argv[1]).read().split())
        argv = argv[2:]
    counts = collections.Counter()
    seen_in = collections.defaultdict(set)
    detail = collections.defaultdict(collections.Counter)
    for path in argv:
        installs = collections.Counter()
        filtered = set()
        pending = {}
        for raw in open(path, errors="replace"):
            m = LINE.match(raw.rstrip("\n"))
            if not m:
                continue
            tid, rest = int(m.group(1)), m.group(2)
            r = RESUMED.match(rest)
            if r:
                name, tail = r.group(1), r.group(2)
                args = pending.pop(tid, "") + tail
                resumed = True
            else:
                c = CALL.match(rest)
                if not c:
                    continue
                name, args = c.group(1), c.group(2)
                resumed = False
                if "<unfinished ...>" in args:
                    pending[tid] = args.replace("<unfinished ...>", "")
            if not resumed and tid in filtered:
                counts[name] += 1
                seen_in[name].add(path)
                if name == "ioctl":
                    detail["ioctl"][args.split(",")[1].strip()] += 1
                elif name == "prctl":
                    detail["prctl"][args.split(",")[0].strip()] += 1
                elif name in ("clone", "clone3"):
                    f = re.search(r"flags=([A-Z_|0-9]+)", args)
                    detail[name][f.group(1) if f else "?"] += 1
            if name == "seccomp" and "SECCOMP_SET_MODE_FILTER" in args and not resumed:
                installs[tid] += 1
                if installs[tid] >= 2:
                    filtered.add(tid)
            if name in ("clone", "clone3") and tid in filtered and ("<unfinished" not in args):
                rv = RET.search(args)
                if rv and rv.group(1) not in ("?",) and int(rv.group(1)) > 0:
                    filtered.add(int(rv.group(1)))
    for name, n in sorted(counts.items()):
        flag = "" if allow is None or name in allow else "   <-- NOT ALLOWED"
        print(f"{name:<22} {n:>8} calls in {len(seen_in[name]):>3} runs{flag}")
    for k, c in detail.items():
        print(f"\n{k}:")
        for v, n in c.most_common():
            print(f"  {v:<60} {n}")
    print(f"\n{len(argv)} trace files, {len(counts)} distinct syscalls")


if __name__ == "__main__":
    main(sys.argv[1:])
