#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
#
# snap.py ROOT... : print a sorted listing of every path below each ROOT (not following
# symbolic links): type, mode, size, SHA-256 of regular files and the target of links. Folder
# times are left out. Names are printed with Python's repr, so any byte shows.

import hashlib
import os
import stat
import sys


def entry(root, path):
    st = os.lstat(path)
    rel = os.path.relpath(path, root)
    mode = stat.S_IMODE(st.st_mode)
    if stat.S_ISLNK(st.st_mode):
        return "%r l %o -> %r" % (rel, mode, os.readlink(path))
    if stat.S_ISDIR(st.st_mode):
        return "%r d %o" % (rel, mode)
    if stat.S_ISREG(st.st_mode):
        try:
            with open(path, "rb") as f:
                digest = hashlib.sha256(f.read()).hexdigest()
        except PermissionError:
            digest = "unreadable"
        return "%r f %o %d %s" % (rel, mode, st.st_size, digest)
    return "%r ? %o" % (rel, mode)


def main(roots):
    for root in roots:
        lines = []
        root_b = os.fsencode(root)
        if not os.path.lexists(root_b):
            print("%r missing" % root)
            continue
        lines.append(entry(root_b, root_b))
        for dirpath, dirnames, filenames in os.walk(root_b, followlinks=False):
            for n in dirnames + filenames:
                lines.append(entry(root_b, os.path.join(dirpath, n)))
        print("== %r" % root)
        for line in sorted(lines):
            print(line)


main(sys.argv[1:])
