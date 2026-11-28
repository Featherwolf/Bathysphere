# SPDX-License-Identifier: GPL-2.0-or-later
# Makes `bathys_compat` importable however pytest is invoked
# (python3 -m pytest tools/compat-ci, python3 -m pytest tools, or from this directory).
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
