#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# test-build-release.sh ARTIFACTS_DIR [WORK_DIR]
#
# Tests build-release.sh without compiling the workspace. It runs the script in a scratch clone of
# this repository (with this folder's installer/ copied in) and puts a stand-in cargo first on
# PATH: `cargo build` and `cargo zigbuild` copy the artifacts of a real build (ARTIFACTS_DIR =
# <target dir>/bathys-release/artifacts, made by the current build-release.sh from HEAD) and
# record the environment they were given; every other cargo command, npm, notices.mjs and
# check-release.sh (which reads the commit from a real doctor report) run for real. It checks
# what build-release.sh gives cargo, what --skip-build accepts, build-info.txt, the clean-up after
# a failed check, the names of a test build, that a clean build at a new commit fails the check
# because the copied binaries name the commit they were built from, that build-python.sh's
# builds get nothing from the caller's environment, and that only the pinned cargo-zigbuild and
# zig link.
#
# One case compiles rquickjs-sys for wasm32-wasip1 offline with the environment build-release.sh
# gave cargo (BATHYS_TEST_NO_CARGO=1 skips it). BATHYS_TEST_RELEASE_DIR picks the release scripts
# under test (default: this folder). Needs the build machine's tools (README.md) and network or
# warm npm and cargo caches. WORK_DIR (default a new temporary directory) is removed afterwards.

set -euo pipefail
export LC_ALL=C TZ=UTC

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(git -C "$HERE" rev-parse --show-toplevel)"
UNDER_TEST="$(cd "${BATHYS_TEST_RELEASE_DIR:-$HERE}" && pwd)"
die() { printf 'test-build-release: %s\n' "$*" >&2; exit 2; }
if [ $# -lt 1 ] || [ ! -f "$1/BUILD-ID" ]; then die "usage: test-build-release.sh ARTIFACTS_DIR [WORK_DIR]"; fi
ARTS_IN="$(cd "$1" && pwd)"
FIX_COMMIT="$(awk '$1 == "commit" { print $2 }' "$ARTS_IN/BUILD-ID")"
[[ "$FIX_COMMIT" =~ ^[0-9a-f]{40}$ ]] || die "$ARTS_IN/BUILD-ID names no commit; build it with the current build-release.sh"
FIX_SHORT="${FIX_COMMIT:0:12}"
[ "$(git -C "$REPO" rev-parse HEAD)" = "$FIX_COMMIT" ] || die "the artifacts were built from $FIX_COMMIT, but HEAD is another commit"
if [ $# -ge 2 ]; then mkdir -p "$2"; WORK="$(mktemp -d "$2/build-test-XXXXXX")"; else WORK="$(mktemp -d "${TMPDIR:-/tmp}/bathys-build-test-XXXXXX")"; fi
trap 'rm -rf "$WORK"' EXIT

PASS=0
FAILED=0
pass() { PASS=$((PASS + 1)); echo "pass: $*"; }
failed() { FAILED=$((FAILED + 1)); echo "FAIL: $*"; }
# verdict <status> <name>. Conditions are worked out first:  v=0; { a && b; } || v=1; verdict $v "..."
verdict() { if [ "$1" -eq 0 ]; then pass "$2"; else failed "$2"; fi; }

# --- the clone and the stand-in cargo -----------------------------------------------------------
CLONE="$WORK/repo"
git clone -q --no-hardlinks "$REPO" "$CLONE"
cp -a "$REPO/installer" "$CLONE/"
rm -rf "$CLONE/installer/release"
cp -a "$UNDER_TEST" "$CLONE/installer/release"
# The clone has an installer-only change also when everything is committed, so its builds are
# test builds (-dirty) that --skip-build may repack, and section 5 commits that change.
echo "<!-- changed by test-build-release.sh -->" >>"$CLONE/installer/README.md"
REL="$CLONE/installer/release"
ZIG_PIN="$(sed -n 's/^ZIG_VERSION=//p' "$REL/build-release.sh")"
CZ_PIN="$(sed -n 's/^CARGO_ZIGBUILD_VERSION=//p' "$REL/build-release.sh")"
TGT="$WORK/tgt"
LOGS="$WORK/cargo-calls"
FAKE="$WORK/fakebin"
mkdir -p "$FAKE"
cat >"$FAKE/cargo" <<'EOF'
#!/usr/bin/env bash
# Stand-in cargo: build and zigbuild copy a prebuilt artifact and record their environment.
set -euo pipefail
case "${1:-}" in build | zigbuild) ;; *) exec "$BATHYS_TEST_REAL_CARGO" "$@" ;; esac
case " $* " in *" -p "*) ;; *) exec "$BATHYS_TEST_REAL_CARGO" "$@" ;; esac # e.g. cargo zigbuild --help
profile="" target="" pkg="" bin=""
while [ $# -gt 0 ]; do
  case "$1" in
    --profile | --target | -p | --bin) case "$1" in --profile) profile="$2" ;; --target) target="$2" ;; -p) pkg="$2" ;; --bin) bin="$2" ;; esac; shift 2 ;;
    *) shift ;;
  esac
done
mkdir -p "$BATHYS_TEST_LOGS"
env -0 >"$BATHYS_TEST_LOGS/env.$pkg"
shipped="$(awk -v p="$pkg" -v b="$bin" '$1 !~ /^#/ && $2 == p && $3 == b { print $1 }' "$BATHYS_TEST_TSV")"
[ -n "$shipped" ] || { echo "stand-in cargo: $pkg/$bin is not in artifacts.tsv" >&2; exit 1; }
case "$target" in wasm32-*) file="$bin.wasm" ;; *) file="$bin" ;; esac
out="$CARGO_TARGET_DIR/$(printf '%s' "$target" | sed -E 's/\.[0-9]+\.[0-9]+$//')/$profile/$file"
mkdir -p "$(dirname "$out")"
cp "$BATHYS_TEST_ARTIFACTS/$shipped" "$out"
chmod 0755 "$out"
EOF
chmod 0755 "$FAKE/cargo"
# A newer rustc on PATH: it reports 1.99.0 for -vV and runs the real one otherwise.
mkdir -p "$WORK/newrust"
cat >"$WORK/newrust/rustc" <<'EOF'
#!/usr/bin/env bash
if [ "${1:-}" = -vV ]; then printf 'rustc 1.99.0 (0000000 2026-11-01)\nbinary: rustc\nrelease: 1.99.0\n'; exit 0; fi
exec "$BATHYS_TEST_REAL_RUSTC" "$@"
EOF
chmod 0755 "$WORK/newrust/rustc"
BATHYS_TEST_REAL_CARGO="$(type -P cargo)"
BATHYS_TEST_REAL_RUSTC="$(type -P rustc)"
export BATHYS_TEST_REAL_CARGO BATHYS_TEST_REAL_RUSTC BATHYS_TEST_LOGS="$LOGS" BATHYS_TEST_ARTIFACTS="$ARTS_IN"
export BATHYS_TEST_TSV="$REL/artifacts.tsv"
# Nothing is compiled, so the free-space guard of a real build does not apply.
export BATHYS_RELEASE_MIN_FREE_GB=1

# build <log> [PATH prefix] -- <build-release.sh args...>: runs the clone's build-release.sh, sets RC.
build() {
  local log="$1" pre="$2"
  shift 3
  RC=0
  rm -rf "$LOGS"
  (cd "$CLONE" && CARGO_TARGET_DIR="$TGT" PATH="$pre$FAKE:$PATH" "$REL/build-release.sh" "$@") >"$log" 2>&1 || RC=$?
}
logs_say() { grep -qF -- "$2" "$1"; }
tarball() { local t; for t in "$1"/bathysphere-*-x86_64.tar.gz; do [ -f "$t" ] && { echo "$t"; return 0; }; done; return 1; }
in_tarball() { # <out dir> <path under the top dir>
  local t
  t="$(tarball "$1")" || return 1
  tar -xzOf "$t" "$(basename "${t%.tar.gz}")/$2" 2>/dev/null
}
cargo_commits() { # every BATHYS_COMMIT the stand-in cargo saw, one per line ("unset" when absent)
  local e v
  for e in "$LOGS"/env.*; do
    v="$(tr '\0' '\n' <"$e" | sed -n 's/^BATHYS_COMMIT=//p')"
    echo "${v:-unset}"
  done | sort -u
}

# --- 1. a full test build (dirty clone) ---------------------------------------------------------
O1="$WORK/out1"
build "$WORK/b1.log" "" -- --allow-dirty --out "$O1"
if [ $RC -ne 0 ]; then tail -20 "$WORK/b1.log" | sed 's/^/    /'; fi
verdict $RC "a full test build passes check-release.sh (its doctor report names HEAD)"
v=0; [ "$(cargo_commits)" = "$FIX_SHORT" ] || v=1
verdict $v "cargo is given BATHYS_COMMIT (the first 12 hex digits of HEAD)"
v=0; { [ -f "$O1/bathysphere-0.1.0-dirty-x86_64.tar.gz" ] && [ "$(in_tarball "$O1" VERSION)" = 0.1.0-dirty ]; } || v=1
verdict $v "a test build is named -dirty (file name and VERSION)"
v=0; { grep -qF "cc: $(cc --version | head -1)" "$O1/build-info.txt" && grep -q '^musl-gcc: ' "$O1/build-info.txt" &&
  grep -qF "clang (wasm32): $(clang --version | head -1)" "$O1/build-info.txt"; } || v=1
for t in cc ld ldd; do grep -qxF "python: $("$t" --version 2>&1 | head -1)" "$O1/build-info.txt" || v=1; done
verdict $v "build-info.txt names the C compilers (cc, musl-gcc, clang) and the Python's cc, ld and C library"
RUSTC_LINE="$(rustc -vV | sed -n 1p)"
# The L3 anchor packs: packages/shim-l3/anchors/{webpack,vite}.json as share/bathysphere/l3/<id>.json.
v=0
for era in webpack vite; do
  in_tarball "$O1" "share/bathysphere/l3/steamui-$era.json" | cmp -s - "$CLONE/packages/shim-l3/anchors/$era.json" || v=1
done
[ "$(tar -tzf "$(tarball "$O1")" | grep -c '/share/bathysphere/l3/..*')" = 2 ] || v=1
verdict $v "a full build ships both anchor packs, and nothing else, in share/bathysphere/l3/"
# zig links only the libraries in the folders it is given: bathys-helper gets one that holds the
# build machine's libpam.so.0 and nothing else.
if grep -qx 'overlay zig' "$TGT/bathys-release/artifacts/BUILD-ID"; then
  pamdir="$(tr '\0' '\n' <"$LOGS/env.bathys-helper" | sed -n 's/^CARGO_ENCODED_RUSTFLAGS=//p' | tr '\037' '\n' | sed -n 's/^-Lnative=//p')"
  v=0; { [ -n "$pamdir" ] && [ "$(ls -A "$pamdir")" = libpam.so.0 ] && [ -f "$pamdir/libpam.so.0" ]; } || v=1
  verdict $v "zig links bathys-helper with the build machine's libpam.so.0, alone in its folder"
  zig="$(tr '\0' '\n' <"$LOGS/env.bathys-helper" | sed -n 's/^CARGO_ZIGBUILD_ZIG_COMMAND=//p')"
  v=0; { [ -x "$zig" ] && [ "$("$zig" version)" = "$ZIG_PIN" ] && grep -qF ", zig $ZIG_PIN," "$O1/build-info.txt"; } || v=1
  verdict $v "cargo-zigbuild links with the zig build-release.sh checked, the pinned $ZIG_PIN"
else
  echo "skip: no cargo-zigbuild (the libpam folder of zig builds)"
fi

# --- 2. the wasm C build works offline with that environment ------------------------------------
if [ "${BATHYS_TEST_NO_CARGO:-0}" != 1 ]; then
  if [ -f "$LOGS/env.bathys-runtime" ]; then
    mapfile -d '' -t envs <"$LOGS/env.bathys-runtime"
    rc=0
    (cd "$TGT/bathys-release/src" && env -i "${envs[@]}" CARGO_TARGET_DIR="$WORK/wasm-tgt" CARGO_NET_OFFLINE=true \
      HTTPS_PROXY=http://127.0.0.1:9 https_proxy=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 \
      http_proxy=http://127.0.0.1:9 ALL_PROXY=http://127.0.0.1:9 all_proxy=http://127.0.0.1:9 NO_PROXY= no_proxy= \
      "$BATHYS_TEST_REAL_CARGO" build --locked --offline --profile release-wasm --target wasm32-wasip1 -p rquickjs-sys) \
      >"$WORK/wasm.log" 2>&1 || rc=$?
    [ $rc -eq 0 ] || grep -E 'error|curl|WASI' "$WORK/wasm.log" | head -5 | sed 's/^/    /'
    v=0; { [ $rc -eq 0 ] && [ -z "$(find "$WORK/wasm-tgt" -path '*/rquickjs-sys-*/out/wasi-sdk' 2>/dev/null)" ]; } || v=1
    verdict $v "rquickjs-sys builds offline with build-release.sh's environment (no wasi-sdk download)"
    rm -rf "$WORK/wasm-tgt"
  else
    failed "the stand-in cargo saw no bathys-runtime build"
  fi
fi

# A source anchor pack that is not one fails the build before anything is written.
cp "$CLONE/packages/shim-l3/anchors/vite.json" "$WORK/vite.keep"
sed -i 's|"bathysphere.l3-anchors/1"|"bathysphere.l3-datapack/1"|' "$CLONE/packages/shim-l3/anchors/vite.json"
build "$WORK/b1b.log" "" -- --allow-dirty --out "$WORK/out1b"
v=0; { [ $RC -ne 0 ] && logs_say "$WORK/b1b.log" "packages/shim-l3/anchors/vite.json is not a vite anchor pack" && [ -z "$(ls -A "$WORK/out1b" 2>/dev/null)" ]; } || v=1
verdict $v "a source anchor pack of another schema fails the build"
cp "$WORK/vite.keep" "$CLONE/packages/shim-l3/anchors/vite.json"

# --- 3. --skip-build --------------------------------------------------------------------------
O2="$WORK/out2"
echo "# changed by test-build-release.sh" >>"$CLONE/installer/install.sh"
build "$WORK/b2.log" "" -- --allow-dirty --skip-build --out "$O2"
v=0; { [ $RC -eq 0 ] && in_tarball "$O2" install.sh | grep -x '# changed by test-build-release.sh' >/dev/null; } || v=1
verdict $v "--skip-build repacks after an installer-only change"

for f in artifacts.tsv licence-allowlist.txt build-release.sh; do
  cp "$REL/$f" "$WORK/keep"
  echo "# changed by test-build-release.sh" >>"$REL/$f"
  build "$WORK/b3.log" "" -- --allow-dirty --skip-build --out "$WORK/out3"
  v=0; { [ $RC -ne 0 ] && logs_say "$WORK/b3.log" "the source changed since the artifacts"; } || v=1
  verdict $v "--skip-build refuses after installer/release/$f changed"
  cp "$WORK/keep" "$REL/$f"
done

build "$WORK/b4.log" "$WORK/newrust:" -- --allow-dirty --skip-build --out "$WORK/out4"
v=0; { [ $RC -eq 0 ] && grep -qxF "$RUSTC_LINE" "$WORK/out4/build-info.txt" && ! grep -q 1.99.0 "$WORK/out4/build-info.txt"; } || v=1
verdict $v "build-info.txt after --skip-build names the rustc that built the artifacts"

build "$WORK/b5.log" "" -- --allow-dirty --skip-build --l3-packs "$WORK" --out "$WORK/out5"
v=0; { [ $RC -ne 0 ] && logs_say "$WORK/b5.log" "unknown argument: --l3-packs"; } || v=1
verdict $v "--l3-packs is gone (the anchor packs come from the source)"

build "$WORK/b6.log" "" -- --allow-dirty --skip-build --version 0.1.0-dirty --out "$WORK/out6"
v=0; { [ $RC -ne 0 ] && logs_say "$WORK/b6.log" "the -dirty suffix is added by --allow-dirty"; } || v=1
verdict $v "--version with a -dirty suffix is refused"

# --- 4. a failed check leaves nothing behind ----------------------------------------------------
cp -a "$CLONE/installer" "$WORK/inst-bad"
printf '\nBuilt by /home/alice\n' >>"$WORK/inst-bad/README.txt"
(cd "$O2" && sha256sum ./* >"$WORK/o2.sums")
build "$WORK/b7.log" "" -- --allow-dirty --skip-build --installer-dir "$WORK/inst-bad" --out "$O2"
v=0; { [ $RC -eq 1 ] && logs_say "$WORK/b7.log" "build-release: error: check-release.sh failed"; } || v=1
verdict $v "a failed check exits 1 with an error line"
v=0; { [ ! -e "$O2/.new" ] && (cd "$O2" && sha256sum --quiet -c "$WORK/o2.sums"); } || v=1
verdict $v "a failed check leaves no half-made release, and the last good one is untouched"

# --- 5. a new commit: the binaries carry the old one --------------------------------------------
git -C "$CLONE" add installer/README.md
git -C "$CLONE" -c user.name=test -c user.email=test@example.invalid commit -q -m "test: installer README"
build "$WORK/b8.log" "" -- --allow-dirty --skip-build --out "$WORK/out8"
v=0; { [ $RC -ne 0 ] && logs_say "$WORK/b8.log" "built from another commit"; } || v=1
verdict $v "--skip-build refuses after a new commit"

# --- 6. a clean build at a new commit -----------------------------------------------------------
# The copied binaries were built from the old commit, so the check must refuse them; a real build
# would have compiled the new commit in.
git -C "$CLONE" add -A
git -C "$CLONE" -c user.name=test -c user.email=test@example.invalid commit -q -m "test: installer"
NEW_HEAD="$(git -C "$CLONE" rev-parse HEAD)"
O9="$WORK/out9"
build "$WORK/b9.log" "" -- --out "$O9"
v=0; { logs_say "$WORK/b9.log" "assembling bathysphere-0.1.0-x86_64.tar.gz" && ! logs_say "$WORK/b9.log" "SOURCE-NOTE"; } || v=1
verdict $v "a clean build is named without -dirty and has no SOURCE-NOTE"
v=0; [ "$(cargo_commits)" = "${NEW_HEAD:0:12}" ] || v=1
verdict $v "a clean build gives cargo the new commit"
v=0; { [ $RC -eq 1 ] && logs_say "$WORK/b9.log" "names commit '$FIX_SHORT', not ${NEW_HEAD:0:12} of the source tarball" &&
  logs_say "$WORK/b9.log" "ok:   source tarball: identical to git archive of $NEW_HEAD" && [ -z "$(ls -A "$O9")" ]; } || v=1
verdict $v "binaries of another commit fail the check of a clean build (and nothing is written)"

# --- 7. the Python's builds get nothing from the caller's environment ---------------------------
# build-release.sh exports CFLAGS for cargo, and configure, make and OpenSSL's Configure would take
# it. A stand-in make, the first build step after the sources (from the cache) are unpacked,
# records what it was given.
mkdir -p "$WORK/pycache" "$WORK/pymake"
ln -s "${BATHYS_RELEASE_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/bathysphere-release}/sources" "$WORK/pycache/sources"
printf '#!/bin/sh\nenv >"%s"\nexit 1\n' "$WORK/make.env" >"$WORK/pymake/make"
chmod 0755 "$WORK/pymake/make"
rc=0
CFLAGS=-DBATHYS_POISON BATHYS_RELEASE_CACHE="$WORK/pycache" PATH="$WORK/pymake:$PATH" "$REL/build-python.sh" >"$WORK/py.log" 2>&1 || rc=$?
v=0; { [ $rc -ne 0 ] && [ -s "$WORK/make.env" ] && ! grep -q BATHYS_POISON "$WORK/make.env"; } || v=1
verdict $v "build-python.sh's builds do not see the caller's CFLAGS"

# --- 8. only the pinned cargo-zigbuild and zig link the glibc binaries ---------------------------
mkdir -p "$WORK/zigs"
# shellcheck disable=SC2016 # $0 and $1 belong to the stand-ins
for have in "0.1.0 $ZIG_PIN" "$CZ_PIN 0.1.0"; do
  read -r cz z <<<"$have"
  printf '#!/bin/sh\n[ "$1" = --version ] && echo "cargo-zigbuild %s"\nexit 0\n' "$cz" >"$WORK/zigs/cargo-zigbuild"
  printf '#!/bin/sh\ncase "$1" in env) echo "    .zig_exe = \\"$0\\",";; version) echo %s;; esac\n' "$z" >"$WORK/zigs/zig"
  chmod 0755 "$WORK/zigs/cargo-zigbuild" "$WORK/zigs/zig"
  build "$WORK/b10.log" "$WORK/zigs:" -- --allow-dirty --out "$WORK/out10"
  v=0; { [ $RC -ne 0 ] && logs_say "$WORK/b10.log" "the release pins cargo-zigbuild $CZ_PIN and zig $ZIG_PIN"; } || v=1
  verdict $v "build-release.sh refuses cargo-zigbuild $cz with zig $z"
done

echo
echo "$PASS passed, $FAILED failed"
[ "$FAILED" -eq 0 ]
