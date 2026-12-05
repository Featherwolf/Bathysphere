#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# build-python.sh: builds the release's Python (SPEC §5.5), or finds it built already, and prints
# the folder that holds it. build-release.sh calls it; run it alone for an interpreter to test
# with (BATHYS_PYTHON=<folder>/python/bin/python3.14, from a folder not below /tmp, which a
# backend's sandbox mounts its own tmpfs over).
#
#   build-python.sh [--help]
#
# CPython and the libraries linked into it come from python-sources.tsv; each download is checked
# against its SHA-256 before it is unpacked. The folder is
# $BATHYS_RELEASE_CACHE/python-<version>-<key> (default cache ~/.cache/bathysphere-release), the
# key a hash of this script, python-sources.tsv and the C compiler, linker and C library, so a
# second run with the same key builds nothing. It holds:
#   python/bin/python3.14         the interpreter: every stdlib extension module built in, OpenSSL,
#                                 SQLite, libffi, zlib, bzip2 and liblzma linked statically with
#                                 their symbols hidden; it needs nothing but glibc
#   python/lib/python314.zip      the standard library, each module's source and its .pyc
#                                 (unchecked hash, so no file time matters), stored uncompressed
#   python/lib/python3.14/lib-dynload/   empty; CPython looks for it to know its own folder
#   licences/<name>/<file>        the licence files python-sources.tsv names (and HACL*'s notice)
#   build-info                    the C compiler, linker and C library that built it
# Left out: tkinter, idlelib, turtle and turtledemo, the test suite, ensurepip (and with it pip),
# and the modules that need a library python-sources.tsv does not pin (curses, readline, dbm.gnu,
# dbm.ndbm, _uuid, compression.zstd).

{
set -euo pipefail
umask 022
export LC_ALL=C TZ=UTC

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PINS="$HERE/python-sources.tsv"
die() {
  printf 'build-python: error: %s\n' "$*" >&2
  exit 1
}
case "${1:-}" in
  -h | --help) awk 'NR < 4 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
  "") ;;
  *) die "unknown argument: $1 (see --help)" ;;
esac
for c in cc ld make perl pkg-config curl tar xz sha256sum strip nproc; do
  command -v "$c" >/dev/null 2>&1 || die "$c is required but not installed"
done

declare -A VER SHA LIC URL
while read -r name ver sha _ files url; do
  case "$name" in '' | '#'*) continue ;; esac
  [[ "$sha" =~ ^[0-9a-f]{64}$ && "$url" == https://* ]] || die "python-sources.tsv: bad line for $name"
  VER[$name]="$ver" SHA[$name]="$sha" LIC[$name]="$files" URL[$name]="$url"
done <"$PINS"
for name in cpython openssl sqlite libffi zlib bzip2 xz; do
  [ -n "${SHA[$name]:-}" ] || die "python-sources.tsv has no $name"
done
PYV="${VER[cpython]%.*}" # 3.14

CACHE="${BATHYS_RELEASE_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/bathysphere-release}"
toolchain() { cc --version | sed -n 1p; ld --version | sed -n 1p; ldd --version 2>&1 | sed -n 1p; }
KEY="$({ cat "${BASH_SOURCE[0]}" "$PINS"; toolchain; } | sha256sum | cut -c1-16)"
OUT="$CACHE/python-${VER[cpython]}-$KEY"
if [ -x "$OUT/python/bin/python$PYV" ]; then
  printf '%s\n' "$OUT"
  exit 0
fi

# The download of $1, checked against its pin before every use.
fetch() {
  local f="$CACHE/sources/${SHA[$1]}/${URL[$1]##*/}"
  if [ ! -f "$f" ]; then
    mkdir -p "${f%/*}"
    printf 'build-python: downloading %s\n' "${URL[$1]}" >&2
    curl -fsSL --proto '=https' --tlsv1.2 -o "$f.part" "${URL[$1]}" || die "cannot download ${URL[$1]}"
    mv "$f.part" "$f"
  fi
  if [ "$(sha256sum <"$f" | cut -d' ' -f1)" != "${SHA[$1]}" ]; then
    rm -f "$f"
    die "${URL[$1]} does not have the SHA-256 python-sources.tsv pins"
  fi
  printf '%s\n' "$f"
}

W="$CACHE/work-$KEY.$$"
D="$W/deps"
rm -rf "$W"
trap 'rm -rf "$W"' EXIT
mkdir -p "$W/src" "$D/include" "$D/lib"
for name in "${!SHA[@]}"; do
  mkdir "$W/src/$name"
  tar -xf "$(fetch "$name")" -C "$W/src/$name" --strip-components=1 --no-same-owner
done
# The builds get nothing from the caller's environment but PATH, HOME and TMPDIR: configure,
# make and OpenSSL's Configure take CFLAGS, CC and the like from it (build-release.sh exports
# CFLAGS for cargo), which would change the interpreter and put the caller's paths in it.
for v in $(compgen -e); do
  case "$v" in PATH | HOME | TMPDIR | LC_ALL | TZ) ;; *) unset "$v" ;; esac
done
# Reproducible: the build date is the CPython release's, build paths are written as /build.
SOURCE_DATE_EPOCH="$(stat -c %Y "$W/src/cpython/Include/patchlevel.h")"
export SOURCE_DATE_EPOCH
MAP="-ffile-prefix-map=$W=/build"
FLAGS="-O2 -fPIC $MAP"
J="-j$(nproc)"
log() { printf '\n== build-python: %s\n' "$*" >&2; }

log "zlib ${VER[zlib]}"
(cd "$W/src/zlib" && CFLAGS="$FLAGS" ./configure --static --prefix="$D" && make "$J" && make install) >&2
log "bzip2 ${VER[bzip2]}"
(cd "$W/src/bzip2" && make "$J" libbz2.a CFLAGS="$FLAGS -D_FILE_OFFSET_BITS=64" && cp libbz2.a "$D/lib/" &&
  cp bzlib.h "$D/include/") >&2
log "xz ${VER[xz]}"
(cd "$W/src/xz" && ./configure --prefix="$D" --disable-shared --with-pic --disable-xz --disable-xzdec --disable-lzmadec \
  --disable-lzmainfo --disable-lzma-links --disable-scripts --disable-doc --disable-nls CFLAGS="$FLAGS" &&
  make "$J" && make install) >&2
log "libffi ${VER[libffi]}"
(cd "$W/src/libffi" && ./configure --prefix="$D" --disable-shared --with-pic --disable-docs --disable-multi-os-directory \
  CFLAGS="$FLAGS" && make "$J" && make install) >&2
log "SQLite ${VER[sqlite]}"
(cd "$W/src/sqlite" && ./configure --prefix="$D" --disable-shared --disable-readline --fts4 --fts5 --rtree CFLAGS="$FLAGS" &&
  make "$J" install-lib install-headers install-pc) >&2
# OpenSSL's flags are compiled into it (OpenSSL_version), so they name no build path; its sources
# are compiled with relative paths. The prefix only names where modules would be looked for: none
# are built (the legacy provider is in libcrypto), and /build exists on no device.
log "OpenSSL ${VER[openssl]}"
(cd "$W/src/openssl" && ./Configure linux-x86_64 no-shared no-module no-tests no-docs no-apps -fPIC --prefix=/build/openssl \
  --libdir=lib --openssldir=/etc/ssl && make "$J" && cp libcrypto.a libssl.a "$D/lib/" && cp -R include/openssl "$D/include/") >&2

# Every stdlib extension module is built into the interpreter (MODULE_BUILDTYPE=static). The
# libraries are static archives, and --exclude-libs keeps their symbols out of the interpreter's
# dynamic symbol table, so a plugin's C extension that brings its own OpenSSL or SQLite gets its
# own. Modules whose library is not pinned are turned off, so the build machine's libraries are
# never linked in, and pkg-config sees only the pinned ones.
log "CPython ${VER[cpython]}"
OFF=""
for m in _tkinter _curses _curses_panel readline _dbm _gdbm _uuid _zstd; do OFF="$OFF py_cv_module_$m=n/a"; done
# shellcheck disable=SC2086 # $OFF is a list of words
(cd "$W/src/cpython" && MODULE_BUILDTYPE=static ./configure --prefix=/build/python --disable-test-modules \
  --without-system-libmpdec --with-openssl="$D" $OFF PKG_CONFIG="pkg-config --static" \
  PKG_CONFIG_LIBDIR="$D/lib/pkgconfig" PKG_CONFIG_PATH= CPPFLAGS="-I$D/include" \
  LDFLAGS="-L$D/lib -Wl,--exclude-libs,ALL -Wl,--as-needed" CFLAGS="$MAP" && make "$J") >&2
PY="$W/src/cpython/python"
env -i "$PY" -I -c 'import ctypes, sqlite3, ssl, hashlib, zlib, bz2, lzma, decimal, sys
missing = {"_ctypes", "_sqlite3", "_ssl", "_hashlib", "zlib", "_bz2", "_lzma", "_decimal"} - set(sys.builtin_module_names)
sys.exit(f"not built in: {missing}" if missing else 0)' || die "CPython lacks a module it must have"

log "assembling"
O="$W/out"
mkdir -p "$O/python/bin" "$O/python/lib/python$PYV/lib-dynload" "$O/licences"
cp "$PY" "$O/python/bin/python$PYV"
strip --strip-all "$O/python/bin/python$PYV"
# The stdlib zip, written by the new interpreter: sorted entries, fixed times and modes, a fixed
# hash seed (frozenset constants), and the build folder replaced in the generated _sysconfigdata
# (the build tools' JSON files are left out: nothing at run time reads them).
env -i PYTHONHASHSEED=0 "$PY" -P -S -c '
import importlib._bootstrap_external as ext, importlib.util, os, sys, zipfile
lib, gen, work, out = sys.argv[1:]
skip = {"test", "idlelib", "tkinter", "turtledemo", "turtle.py", "ensurepip", "site-packages", "curses"}
files = {}
for root, dirs, names in os.walk(lib):
    top = os.path.relpath(root, lib) == "."
    dirs[:] = [d for d in dirs if d != "__pycache__" and not (top and d in skip)]
    for n in names:
        if not (top and n in skip):
            files[os.path.relpath(os.path.join(root, n), lib)] = os.path.join(root, n)
for n in os.listdir(gen):
    if n.startswith("_sysconfigdata_"):
        files[n] = os.path.join(gen, n)
with zipfile.ZipFile(out, "w", zipfile.ZIP_STORED) as z:
    def add(name, data):
        info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
        info.external_attr = 0o644 << 16
        z.writestr(info, data)
    for name in sorted(files):
        with open(files[name], "rb") as f:
            data = f.read().replace(work.encode(), b"/build")
        add(name, data)
        if name.endswith(".py"):
            code = compile(data, name, "exec", dont_inherit=True)
            add(name + "c", ext._code_to_hash_pyc(code, importlib.util.source_hash(data), False))
' "$W/src/cpython/Lib" "$W/src/cpython/$(cat "$W/src/cpython/pybuilddir.txt")" "$W" "$O/python/lib/python${PYV/./}.zip"

for name in "${!LIC[@]}"; do
  [ "${LIC[$name]}" = - ] && continue
  for f in ${LIC[$name]//,/ }; do
    mkdir -p "$O/licences/$name/$(dirname "$f")"
    cp "$W/src/$name/$f" "$O/licences/$name/$f"
  done
done
# HACL* (CPython's hash functions) carries its MIT notice in each file's first comment.
mkdir -p "$O/licences/cpython/Modules/_hacl"
sed -n '1,/\*\//p' "$W/src/cpython/Modules/_hacl/Hacl_Hash_SHA2.c" >"$O/licences/cpython/Modules/_hacl/LICENSE"
toolchain | sed 's/^/python: /' >"$O/build-info"
rm -rf "$OUT"
mv "$O" "$OUT"
printf '%s\n' "$OUT"
exit 0
}
