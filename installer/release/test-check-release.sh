#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# test-check-release.sh RELEASE_DIR [WORK_DIR]
#
# Tests check-release.sh against a built release: the release itself must pass, and each broken
# copy of it (a symlink, a wrong mode, a bad hash, a build path in a file, a dynamic binary, an
# entry outside the top directory, an incomplete source tarball, ...) must fail with the expected
# message. WORK_DIR (default a new temporary directory) receives the broken copies and is removed
# afterwards. The source tarball cases need git and the repository that holds the release's
# commit: the one this script is in, or $BATHYS_RELEASE_REPO.

set -euo pipefail
export LC_ALL=C TZ=UTC

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CHECK="$HERE/check-release.sh"
GREPO="${BATHYS_RELEASE_REPO:-$(git -C "$HERE" rev-parse --show-toplevel)}"
if [ $# -lt 1 ] || [ ! -d "$1" ]; then echo "usage: test-check-release.sh RELEASE_DIR [WORK_DIR]" >&2; exit 2; fi
REL="$(cd "$1" && pwd)"
if [ $# -ge 2 ]; then mkdir -p "$2"; WORK="$(mktemp -d "$2/check-test-XXXXXX")"; else WORK="$(mktemp -d "${TMPDIR:-/tmp}/bathys-check-test-XXXXXX")"; fi
trap 'rm -rf "$WORK"' EXIT

BIN_TGZ="$(cd "$REL" && ls bathysphere-*-x86_64.tar.gz)"
TOP="${BIN_TGZ%.tar.gz}"
SRC_TGZ="${TOP%-x86_64}-src.tar.gz"
SDE="$(tar --full-time -tvzf "$REL/$BIN_TGZ" | awk 'NR == 1 { print $4 " " $5 }')"
SDE="$(date -u -d "$SDE" +%s)"

PASS=0
FAILED=0
unpack() { # <case dir>: copy of the release with the binary tarball unpacked in <case dir>/x
  mkdir -p "$1/x"
  cp "$REL/$SRC_TGZ" "$1/"
  tar -xzf "$REL/$BIN_TGZ" -C "$1/x"
}
payload() { # <case dir>: rewrite PAYLOAD.sha256 after a change
  (cd "$1/x/$TOP" && find . -type f ! -path ./PAYLOAD.sha256 | sed 's|^\./||' | sort | while IFS= read -r f; do sha256sum -- "$f"; done) >"$1/p"
  mv "$1/p" "$1/x/$TOP/PAYLOAD.sha256"
}
pack() { # <case dir> [extra tar options...]: tar it up the way build-release.sh does, with SHA256SUMS
  local d="$1"
  shift
  find "$d/x/$TOP" -exec touch -h -d "@$SDE" {} +
  tar --sort=name --format=gnu --owner=0 --group=0 --numeric-owner --mtime="@$SDE" "$@" -C "$d/x" -cf - "$TOP" | gzip -n >"$d/$BIN_TGZ"
  (cd "$d" && sha256sum "$BIN_TGZ" "$SRC_TGZ" >SHA256SUMS)
  rm -rf "$d/x"
}
expect() { # <name> <0|1> <expected text or ""> <dir> [check options]
  local name="$1" want="$2" text="$3" dir="$4" out rc=0
  shift 4
  out="$("$CHECK" "$@" "$dir" 2>&1)" || rc=$?
  if [ "$want" = 0 ] && [ $rc -eq 0 ]; then
    PASS=$((PASS + 1)); echo "pass: $name"
  elif [ "$want" = 1 ] && [ $rc -eq 1 ] && grep -qF -- "$text" <<<"$out"; then
    PASS=$((PASS + 1)); echo "pass: $name"
  else
    FAILED=$((FAILED + 1)); echo "FAIL: $name (exit $rc, wanted $want with '$text')"; printf '%s\n' "$out" | grep -E 'FAIL|RESULT' | head -5 | sed 's/^/    /'
  fi
}
new() { local d="$WORK/$1"; mkdir -p "$d"; printf '%s' "$d"; }

expect "the release passes" 0 "" "$REL"

d="$(new symlink)"; unpack "$d"; ln -s README.txt "$d/x/$TOP/LINK"; pack "$d"
expect "a symlink fails" 1 "not a file or directory" "$d"

d="$(new hardlink)"; unpack "$d"; ln "$d/x/$TOP/README.txt" "$d/x/$TOP/README2.txt"; payload "$d"; pack "$d"
expect "a hard link fails" 1 "not a file or directory" "$d"

d="$(new mode)"; unpack "$d"; chmod 0644 "$d/x/$TOP/bin/bathys"; pack "$d"
expect "bin/bathys mode 0644 fails" 1 "bin/bathys has mode -rw-r--r--" "$d"

d="$(new writable)"; unpack "$d"; chmod 0666 "$d/x/$TOP/README.txt"; pack "$d"
expect "a world-writable file fails" 1 "modes other than" "$d"

d="$(new owner)"; unpack "$d"; pack "$d" --owner=1000
expect "a non-root owner fails" 1 "not owned by 0/0" "$d"

d="$(new mtime)"; unpack "$d"; mkdir -p "$d/y/$TOP"; echo x >"$d/y/$TOP/LATE"; touch -d '@1000000000' "$d/y/$TOP/LATE"
find "$d/x/$TOP" -exec touch -h -d "@$SDE" {} +
tar --sort=name --format=gnu --owner=0 --group=0 --numeric-owner --mtime="@$SDE" -C "$d/x" -cf "$d/t.tar" "$TOP"
tar --format=gnu --owner=0 --group=0 --numeric-owner -C "$d/y" -rf "$d/t.tar" "$TOP/LATE"
gzip -n <"$d/t.tar" >"$d/$BIN_TGZ"; rm -rf "$d/t.tar" "$d/x" "$d/y"; (cd "$d" && sha256sum "$BIN_TGZ" "$SRC_TGZ" >SHA256SUMS)
expect "an entry with another mtime fails" 1 "mtimes are not all the commit time" "$d"

d="$(new outside)"; unpack "$d"; pack "$d"
gzip -dc "$d/$BIN_TGZ" >"$d/t.tar"; echo x >"$d/STRAY"; touch -d "@$SDE" "$d/STRAY"
tar --format=gnu --owner=0 --group=0 --numeric-owner -C "$d" -rf "$d/t.tar" STRAY
gzip -n <"$d/t.tar" >"$d/$BIN_TGZ"; rm -f "$d/t.tar" "$d/STRAY"; (cd "$d" && sha256sum "$BIN_TGZ" "$SRC_TGZ" >SHA256SUMS)
expect "an entry outside the top directory fails" 1 "outside $TOP/" "$d"

d="$(new dotdot)"; unpack "$d"; pack "$d"
gzip -dc "$d/$BIN_TGZ" >"$d/t.tar"; mkdir -p "$d/z"; echo x >"$d/z/evil"; touch -d "@$SDE" "$d/z/evil"
tar --format=gnu --owner=0 --group=0 --numeric-owner -P --transform "s|^.*/z/evil|$TOP/../evil|" -rf "$d/t.tar" "$d/z/evil"
gzip -n <"$d/t.tar" >"$d/$BIN_TGZ"; rm -rf "$d/t.tar" "$d/z"; (cd "$d" && sha256sum "$BIN_TGZ" "$SRC_TGZ" >SHA256SUMS)
expect "a .. path fails" 1 "absolute or dot path" "$d"

d="$(new hash)"; unpack "$d"; echo "changed" >>"$d/x/$TOP/README.txt"; pack "$d"
expect "a file that does not match PAYLOAD.sha256 fails" 1 "PAYLOAD.sha256 does not verify" "$d"

d="$(new unlisted)"; unpack "$d"; echo x >"$d/x/$TOP/share/bathysphere/web/extra.txt"; pack "$d"
expect "a file missing from PAYLOAD.sha256 fails" 1 "does not list exactly the regular files" "$d"

d="$(new sums)"; unpack "$d"; pack "$d"; echo "0000000000000000000000000000000000000000000000000000000000000000  $BIN_TGZ" >"$d/SHA256SUMS.n"
grep -v " $BIN_TGZ\$" "$d/SHA256SUMS" >>"$d/SHA256SUMS.n"; mv "$d/SHA256SUMS.n" "$d/SHA256SUMS"
expect "a wrong SHA256SUMS fails" 1 "SHA256SUMS does not verify" "$d"

d="$(new homepath)"; unpack "$d"; printf '\n<!-- /home/builder/src -->\n' >>"$d/x/$TOP/share/bathysphere/web/index.html"; payload "$d"; pack "$d"
expect "a /home/ path in a shipped file fails" 1 "'/home/' occurs in share/bathysphere/web/index.html" "$d"

d="$(new email)"; unpack "$d"; printf '\n// 1+someone@users.noreply.github.com\n' >>"$d/x/$TOP/share/bathysphere/shim/shim.js"; payload "$d"; pack "$d"
expect "a noreply e-mail in a shipped file fails" 1 "'@users.noreply' occurs in" "$d"

d="$(new forbid)"; unpack "$d"; pack "$d"
expect "a --forbid string fails" 1 "occurs in" "$d" --forbid "SPDX-License-Identifier"

d="$(new dynamic)"; unpack "$d"; cp "$(type -P true)" "$d/x/$TOP/bin/bathys-sandbox"; chmod 0755 "$d/x/$TOP/bin/bathys-sandbox"; payload "$d"; pack "$d"
expect "a dynamic bin/bathys-sandbox fails" 1 "bin/bathys-sandbox has a PT_INTERP" "$d"

d="$(new ceiling)"; unpack "$d"; pack "$d"
expect "a ceiling below the overlay's needs fails" 1 "above the ceiling 2.2" "$d" --glibc-ceiling 2.2

d="$(new overlaylibs)"; unpack "$d"
if [ -e /usr/lib/x86_64-linux-gnu/libz.so.1 ] || [ -e /usr/lib/libz.so.1 ]; then
  # A glibc binary that needs libz: any system binary linked to it.
  zb="$(for b in /usr/bin/*; do readelf -dW "$b" 2>/dev/null | grep -q 'libz.so.1' && { echo "$b"; break; }; done)" || true
  if [ -n "$zb" ]; then
    cp "$zb" "$d/x/$TOP/bin/bathys-overlay"; chmod 0755 "$d/x/$TOP/bin/bathys-overlay"; payload "$d"; pack "$d"
    expect "an overlay that needs another library fails" 1 "outside the allowed set" "$d" --glibc-ceiling 9.99
    d="$(new helperlibs)"; unpack "$d"
    cp "$zb" "$d/x/$TOP/bin/bathys-helper"; chmod 0755 "$d/x/$TOP/bin/bathys-helper"; payload "$d"; pack "$d"
    expect "a helper that needs another library fails" 1 "bin/bathys-helper needs libraries outside the allowed set" "$d" --glibc-ceiling 9.99
  fi
fi

# The pinned Python (share/bathysphere/python/).
PYB="$(tar -tzf "$REL/$BIN_TGZ" | sed -n "s|^$TOP/\(share/bathysphere/python/bin/python3\.[0-9]*\)\$|\1|p")"
PYL="$(dirname "$(dirname "$PYB")")/lib/$(basename "$PYB")"
d="$(new pymode)"; unpack "$d"; chmod 0644 "$d/x/$TOP/$PYB"; pack "$d"
expect "a Python that is not executable fails" 1 "$PYB has mode -rw-r--r--" "$d"

d="$(new pyextra)"; unpack "$d"; echo x >"$d/x/$TOP/$PYL/lib-dynload/x.so"; payload "$d"; pack "$d"
expect "a file in python/'s lib-dynload/ fails" 1 "lib-dynload/ holds unexpected entries: x.so" "$d"

d="$(new pyzip)"; unpack "$d"; z="$d/x/$TOP/$(dirname "$PYL")/python3$(basename "$PYB" | cut -d. -f2).zip"
python3 -I -c 'import sys, zipfile
src = zipfile.ZipFile(sys.argv[1])
with zipfile.ZipFile(sys.argv[2], "w", zipfile.ZIP_DEFLATED) as out:
    for i in src.infolist(): out.writestr(i.filename, src.read(i), zipfile.ZIP_DEFLATED)' "$z" "$d/z.zip"
mv "$d/z.zip" "$z"; payload "$d"; pack "$d"
expect "a compressed stdlib zip fails" 1 "a compressed zip" "$d"

if [ -n "${zb:-}" ]; then
  d="$(new pylibs)"; unpack "$d"; cp "$zb" "$d/x/$TOP/$PYB"; payload "$d"; pack "$d"
  expect "a Python that needs another library fails" 1 "$PYB needs libraries outside the allowed set" "$d" --glibc-ceiling 9.99
fi

d="$(new pynotices)"; unpack "$d"; sed -i '/^Library: openssl /d' "$d/x/$TOP/LICENSES/THIRD-PARTY-NOTICES.txt"; payload "$d"; pack "$d"
expect "notices without the Python's OpenSSL fail" 1 "does not cover openssl" "$d"

# The root helper links Linux-PAM 1.4 or later: a symbol of a newer version fails.
d="$(new helperpam)"; unpack "$d"; sed -i 's/LIBPAM_1\.4/LIBPAM_1.9/g' "$d/x/$TOP/bin/bathys-helper"
grep -qaF LIBPAM_1.9 "$d/x/$TOP/bin/bathys-helper" || { echo "FAIL: bin/bathys-helper names no LIBPAM_1.4 to change"; FAILED=$((FAILED + 1)); }
payload "$d"; pack "$d"
expect "a helper that needs a newer Linux-PAM fails" 1 "bin/bathys-helper needs LIBPAM_1.9" "$d"

d="$(new nohelper)"; unpack "$d"; rm "$d/x/$TOP/bin/bathys-helper"; payload "$d"; pack "$d"
expect "a missing bin/bathys-helper fails" 1 "missing bin/bathys-helper" "$d"

d="$(new helperscript)"; unpack "$d"; pack "$d"
tar -xzOf "$REL/$SRC_TGZ" "${TOP%-x86_64}/installer/dist-files" | grep -vx install-helper.sh >"$d/dist-files"
expect "dist-files without install-helper.sh fails" 1 "dist-files does not list install-helper.sh" "$d" --dist-files "$d/dist-files"

d="$(new notices)"; unpack "$d"; n="$d/x/$TOP/LICENSES/THIRD-PARTY-NOTICES.txt"
victim="$(grep -aoE '/cargo/registry/src/[^/]+/tokio-[0-9][^/]*/' "$d/x/$TOP/bin/bathys-hostd" | awk -F/ 'NR == 1 { print $6 }' | sed -E 's/-([0-9])/ \1/')" || true
[ -n "$victim" ] || { echo "FAIL: no tokio source path in bin/bathys-hostd to test the notices check with"; FAILED=$((FAILED + 1)); }
sed -i "/^Rust crate: $victim\$/d" "$n"; payload "$d"; pack "$d"
expect "notices without a shipped crate ($victim) fail" 1 "misses crates found in the binaries: $victim" "$d"

d="$(new version)"; unpack "$d"; echo "9.9.9" >"$d/x/$TOP/VERSION"; payload "$d"; pack "$d"
expect "a wrong VERSION fails" 1 "VERSION is not the single line" "$d"

d="$(new missing)"; unpack "$d"; rm "$d/x/$TOP/share/bathysphere/media.wasm"; payload "$d"; pack "$d"
expect "a missing media.wasm fails" 1 "missing share/bathysphere/media.wasm" "$d"

d="$(new extra)"; unpack "$d"; echo x >"$d/x/$TOP/bin/helper"; chmod 0755 "$d/x/$TOP/bin/helper"; payload "$d"; pack "$d"
expect "an extra file in bin/ fails" 1 "bin/ holds unexpected entries: helper" "$d"

# The L3 anchor packs (share/bathysphere/l3/): both present, nothing else, each the right pack.
L3="share/bathysphere/l3"
d="$(new l3missing)"; unpack "$d"; rm "$d/x/$TOP/$L3/steamui-vite.json"; payload "$d"; pack "$d"
expect "a missing Vite anchor pack fails" 1 "missing $L3/steamui-vite.json" "$d"

d="$(new l3datapack)"; unpack "$d"
printf '{"schema": "bathysphere.l3-datapack/1", "steamui": {"clstamp": "11272995", "bundler": "vite"}, "symbols": {}}\n' >"$d/x/$TOP/$L3/11272995.json"
payload "$d"; pack "$d"
expect "an old data pack in l3/ fails" 1 "$L3/ holds unexpected entries: 11272995.json" "$d"

d="$(new l3schema)"; unpack "$d"; sed -i 's|"bathysphere.l3-anchors/1"|"bathysphere.l3-datapack/1"|' "$d/x/$TOP/$L3/steamui-webpack.json"; payload "$d"; pack "$d"
expect "a webpack pack of another schema fails" 1 "$L3/steamui-webpack.json is not the bathysphere.l3-anchors/1 pack steamui-webpack" "$d"

d="$(new l3swap)"; unpack "$d"; cp "$d/x/$TOP/$L3/steamui-vite.json" "$d/x/$TOP/$L3/steamui-webpack.json"; payload "$d"; pack "$d"
expect "the Vite pack under the webpack name fails" 1 "$L3/steamui-webpack.json is not the bathysphere.l3-anchors/1 pack steamui-webpack" "$d"

d="$(new l3changed)"; unpack "$d"; sed -i 's|"version": \([0-9]*\),|"version": 99\1,|' "$d/x/$TOP/$L3/steamui-vite.json"; payload "$d"
if [ -f "$d/x/$TOP/SOURCE-NOTE" ]; then
  pack "$d"
  out="$("$CHECK" "$d" 2>&1)" && rc=0 || rc=$?
  if [ "$rc" -eq 0 ] && grep -qF "warn: $L3/steamui-vite.json differs from packages/shim-l3/anchors/vite.json in the source tarball (dirty build)" <<<"$out"; then
    PASS=$((PASS + 1)); echo "pass: a pack that differs from the source warns on a dirty build"
  else
    FAILED=$((FAILED + 1)); echo "FAIL: a pack that differs from the source warns on a dirty build (exit $rc)"
  fi
else
  pack "$d"
  expect "a pack that differs from the source fails" 1 "$L3/steamui-vite.json differs from packages/shim-l3/anchors/vite.json in the source tarball" "$d"
fi

d="$(new l3old)"; unpack "$d"; printf '\n("__BATHYS_SHIM_NONCE__", "__BATHYS_L3_BOOT__")\n' >>"$d/x/$TOP/share/bathysphere/shim/shim-l3.js"; payload "$d"; pack "$d"
expect "a shim-l3.js with the old placeholders fails" 1 "shim-l3.js carries a placeholder" "$d"

d="$(new dirty)"; unpack "$d"; [ -f "$d/x/$TOP/SOURCE-NOTE" ] || { echo "test" >"$d/x/$TOP/SOURCE-NOTE"; payload "$d"; }; pack "$d"
expect "--publish refuses a dirty build" 1 "not publishable" "$d" --publish

# A test build must say so in its name, and a release must not carry a SOURCE-NOTE.
d="$(new dirtyname)"; unpack "$d"
if [ -f "$d/x/$TOP/SOURCE-NOTE" ]; then
  rm "$d/x/$TOP/SOURCE-NOTE"; payload "$d"; pack "$d"
  expect "a -dirty build without its SOURCE-NOTE fails" 1 "ends in -dirty, but there is no SOURCE-NOTE" "$d"
else
  echo "test" >"$d/x/$TOP/SOURCE-NOTE"; payload "$d"; pack "$d"
  expect "a SOURCE-NOTE under a release name fails" 1 "does not end in -dirty" "$d"
fi

# A build path in a compressed debug section is invisible to a raw byte search.
if command -v objcopy >/dev/null 2>&1; then
  d="$(new zdebug)"; unpack "$d"; sb="$d/x/$TOP/bin/bathys-sandbox"
  for _ in $(seq 1 200); do printf '/home/alice/bathysphere/crates/bathys-sandbox/src/main.rs\0'; done >"$d/str"
  objcopy --add-section .debug_str="$d/str" --set-section-flags .debug_str=readonly,debug "$sb" "$d/sb1"
  objcopy --compress-debug-sections=zlib "$d/sb1" "$sb"; rm -f "$d/sb1" "$d/str"; chmod 0755 "$sb"
  if grep -qaF /home/alice "$sb"; then echo "FAIL: objcopy did not compress .debug_str; the case tests nothing"; FAILED=$((FAILED + 1)); fi
  payload "$d"; pack "$d"
  expect "a /home/ path in a compressed debug section fails" 1 "bin/bathys-sandbox has compressed sections" "$d"
else
  echo "skip: objcopy is not installed (compressed section case)"
fi

# The source tarball: git archive of the commit the binaries carry (BATHYS_COMMIT).
NAME="${TOP%-x86_64}"
COMMIT="$( (gzip -dc "$REL/$SRC_TGZ" || true) | git get-tar-commit-id)" || COMMIT=""
if [ -z "$COMMIT" ] || ! git -C "$GREPO" cat-file -e "$COMMIT^{commit}" 2>/dev/null; then
  echo "FAIL: the source tarball's commit '$COMMIT' is not in $GREPO; set BATHYS_RELEASE_REPO"; FAILED=$((FAILED + 1))
else
  srcpack() { # <case dir> <git archive args...>: a new source tarball (and SHA256SUMS) next to the binary one
    local c="$1"
    shift
    [ -f "$c/$BIN_TGZ" ] || cp "$REL/$BIN_TGZ" "$c/"
    git -C "$GREPO" archive --format=tar --prefix="$NAME/" "$@" | gzip -n >"$c/$SRC_TGZ"
    (cd "$c" && sha256sum "$BIN_TGZ" "$SRC_TGZ" >SHA256SUMS)
  }
  d="$(new srcpart)"; srcpack "$d" "$COMMIT" -- . ':!crates/bathys-hostd'
  expect "a source tarball without crates/bathys-hostd/ fails" 1 "differs from git archive of $COMMIT" "$d"
  d="$(new srclock)"; srcpack "$d" "$COMMIT" -- . ':!package-lock.json'
  expect "a source tarball without package-lock.json fails" 1 "no $NAME/Cargo.toml, Cargo.lock or package-lock.json" "$d"

  d="$(new srcnoid)"; mkdir -p "$d/s"; tar -xzf "$REL/$SRC_TGZ" -C "$d/s"
  tar --sort=name --format=gnu --owner=0 --group=0 --numeric-owner -C "$d/s" -cf - "$NAME" | gzip -n >"$d/$SRC_TGZ"
  rm -rf "$d/s"; cp "$REL/$BIN_TGZ" "$d/"; (cd "$d" && sha256sum "$BIN_TGZ" "$SRC_TGZ" >SHA256SUMS)
  expect "a source tarball that is not a git archive fails" 1 "no commit id in its header" "$d"

  if parent="$(git -C "$GREPO" rev-parse --verify -q "$COMMIT^")"; then
    # The binary tarball gets the parent's time too, so only the commit in the binaries differs.
    d="$(new srcother)"; unpack "$d"; sde_keep="$SDE"; SDE="$(git -C "$GREPO" log -1 --format=%ct "$parent")"
    pack "$d"; SDE="$sde_keep"; srcpack "$d" "$parent"
    expect "a source tarball of another commit fails" 1 "not ${parent:0:12} of the source tarball" "$d"
  fi

  d="$(new nogit)"; git init -q "$d/emptyrepo"; cp "$REL/$BIN_TGZ" "$REL/$SRC_TGZ" "$REL/SHA256SUMS" "$d/"
  expect "--publish fails when the source tarball cannot be compared with git" 1 "not compared with git" "$d" --publish --repo "$d/emptyrepo"
fi

echo
echo "$PASS passed, $FAILED failed"
[ "$FAILED" -eq 0 ]
