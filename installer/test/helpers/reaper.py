#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
#
# reaper.py CMD...: run CMD as the first process of a new PID namespace and reap every orphan,
# so a fake service that the tests stop does not linger as a zombie. Exits with CMD's status;
# the kernel then ends every process left in the namespace.

import os
import sys

child = os.fork()
if child == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
status = 1
while True:
    try:
        pid, st = os.wait()
    except ChildProcessError:
        break
    except KeyboardInterrupt:
        continue
    if pid == child:
        status = os.waitstatus_to_exitcode(st)
        break
sys.exit(status if status >= 0 else 128 - status)
