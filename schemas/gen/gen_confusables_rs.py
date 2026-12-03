# SPDX-License-Identifier: MIT
"""Write crates/bathys-proto/src/confusable_tables.rs: the UTS #39 data the reserved-name and
mixed-script rules of SPEC §3.2 need (Unicode 15.1, the version of unicode_tables.rs).

Inputs (Unicode 15.1.0, not committed; pass the directory that holds them):
  https://www.unicode.org/Public/security/15.1.0/confusables.txt     sha256 8289f833e4cf78fde56b2080dc0e42934ef5182c9c3f4dd1fbdf2bced69fd5ed
  https://www.unicode.org/Public/15.1.0/ucd/Scripts.txt              sha256 0eacb65169ae6eb1d399cd70826b3da15fff19f6f586eecf819b70c83b1d9b32
  https://www.unicode.org/Public/15.1.0/ucd/ScriptExtensions.txt     sha256 fdfd54237a2c0452ba1060571fd1e58fd46aeecdfda7c5b5be1b716dad755cec
  https://www.unicode.org/Public/15.1.0/ucd/PropertyValueAliases.txt sha256 4b7411fc592c4985e5f03643aa0bddfdfd45250ff1790d358926614d20e37652

Output:
- CONFUSABLES: the confusables.txt mappings (source code point -> prototype) whose prototype can
  spell a letter of a reserved word (`bathysphere`, `valve`, `steam`) after NFKC case folding,
  directly or through another kept mapping. Mappings that cannot produce those letters cannot change
  whether a skeleton contains a reserved word, so they are left out (the full table is ~6,300 rows).
- SCRIPTS / SCRIPT_EXTENSIONS: Script and Script_Extensions as ranges over script indices (SCRIPT_NAMES,
  the four-letter codes), for the Highly Restrictive profile.

Usage: python3 -I schemas/gen/gen_confusables_rs.py UCD_DIR [OUT_FILE]
"""
import hashlib
import sys
import unicodedata
from pathlib import Path

HERE = Path(__file__).resolve().parent
USAGE = "usage: python3 -I schemas/gen/gen_confusables_rs.py UCD_DIR [OUT_FILE]"
if len(sys.argv) not in (2, 3) or sys.argv[1] in ("-h", "--help"):
    print(USAGE, file=sys.stderr)
    print("UCD_DIR: a directory with the four Unicode 15.1.0 files listed at the top of this script", file=sys.stderr)
    sys.exit(0 if sys.argv[1:] in (["-h"], ["--help"]) else 2)
UCD = Path(sys.argv[1])
if not UCD.is_dir():
    sys.exit(f"{UCD} is not a directory\n{USAGE}")
OUT = Path(sys.argv[2]) if len(sys.argv) > 2 else HERE.parent.parent / "crates/bathys-proto/src/confusable_tables.rs"
VERSION = "15.1.0"
SHA256 = {
    "confusables.txt": "8289f833e4cf78fde56b2080dc0e42934ef5182c9c3f4dd1fbdf2bced69fd5ed",
    "Scripts.txt": "0eacb65169ae6eb1d399cd70826b3da15fff19f6f586eecf819b70c83b1d9b32",
    "ScriptExtensions.txt": "fdfd54237a2c0452ba1060571fd1e58fd46aeecdfda7c5b5be1b716dad755cec",
    "PropertyValueAliases.txt": "4b7411fc592c4985e5f03643aa0bddfdfd45250ff1790d358926614d20e37652",
}
RESERVED = ["bathysphere", "valve", "steam"]
assert unicodedata.unidata_version == VERSION, unicodedata.unidata_version


def read(name):
    data = (UCD / name).read_bytes()
    got = hashlib.sha256(data).hexdigest()
    assert got == SHA256[name], f"{name}: sha256 {got}"
    return data.decode("utf-8-sig")


def rows(text):
    for line in text.splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            yield [f.strip() for f in line.split(";")]


def cp_range(field):
    if ".." in field:
        lo, hi = field.split("..")
        return int(lo, 16), int(hi, 16)
    return int(field, 16), int(field, 16)


def fold(s):
    # Python's casefold is full case folding; NFKC around it as nfkc_casefold in rules.rs.
    return unicodedata.normalize("NFKC", unicodedata.normalize("NFKC", s).casefold())


# Script names: long name (Scripts.txt) -> short code.
short = {}
for f in rows(read("PropertyValueAliases.txt")):
    if f[0] == "sc":
        short[f[2]] = f[1]
        short[f[1]] = f[1]

scripts = []  # (lo, hi, code)
for f in rows(read("Scripts.txt")):
    lo, hi = cp_range(f[0])
    scripts.append((lo, hi, short[f[1]]))
scripts.sort()

extensions = []  # (lo, hi, (codes...))
for f in rows(read("ScriptExtensions.txt")):
    lo, hi = cp_range(f[0])
    extensions.append((lo, hi, tuple(short[x] for x in f[1].split())))
extensions.sort()

names = sorted({s for _, _, s in scripts} | {s for _, _, e in extensions for s in e})
index = {n: i for i, n in enumerate(names)}

# Merge adjacent ranges of the same script.
merged = []
for lo, hi, s in scripts:
    if merged and merged[-1][2] == s and merged[-1][1] + 1 == lo:
        merged[-1] = (merged[-1][0], hi, s)
    else:
        merged.append((lo, hi, s))

# Confusables: source -> prototype.
conf = {}
for f in rows(read("confusables.txt")):
    src = int(f[0], 16)
    proto = "".join(chr(int(x, 16)) for x in f[1].split())
    conf[src] = proto

alphabet = set("".join(fold(w) for w in RESERVED))
keep = {s for s, p in conf.items() if set(fold(p)) & alphabet}
changed = True
while changed:
    changed = False
    for s, p in conf.items():
        if s not in keep and any(ord(c) in keep for c in p):
            keep.add(s)
            changed = True


def rust_str(s):
    return '"' + "".join(c if (c.isascii() and c.isprintable() and c not in '"\\') else f"\\u{{{ord(c):X}}}" for c in s) + '"'


lines = [
    "// SPDX-License-Identifier: MIT",
    "//! Generated by schemas/gen/gen_confusables_rs.py from Unicode 15.1.0 confusables.txt, Scripts.txt,",
    "//! ScriptExtensions.txt and PropertyValueAliases.txt; do not edit.",
    "",
    "/// Unicode version of the data (a test checks it equals unicode_tables.rs's).",
    "#[cfg(test)]",
    f'pub(crate) const CONFUSABLES_VERSION: &str = "{VERSION}";',
    "",
    "/// `(source, prototype)` from confusables.txt, sorted by source: the rows whose prototype can spell a",
    "/// letter of a reserved word (`bathysphere`, `valve`, `steam`) after NFKC case folding.",
    "#[rustfmt::skip]",
    f"pub(crate) static CONFUSABLES: [(u32, &str); {len(keep)}] = [",
]
for s in sorted(keep):
    lines.append(f"    (0x{s:05X}, {rust_str(conf[s])}),")
lines += [
    "];",
    "",
    "/// Script codes (ISO 15924), indexed by the tables below.",
    "#[rustfmt::skip]",
    f"pub(crate) const SCRIPT_NAMES: [&str; {len(names)}] = [",
]
row = []
for n in names:
    row.append(f'"{n}"')
    if len(row) == 12:
        lines.append("    " + ", ".join(row) + ",")
        row = []
if row:
    lines.append("    " + ", ".join(row) + ",")
lines += [
    "];",
    "",
    "/// `(first, last, script)` Script ranges, sorted; code points in none are Unknown (`Zzzz`).",
    "#[rustfmt::skip]",
    f"pub(crate) static SCRIPTS: [(u32, u32, u16); {len(merged)}] = [",
]
row = []
for lo, hi, s in merged:
    row.append(f"(0x{lo:05X}, 0x{hi:05X}, {index[s]})")
    if len(row) == 4:
        lines.append("    " + ", ".join(row) + ",")
        row = []
if row:
    lines.append("    " + ", ".join(row) + ",")
lines += [
    "];",
    "",
    "/// `(first, last, scripts)` Script_Extensions ranges, sorted (code points not listed: their Script).",
    "#[rustfmt::skip]",
    f"pub(crate) static SCRIPT_EXTENSIONS: [(u32, u32, &[u16]); {len(extensions)}] = [",
]
for lo, hi, e in extensions:
    lines.append(f"    (0x{lo:05X}, 0x{hi:05X}, &[{', '.join(str(index[s]) for s in e)}]),")
lines.append("];")
OUT.write_text("\n".join(lines) + "\n")
print(f"{OUT}: {len(keep)} confusables, {len(names)} scripts, {len(merged)} script ranges, {len(extensions)} extension ranges")
