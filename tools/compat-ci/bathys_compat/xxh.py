# SPDX-License-Identifier: GPL-2.0-or-later
"""xxHash64 (seed 0) and Steam's Vite CSS-module class names.

Since the 2026-11-19 beta (Vite), Steam's CSS-module class names are
`base64url(xxh64("<style path>\\0<class name>"))` (the 64-bit digest big-endian), cut to 11
characters, with `_` replaced by `-`, then `_` in front when it starts with a digit, and `-`
appended. The style path is the `.module.scss` file relative to the client's project folder
(`../shared/...` for shared code). Checked against build 11272995 (2026-11-25):
`../shared/js/ui/gamepadui/scrollfade.module.scss` + `ScrollFade` -> `bYH0yS6vdQ8-`, and every
class of `src/js/steampal/home/quickaccess/quickaccessmenu.module.scss` that @decky/ui 5.0.2's
table lists (37 names, three of which need the `_` -> `-` step, e.g. `QuickAccessMenu` ->
`QC-urYkMmYw-`).
"""
from __future__ import annotations

import base64
import struct

_M = (1 << 64) - 1
_P1 = 11400714785074694791
_P2 = 14029467366897019727
_P3 = 1609587929392839161
_P4 = 9650029242287828579
_P5 = 2870177450012600261


def _rotl(x: int, r: int) -> int:
    return ((x << r) | (x >> (64 - r))) & _M


def _round(acc: int, lane: int) -> int:
    acc = (acc + lane * _P2) & _M
    return (_rotl(acc, 31) * _P1) & _M


def _merge(acc: int, val: int) -> int:
    acc ^= _round(0, val)
    return (acc * _P1 + _P4) & _M


def xxh64(data: bytes, seed: int = 0) -> int:
    n = len(data)
    p = 0
    if n >= 32:
        v1 = (seed + _P1 + _P2) & _M
        v2 = (seed + _P2) & _M
        v3 = seed & _M
        v4 = (seed - _P1) & _M
        while p + 32 <= n:
            a, b, c, d = struct.unpack_from("<4Q", data, p)
            v1, v2, v3, v4 = _round(v1, a), _round(v2, b), _round(v3, c), _round(v4, d)
            p += 32
        h = (_rotl(v1, 1) + _rotl(v2, 7) + _rotl(v3, 12) + _rotl(v4, 18)) & _M
        for v in (v1, v2, v3, v4):
            h = _merge(h, v)
    else:
        h = (seed + _P5) & _M
    h = (h + n) & _M
    while p + 8 <= n:
        h ^= _round(0, struct.unpack_from("<Q", data, p)[0])
        h = (_rotl(h, 27) * _P1 + _P4) & _M
        p += 8
    if p + 4 <= n:
        h ^= (struct.unpack_from("<I", data, p)[0] * _P1) & _M
        h = (_rotl(h, 23) * _P2 + _P3) & _M
        p += 4
    while p < n:
        h ^= (data[p] * _P5) & _M
        h = (_rotl(h, 11) * _P1) & _M
        p += 1
    h ^= h >> 33
    h = (h * _P2) & _M
    h ^= h >> 29
    h = (h * _P3) & _M
    h ^= h >> 32
    return h


def css_module_class(style_path: str, name: str) -> str:
    """The class name Steam's Vite build gives `name` from the CSS module at `style_path`."""
    digest = struct.pack(">Q", xxh64((style_path + "\0" + name).encode("utf-8")))
    s = base64.urlsafe_b64encode(digest).decode("ascii")[:11].replace("_", "-")
    return ("_" + s if s[0].isdigit() else s) + "-"
