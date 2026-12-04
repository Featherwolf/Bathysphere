#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Summarise the syscalls bathys-sandbox makes after its seccomp allowlist is installed.

Input: `strace -f -qq -o FILE` outputs (the integration tests write one per launch when
BATHYS_SANDBOX_STRACE=<dir> is set). A thread counts as filtered after its second
seccomp(SECCOMP_SET_MODE_FILTER) call (the clone3 filter goes first, the allowlist second) and so
does every thread or process it creates afterwards, until it ends (pids are reused); one created
inside a pid namespace is followed only when strace ran with --decode-pids=pidns (README). Prints
each syscall with its call count and the files it was seen in, plus the arguments the argument
rules look at (ioctl requests, prctl options, fcntl commands, clone flags, the pid of prlimit64,
getpgid, getsid and setpgid, socketpair's domain and type, sendto's address), and the syscalls
that are not on the allowlist given with --allowlist (one name per line).

Usage: seccomp-measure.py [--allowlist names.txt] FILE...
"""
import collections
import re
import sys

LINE = re.compile(r"^(\d+)\s+(.*)$")
CALL = re.compile(r"^([a-z0-9_]+)\((.*)")
RESUMED = re.compile(r"^<\.\.\. ([a-z0-9_]+) resumed>(.*)")
RET = re.compile(r"\)\s+=\s+(-?\d+|\?)(?: /\* (\d+) in strace's PID NS \*/)?")
# The arguments an argument rule looks at: [first, last) after splitting at commas and ")".
ARGS = {"ioctl": (1, 2), "prctl": (0, 1), "fcntl": (1, 2), "prlimit64": (0, 1), "getpgid": (0, 1),
        "getsid": (0, 1), "setpgid": (0, 1), "socketpair": (0, 2)}
CREATE = ("clone", "clone3", "vfork")


def calls(path):
    """(index, tid, name, args, resumed) per syscall line, and (index, tid, "+++", "", False) when a
    thread ends. A resumed call has the index of the line it started on and all its arguments."""
    pending = {}
    for i, raw in enumerate(open(path, errors="replace")):
        m = LINE.match(raw.rstrip("\n"))
        if not m:
            continue
        tid, rest = int(m.group(1)), m.group(2)
        r = RESUMED.match(rest)
        if r:
            start, head = pending.pop(tid, (i, ""))
            yield start, tid, r.group(1), head + r.group(2), True
        elif rest.startswith("+++ "):
            yield i, tid, "+++", "", False
        elif c := CALL.match(rest):
            if "<unfinished ...>" in c.group(2):
                pending[tid] = (i, c.group(2).replace("<unfinished ...>", ""))
            yield i, tid, c.group(1), c.group(2), False


def main(argv):
    allow = None
    if len(argv) > 1 and argv[0] == "--allowlist":
        allow = set(open(argv[1]).read().split())
        argv = argv[2:]
    counts = collections.Counter()
    seen_in = collections.defaultdict(set)
    detail = collections.defaultdict(collections.Counter)
    for path in argv:
        # A vfork child runs before its parent's call returns, so children are found first.
        children = {}
        for i, tid, name, args, _ in calls(path):
            rv = RET.search(args) if name in CREATE and "<unfinished" not in args else None
            if rv and rv.group(1) != "?" and int(rv.group(1)) > 0:
                children[(tid, i)] = int(rv.group(2) or rv.group(1))
        installs, filtered = collections.Counter(), set()
        for i, tid, name, args, resumed in calls(path):
            if resumed:
                continue
            if name == "+++":
                filtered.discard(tid)
                installs.pop(tid, None)
                continue
            if tid in filtered:
                counts[name] += 1
                seen_in[name].add(path)
                if name in CREATE and (tid, i) in children:
                    filtered.add(children[(tid, i)])
                if name in ("clone", "clone3"):
                    f = re.search(r"flags=([A-Z_|0-9]+)", args)
                    detail[name][f.group(1) if f else "?"] += 1
                elif name in ARGS:
                    first, last = ARGS[name]
                    detail[name][", ".join(a.strip() for a in re.split(r"[,)]", args)[first:last])] += 1
                elif name == "sendto":
                    detail[name][args.rsplit(",", 2)[-2].strip()] += 1
            if name == "seccomp" and "SECCOMP_SET_MODE_FILTER" in args:
                installs[tid] += 1
                if installs[tid] >= 2:
                    filtered.add(tid)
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
