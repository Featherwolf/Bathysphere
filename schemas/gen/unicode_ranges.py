# SPDX-License-Identifier: MIT
"""The "no control characters" code point set of SPEC Conventions: General_Category Cc, Cf, Zl, Zp, Co, Cs, Cn.

Shared by gen_schemas.py (a regex character class) and gen_unicode_rs.py (the Rust table in bathys-proto), so both
come from the same Unicode tables (Python's unicodedata).
"""
import unicodedata

CATEGORIES = ("Cc", "Cf", "Zl", "Zp", "Co", "Cs", "Cn")
UNICODE_VERSION = unicodedata.unidata_version


def control_ranges(categories=CATEGORIES):
    """Inclusive (lo, hi) code point ranges whose General_Category is one of `categories`."""
    out = []
    start = None
    for cp in range(0x110000):
        hit = unicodedata.category(chr(cp)) in categories
        if hit and start is None:
            start = cp
        elif not hit and start is not None:
            out.append((start, cp - 1))
            start = None
    if start is not None:
        out.append((start, 0x10FFFF))
    return out


def without_surrogates(ranges):
    """The ranges with U+D800..U+DFFF cut out (JSON strings and Rust strings cannot hold them)."""
    out = []
    for lo, hi in ranges:
        if hi < 0xD800 or lo > 0xDFFF:
            out.append((lo, hi))
            continue
        if lo < 0xD800:
            out.append((lo, 0xD7FF))
        if hi > 0xDFFF:
            out.append((0xE000, hi))
    return out


def regex_class(negate=True):
    """A regex character class of the set, written with literal characters (valid in ECMA-262 with the u flag and in
    Rust regex). Surrogates are left out: a JSON document cannot carry them."""
    parts = []
    for lo, hi in without_surrogates(control_ranges()):
        parts.append(chr(lo) if lo == hi else f"{chr(lo)}-{chr(hi)}")
    return "[" + ("^" if negate else "") + "".join(parts) + "]"
