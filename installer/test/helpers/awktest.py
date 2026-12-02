#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
#
# awktest.py AWK...: test installer/lib/manifest.awk under one awk (for example: mawk, gawk,
# "busybox awk"), with Python's json module as the reference. For every accepted manifest the
# awk output is evaluated by dash and by bash, and the decoded paths are compared byte for byte.
# Prints one line per failure and exits 1 if there was any.

import json
import os
import random
import shlex
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROG = open(os.path.join(HERE, "..", "..", "lib", "manifest.awk"), encoding="utf-8").read()
AWK = shlex.split(sys.argv[1])
FAILS = []
COUNT = [0]


def run_awk(mode, data, env=None):
    e = {"LC_ALL": "C", "PATH": os.environ["PATH"], "HOME": "/home/u"}
    if env:
        e.update(env)
    p = subprocess.run(AWK + ["-v", "mode=" + mode, PROG], input=data, capture_output=True, env=e)
    return p.returncode, p.stdout, p.stderr


def fail(name, msg):
    FAILS.append("%s: %s" % (name, msg))


EVAL = r'''eval "$(cat)"; i=1; while [ "$i" -le "$M_N" ]; do eval "k=\$M_K$i"; printf '%s\n' "$k" >&2; case $k in path|file|dir) eval "printf '%s\0' \"\$M_P$i\"";; shortcut) eval "printf 's:%s\0' \"\$M_S$i\"";; *) printf 'u\0';; esac; i=$((i+1)); done; printf 'form=%s\0' "$M_FORM"'''


def expected(form, entries):
    out = b""
    for e in entries:
        keys = [k for k in ("path", "file", "dir") if k in e]
        if keys:
            out += e[keys[0]].encode("utf-8", "surrogatepass") + b"\0"
        elif "shortcut" in e:
            out += b"s:%d\0" % e["shortcut"]
        else:
            out += b"u\0"
    return out + b"form=" + form.encode() + b"\0"


def accept(name, data, form, entries):
    COUNT[0] += 1
    rc, out, err = run_awk("manifest", data)
    if rc != 0:
        fail(name, "refused: %r" % err[:200])
        return
    want = expected(form, entries)
    for sh in ("dash", "bash"):
        p = subprocess.run([sh, "-c", EVAL], input=out, capture_output=True, env={"LC_ALL": "C", "PATH": os.environ["PATH"]})
        if p.returncode != 0 or p.stdout != want:
            fail(name, "%s decoded %r, expected %r" % (sh, p.stdout[:300], want[:300]))


def refuse(name, data):
    COUNT[0] += 1
    rc, out, err = run_awk("manifest", data)
    if rc == 0:
        fail(name, "accepted, but must be refused: %r" % out[:200])
    elif out:
        fail(name, "printed something on refusal: %r" % out[:100])


WEIRD = [
    "/home/u/plain",
    "/home/u/with space/and  two",
    '/home/u/quote"inside',
    "/home/u/single'quote'",
    "/home/u/back\\slash\\",
    "/home/u/new\nline\n",
    "/home/u/tab\there\r",
    "/home/u/-leading-dash",
    "/home/u/-",
    "/home/u/glob*?[a-z]{x,y}",
    "/home/u/$(touch /tmp/pwned)`id`$HOME;|&<>",
    "/home/u/café/ümläut/日本",
    "/home/u/emoji\U0001F600/\U00010348",
    "/home/u/ctrl\x01\x1f\x7f",
    "/home/u/c1\u0085\u009b",
    "/home/u/bom﻿/  ",
    "/home/u/slash\\/escaped/",
    "/home/u/%s%d%n",
    "/home/u/'\\''",
]


def cases():
    entries = [{"path": p} for p in WEIRD] + [{"shortcut": 2147483649}, {"file": "/home/u/f"}, {"dir": "/home/u/d"}]
    accept("pretty-array", json.dumps(entries, indent=2, sort_keys=True, ensure_ascii=False).encode() + b"\n", "array", entries)
    accept("ascii-array", json.dumps(entries, ensure_ascii=True).encode(), "array", entries)
    accept("compact-array", json.dumps(entries, separators=(",", ":"), ensure_ascii=False).encode(), "array", entries)
    obj = {"version": 1, "z": {"nested": [1, 2, {"a": None}]}, "entries": entries, "a": "x"}
    accept("object", json.dumps(obj, indent=3, ensure_ascii=False).encode(), "object", entries)
    lines = "".join(json.dumps(e, ensure_ascii=False) + "\n" for e in entries).encode()
    accept("lines", lines, "lines", entries)
    accept("lines-crlf", b"\r\n\r\n" + lines.replace(b"\n", b"\r\n") + b"\r\n  \r\n", "lines", entries)
    accept("single-pretty-object", json.dumps({"path": "/home/u/x"}, indent=2).encode(), "lines", [{"path": "/home/u/x"}])
    accept("empty", b"", "array", [])
    accept("whitespace", b" \n\t\r\n", "array", [])
    accept("empty-array", b"[]", "array", [])
    accept("empty-object", b'{"entries": []}', "object", [])
    accept("keys-any-order", b'[{"note":[1,{"a":"b"}],"path":"/home/u/k","x":null},{"zz":true,"shortcut":0,"aa":false}]', "array",
           [{"path": "/home/u/k"}, {"shortcut": 0}])
    accept("unknown-entry", b'[{"artwork": 5}, {}]', "array", [{"artwork": 5}, {}])
    accept("shortcut-max", b'[{"shortcut": 4294967295}]', "array", [{"shortcut": 4294967295}])
    accept("escapes", b'[{"path":"/h\\u0041\\u00e9\\uD83D\\uDE00\\/\\b\\f\\n\\r\\t\\"\\\\"}]', "array",
           [{"path": "/hAé\U0001F600/\b\f\n\r\t\"\\"}])
    accept("numbers-elsewhere", b'{"v": -1.5e+10, "w": [0, 0.0, 1E3], "entries": [{"path": "/home/u/n", "n": -0}]}', "object",
           [{"path": "/home/u/n"}])
    # Refused.
    refuse("truncated", b'[{"path": "/home/u/a"}')
    refuse("garbage", b"not json")
    refuse("top-string", b'"x"')
    refuse("top-number", b"42")
    refuse("top-null", b"null")
    refuse("lone-high", b'[{"path": "/home/u/\\ud800"}]')
    refuse("lone-low", b'[{"path": "/home/u/\\udc00"}]')
    refuse("high-then-other", b'[{"path": "/home/u/\\ud800\\u0041"}]')
    refuse("high-at-end", b'[{"path": "/home/u/\\ud83d"}]')
    refuse("nul-escape", b'[{"path": "/home/u/\\u0000x"}]')
    refuse("raw-control", b'[{"path": "/home/u/a\x01b"}]')
    refuse("raw-newline", b'[{"path": "/home/u/a\nb"}]')
    refuse("raw-tab", b'[{"path": "/home/u/a\tb"}]')
    refuse("bad-escape", b'[{"path": "/home/u/\\x41"}]')
    refuse("short-u", b'[{"path": "/home/u/\\u12"}]')
    refuse("invalid-utf8", b'[{"path": "/home/u/\xff"}]')
    refuse("overlong", b'[{"path": "/home/u/\xc0\xaf"}]')
    refuse("encoded-surrogate", b'[{"path": "/home/u/\xed\xa0\x80"}]')
    refuse("truncated-utf8", b'[{"path": "/home/u/\xe2\x82"}]')
    refuse("above-max", b'[{"path": "/home/u/\xf4\x90\x80\x80"}]')
    refuse("utf8-outside-string", b'[\xc3\xa9]')
    refuse("bom", b'\xef\xbb\xbf[]')
    refuse("duplicate-key", b'[{"path": "/home/u/a", "path": "/home/u/b"}]')
    refuse("duplicate-other-key", b'[{"path": "/home/u/a", "x": 1, "x": 2}]')
    refuse("duplicate-shortcut-key", b'[{"shortcut": 1, "shortcut": 2}]')
    refuse("duplicate-key-unknown", b'[{"a": 1, "a": 1}]')
    refuse("removeif-not-string", b'[{"file": "/home/u/a", "removeIf": 5}]')
    refuse("sha256-not-string", b'[{"file": "/home/u/a", "removeIf": "unchanged", "sha256": 5}]')
    refuse("sha256-null", b'[{"file": "/home/u/a", "removeIf": "unchanged", "sha256": null}]')
    refuse("two-path-keys", b'[{"path": "/home/u/a", "file": "/home/u/a"}]')
    refuse("path-and-shortcut", b'[{"path": "/home/u/a", "shortcut": 1}]')
    refuse("path-not-string", b'[{"path": 5}]')
    refuse("path-null", b'[{"path": null}]')
    refuse("path-empty", b'[{"path": ""}]')
    refuse("entry-string", b'["/home/u/a"]')
    refuse("entry-array", b'[["/home/u/a"]]')
    refuse("entries-not-array", b'{"entries": {"path": "/home/u/a"}}')
    refuse("shortcut-string", b'[{"shortcut": "5"}]')
    refuse("shortcut-float", b'[{"shortcut": 5.0}]')
    refuse("shortcut-exp", b'[{"shortcut": 5e2}]')
    refuse("shortcut-negative", b'[{"shortcut": -1}]')
    refuse("shortcut-too-big", b'[{"shortcut": 4294967296}]')
    refuse("shortcut-huge", b'[{"shortcut": 99999999999999999999}]')
    refuse("leading-zero", b'[{"shortcut": 01}]')
    refuse("trailing-comma", b'[{"path": "/home/u/a"},]')
    refuse("trailing-comma-obj", b'[{"path": "/home/u/a",}]')
    refuse("single-quotes", b"[{'path': '/home/u/a'}]")
    refuse("nan", b'[{"path": "/home/u/a", "n": NaN}]')
    refuse("trailing-data", b'[{"path": "/home/u/a"}] x')
    refuse("two-arrays", b'[]\n[]')
    refuse("lines-with-array", b'{"path": "/home/u/a"}\n[1]\n')
    refuse("lines-with-garbage", b'{"path": "/home/u/a"}\n{"path": \n')
    refuse("deep", b"[" * 70 + b"]" * 70)
    refuse("deep-in-entry", b'[{"path": "/home/u/a", "x": ' + b"[" * 70 + b"]" * 70 + b"}]")
    refuse("pretty-plus-line", json.dumps({"path": "/home/u/a"}, indent=2).encode() + b"\n" + b'{"shortcut":9}\n')


def rand_string(rnd):
    pool = ["a", "b", "/", " ", '"', "\\", "'", "\n", "\t", "\x01", "\x1f", "\x7f", "é", "\u0085", " ",
            "�", "\U0001F600", "\U0010FFFF", "*", "?", "[", "$", "`", "-", "%"]
    return "/home/u/" + "".join(rnd.choice(pool) for _ in range(rnd.randint(1, 12)))


def fuzz(n):
    rnd = random.Random(1234)
    for k in range(n):
        entries = []
        for _ in range(rnd.randint(0, 6)):
            r = rnd.random()
            if r < 0.6:
                e = {rnd.choice(["path", "file", "dir"]): rand_string(rnd)}
            elif r < 0.8:
                e = {"shortcut": rnd.randint(0, 4294967295)}
            else:
                e = {"other": rand_string(rnd)}
            if rnd.random() < 0.3:
                e["x" + str(rnd.randint(0, 9))] = [rnd.random(), None, {"q": rand_string(rnd)}]
            entries.append(e)
        form = rnd.choice(["array", "object", "lines"])
        ascii_only = rnd.random() < 0.5
        indent = rnd.choice([None, 1, 2, 4])
        if form == "array":
            text = json.dumps(entries, ensure_ascii=ascii_only, indent=indent)
        elif form == "object":
            text = json.dumps({"entries": entries, "meta": rand_string(rnd)}, ensure_ascii=ascii_only, indent=indent)
        else:
            if not entries:
                continue
            text = "\n".join(json.dumps(e, ensure_ascii=ascii_only) for e in entries)
            if len(entries) == 1:
                pass
        accept("fuzz-%d" % k, text.encode("utf-8", "surrogatepass"), form, entries)


def writer():
    tab = "\t"
    base = [{"path": "/home/u/a b"}, {"shortcut": 7}, {"file": "/home/u/q\"\\"}, {"path": "/home/u/nl\n"}, {"other": 1}]
    for form in ("array", "object", "lines", "new"):
        if form == "array":
            text = json.dumps(base, indent=2, sort_keys=True)
        elif form == "object":
            text = json.dumps({"version": 1, "entries": base, "zzz": [1]}, indent=2, sort_keys=True)
        elif form == "lines":
            text = "".join(json.dumps(e) + "\n" for e in base)
        else:
            text = ""
        add = "dir%s/home/u/new dir\nfile%s/home/u/a b\nfile%s/home/u/newé 'x'\nfile%s/home/u/newé 'x'\nvdf%s/home/u/s/shortcuts.vdf\n" % (
            tab, tab, tab, tab, tab)
        rc, out, err = run_awk("write", text.encode(), {"BATHYS_M_ADD": add, "BATHYS_M_DEL": "/home/u/q\"\\\n/home/u/none\n"})
        COUNT[0] += 1
        if rc != 0:
            fail("write-" + form, "failed: %r" % err)
            continue
        try:
            t = out.decode()
            if form == "lines":
                got = [json.loads(line) for line in t.splitlines() if line.strip()]
            else:
                v = json.loads(t)
                got = v if isinstance(v, list) else v["entries"]
                if form == "object" and (v.get("version") != 1 or v.get("zzz") != [1]):
                    fail("write-object", "other keys lost: %r" % t)
                if form in ("array", "new") and not isinstance(v, list):
                    fail("write-" + form, "form changed: %r" % t)
        except ValueError as e:
            fail("write-" + form, "output is not JSON: %s %r" % (e, out))
            continue
        want = [] if form == "new" else [e for e in base if e.get("file") != "/home/u/q\"\\"]
        vdf = {"file": "/home/u/s/shortcuts.vdf", "removeIf": "empty-steam-shortcuts"}
        if form == "new":
            want = [{"dir": "/home/u/new dir"}, {"file": "/home/u/a b"}, {"file": "/home/u/newé 'x'"}, vdf]
        else:
            want = want + [{"dir": "/home/u/new dir"}, {"file": "/home/u/newé 'x'"}, vdf]
        if got != want:
            fail("write-" + form, "entries %r, expected %r" % (got, want))
        if form == "new" and out.decode() != json.dumps(want, indent=2, sort_keys=True, ensure_ascii=False) + "\n":
            fail("write-new", "not serde-style pretty JSON: %r" % out)
        # Written output must read back exactly, the rule included.
        rc2, out2, err2 = run_awk("manifest", out)
        if rc2 != 0:
            fail("write-" + form, "output not readable by the reader: %r" % err2)
        else:
            p = subprocess.run(["dash", "-c", r'eval "$(cat)"; i=1; while [ "$i" -le "$M_N" ]; do eval "printf \"%s|\" \"\$M_X$i\""; i=$((i+1)); done'],
                               input=out2, capture_output=True)
            xs = [x for x in p.stdout.decode().split("|")[:-1]]
            want_x = ["empty-steam-shortcuts" if e.get("removeIf") else "" for e in got]
            if xs != want_x:
                fail("write-" + form, "removeIf read back as %r, expected %r" % (xs, want_x))
    # The "unchanged" rule reads back with its checksum (M_H), in every form.
    sha = "ab" * 32
    for text in (
        '[{"file": "/home/u/b", "removeIf": "unchanged", "sha256": "%s"}, {"dir": "/home/u"}]' % sha,
        '{"entries": [{"sha256": "%s", "removeIf": "unchanged", "file": "/home/u/b"}, {"dir": "/home/u"}]}' % sha,
        '{"file":"/home/u/b","removeIf":"unchanged","sha256":"%s"}\n{"dir":"/home/u"}\n' % sha,
    ):
        COUNT[0] += 1
        rc, out, err = run_awk("manifest", text.encode())
        if rc != 0:
            fail("sha256-read", "refused %r: %r" % (text, err))
            continue
        p = subprocess.run(["dash", "-c", r'eval "$(cat)"; printf "%s|%s|%s|%s" "$M_X1" "$M_H1" "$M_X2" "$M_H2"'],
                           input=out, capture_output=True)
        if p.stdout.decode() != "unchanged|%s||" % sha:
            fail("sha256-read", "read back as %r from %r" % (p.stdout, text))
    # The single pretty object becomes the line form, with entries on one line each.
    text = json.dumps({"path": "/home/u/x"}, indent=2) + "\n"
    rc, out, err = run_awk("write", text.encode(), {"BATHYS_M_ADD": "file%s/home/u/y\n" % tab})
    COUNT[0] += 1
    if rc != 0 or out != b'{"path":"/home/u/x"}\n{"file":"/home/u/y"}\n':
        fail("write-single", "got %r %r" % (out, err))
    # Paths the writer must refuse.
    for bad in ("/home/u/new\x01line", "/home/u/\x7f", "relative/path", "/home/u/\xe9"):
        data = ("file%s" % tab).encode() + bad.encode("latin-1") + b"\n"
        COUNT[0] += 1
        e = {"LC_ALL": "C", "PATH": os.environ["PATH"], "BATHYS_M_ADD": os.fsdecode(data)}
        p = subprocess.run(AWK + ["-v", "mode=write", PROG], input=b"[]", capture_output=True, env=e)
        if p.returncode == 0:
            fail("write-refuse", "accepted %r" % bad)
    # A corrupt manifest is never rewritten.
    COUNT[0] += 1
    rc, out, err = run_awk("write", b'[{"path": "/home/u/a"', {"BATHYS_M_ADD": "file%s/home/u/b\n" % tab})
    if rc == 0:
        fail("write-corrupt", "rewrote a corrupt manifest")


def other_modes():
    h = "a" * 64
    good = ("%s  bin/bathys\n%s  share/bathysphere/web/my file.js\n%s  LICENSES/GPL.txt\n" % (h, h, h)).encode()
    rc, out, err = run_awk("payload", good)
    COUNT[0] += 1
    if rc != 0 or out != b"bin/bathys\nshare/bathysphere/web/my file.js\nLICENSES/GPL.txt\n":
        fail("payload-good", "%r %r" % (out, err))
    for name, bad in [("short-hash", "abc  bin/x\n"), ("upper", h.upper() + "  bin/x\n"), ("one-space", h + " bin/x\n"),
                      ("binary-mode", h + " *bin/x\n"), ("absolute", h + "  /bin/x\n"), ("dotdot", h + "  bin/../x\n"),
                      ("dot", h + "  ./bin/x\n"), ("empty-seg", h + "  bin//x\n"), ("dup", h + "  bin/x\n" + h + "  bin/x\n"),
                      ("escaped", "\\" + h + "  bin/x\\ny\n"), ("empty", ""), ("blank-line", h + "  bin/x\n\n" + h + "  bin/y\n"),
                      ("control", h + "  bin/x\x01\n")]:
        COUNT[0] += 1
        rc, out, err = run_awk("payload", bad.encode())
        if rc == 0:
            fail("payload-" + name, "accepted")
    COUNT[0] += 1
    rc, out, err = run_awk("ledger", b'{"version": 1, "entries": [{"a": 1}, {"b": 2}]}')
    if out.strip() != b"2":
        fail("ledger", repr(out))
    rc, out, err = run_awk("ledger", b'{"version": 1, "entries": []}')
    if out.strip() != b"0":
        fail("ledger-empty", repr(out))
    rc, out, err = run_awk("ledger", b'{"version": 1, "entries": [')
    if out.strip() != b"error":
        fail("ledger-corrupt", repr(out))
    COUNT[0] += 1
    rc, out, err = run_awk("flagrecord", json.dumps({"created": ["/home/u/.local/share/Steam/.cef-enable-remote-debugging", 5]}).encode())
    p = subprocess.run(["dash", "-c", 'eval "$(cat)"; printf "%s|%s|%s" "$F_N" "$F_P1" "$F_D1"'], input=out, capture_output=True)
    if p.stdout != b"1|/home/u/.local/share/Steam/.cef-enable-remote-debugging|~/.local/share/Steam/.cef-enable-remote-debugging":
        fail("flagrecord", repr(p.stdout))
    COUNT[0] += 1
    rc, out, err = run_awk("utf8", b"", {"BATHYS_M_CHECK": "/home/u\n/home/u/café"})
    if rc != 0:
        fail("utf8-good", repr(err))
    for bad in ("/home/u/a\x01", "/home/u/\x7f"):
        rc, out, err = run_awk("utf8", b"", {"BATHYS_M_CHECK": bad})
        if rc == 0:
            fail("utf8-bad", repr(bad))
    lines = ("fail\tprefix\t~/x \"q\" \\\tthe program folder is still there\n"
             "kept\tdata\t~/café\tkept\n"
             "warn\tentry\t~/odd\tnot checked\n"
             "pass\tunit\t\tgone\n").encode() + b"fail\tentry\t~/bad\xff\xfe\tstill there\n"
    rc, out, err = run_awk("report", lines, {"BATHYS_VC_VERSION": "0.1.0", "BATHYS_VC_STRICT": "1", "BATHYS_VC_MANIFEST": "none"})
    COUNT[0] += 1
    try:
        v = json.loads(out.decode("utf-8"))
        if v["clean"] is not False or v["left"] != ['~/x "q" \\', "~/bad��"] or v["kept"] != ["~/café"] \
                or v["warnings"] != ["not checked"] or len(v["results"]) != 5 or v["strict"] is not True \
                or v["schema"] != "bathys-verify-clean/1":
            fail("report", repr(v))
    except (ValueError, UnicodeDecodeError) as e:
        fail("report", "not JSON: %s %r" % (e, out))
    rc, out, err = run_awk("report", b"", {"BATHYS_VC_VERSION": "0.1.0"})
    try:
        v = json.loads(out)
        if v["clean"] is not True or v["results"] != []:
            fail("report-empty", repr(v))
    except ValueError as e:
        fail("report-empty", "not JSON: %s %r" % (e, out))


# systemd's shell_maybe_quote(value, SHELL_ESCAPE_POSIX), as `systemctl show-environment` writes
# values (src/basic/escape.c, systemd 255).
SD_NEED = b" \t\n\r\"\\`$*?['()<>|&;!"
SD_ESC = {7: b"a", 8: b"b", 12: b"f", 10: b"n", 13: b"r", 9: b"t", 11: b"v", 92: b"\\", 34: b'"', 39: b"'"}


def sd_u8(v, i):
    for n in (1, 2, 3, 4):
        try:
            v[i:i + n].decode("utf-8")
            return n
        except UnicodeDecodeError:
            pass
    return -1


def sd_quote(v):
    i = 0
    while i < len(v):
        n = sd_u8(v, i)
        if n < 0 or v[i] < 32 or v[i] == 127 or (n == 1 and v[i] in SD_NEED):
            break
        i += n
    if i == len(v):
        return v
    out = b"$'" + v[:i]
    while i < len(v):
        n, c = sd_u8(v, i), v[i]
        if n < 0 or c < 32 or c == 127:
            out += b"\\" + (SD_ESC.get(c) or b"%03o" % c)
            i += 1
        elif n == 1:
            out += (b"\\" if c in b"\\'" else b"") + bytes([c])
            i += 1
        else:
            out += v[i:i + n]
            i += n
    return out + b"'"


def sdenv():
    rnd = random.Random(99)
    pool = [b"a", b"/", b" ", b"\t", b"\n", b"\r", b'"', b"\\", b"'", b"`", b"$", b"*", b"?", b"[", b"(", b")", b"<", b">", b"|",
            b"&", b";", b"!", b"\x01", b"\x1f", b"\x7f", b"\xff", b"\xc3", b"\xc3\xa9", b"\xe6\x97\xa5", b"\xf0\x9f\x98\x80",
            b"\xed\xa0\x80", b"%", b"=", b"-"]
    keys = ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR",
            "BATHYS_PREFIX", "BATHYS_HOME"]
    fixed = [b"/home/deck", b"/home/my home", b"/h/it's", b"/h/a\\b", b"", b"/h/\xff\x01", b"/h/caf\xc3\xa9 x"]
    values = fixed + [b"/h/" + b"".join(rnd.choice(pool) for _ in range(rnd.randint(0, 10))) for _ in range(120)]
    for k in range(0, len(values), len(keys)):
        chunk = values[k:k + len(keys)]
        text = b"PATH=/usr/bin:/bin\nLANG=C.UTF-8\n" + b"".join(
            keys[j].encode() + b"=" + sd_quote(v) + b"\n" for j, v in enumerate(chunk)) + b"OTHER=$'x y'\n"
        COUNT[0] += 1
        rc, out, err = run_awk("sdenv", text)
        if rc != 0:
            fail("sdenv-%d" % k, "failed: %r" % err)
            continue
        if b"BS_SDE_PATH" in out or b"BS_SDE_OTHER" in out or b"BS_SDE_LANG" in out:
            fail("sdenv-%d" % k, "printed a variable it does not use: %r" % out)
        script = 'eval "$(cat)"; for k in %s; do eval "v=\\${BS_SDE_$k-UNSET}"; printf "%%s\\0" "$v"; done' % " ".join(keys[:len(chunk)])
        want = b"".join(v + b"\0" for v in chunk)
        for sh in ("dash", "bash"):
            p = subprocess.run([sh, "-c", script], input=out, capture_output=True, env={"LC_ALL": "C", "PATH": os.environ["PATH"]})
            if p.stdout != want:
                fail("sdenv-%d" % k, "%s decoded %r, expected %r (awk printed %r)" % (sh, p.stdout[:200], want[:200], out[:300]))
    # A $'...' value that does not decode is kept as written.
    for bad in (b"$'a'b'", b"$'a\\", b"$'a\\q'", b"$'\\400'"):
        COUNT[0] += 1
        rc, out, err = run_awk("sdenv", b"HOME=" + bad + b"\n")
        p = subprocess.run(["dash", "-c", 'eval "$(cat)"; printf "%s" "$BS_SDE_HOME"'], input=out, capture_output=True)
        if p.stdout != bad:
            fail("sdenv-bad", "%r became %r" % (bad, p.stdout))


cases()
fuzz(int(os.environ.get("AWKTEST_FUZZ", "150")))
writer()
other_modes()
sdenv()
for f in FAILS:
    print("    FAIL [%s] %s" % (sys.argv[1], f))
print("    %s: %d checks, %d failed" % (sys.argv[1], COUNT[0], len(FAILS)))
sys.exit(1 if FAILS else 0)
