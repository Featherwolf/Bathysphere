# SPDX-License-Identifier: MIT
"""The bridge's control-character table (SPEC Conventions, §5.5) is bathys-proto's, as gen_unicode_rs.py writes it."""
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "..")
sys.path[:0] = [os.path.join(ROOT, "schemas", "gen"), os.path.join(ROOT, "packages", "decky", "python")]
import bathys_unicode  # noqa: E402
import gen_unicode_rs  # noqa: E402


def test_the_table_is_bathys_protos_and_current():
    with open(os.path.join(ROOT, "crates", "bathys-proto", "src", "unicode_tables.rs"), encoding="utf-8") as f:
        rs = f.read()
    version = re.search(r'UNICODE_VERSION: &str = "(.+)"', rs)[1]
    rows = rs[rs.index("CONTROL_RANGES"):rs.index("];")]
    ranges = [(int(lo, 16), int(hi, 16)) for lo, hi in re.findall(r"\(0x(\w+), 0x(\w+)\)", rows)]
    assert len(ranges) == int(re.search(r"CONTROL_RANGES: \[\(u32, u32\); (\d+)\]", rs)[1])
    with open(bathys_unicode.__file__, encoding="utf-8") as f:
        assert f.read() == gen_unicode_rs.python_table(ranges, version), "stale: run python3 schemas/gen/gen_unicode_rs.py"
