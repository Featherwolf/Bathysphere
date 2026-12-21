#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# check-release.sh: checks a built Bathysphere release against the release contract
# (installer/release/README.md). build-release.sh runs it on every release; run it again on the
# files you are about to upload.
#
#   check-release.sh [--version VER] [--glibc-ceiling X.Y] [--dist-files FILE]
#                    [--forbid STRING]... [--strings-allowlist FILE] [--repo DIR] [--publish] DIR
#
# DIR holds bathysphere-<ver>-x86_64.tar.gz, bathysphere-<ver>-src.tar.gz and SHA256SUMS.
#   --version        expected version (default: from the tarball name)
#   --glibc-ceiling  highest GLIBC_ symbol version bin/bathys-overlay and bin/bathys-helper may
#                    need (default 2.40)
#   --dist-files     the installer's file list (default: installer/dist-files in the src tarball)
#   --forbid         a further string no shipped file may contain (build-machine paths, e-mail)
#   --strings-allowlist FILE  reviewed code literals that contain a forbidden string
#                    (default: strings-allowlist.txt next to this script)
#   --repo DIR       git repository to compare the source tarball with (default: the repository
#                    this script is in, if any); it must hold the tarball's commit
#   --publish        also fail when the release was built from a dirty tree (SOURCE-NOTE) or the
#                    source tarball could not be compared with git
# Exit status: 0 all checks passed, 1 a check failed, 2 usage.

set -euo pipefail
export LC_ALL=C TZ=UTC
umask 077

VERSION=""
CEILING=2.40
DIST_FILES=""
PUBLISH=0
FORBID=("/home/" "/root/" "@users.noreply")
DIR=""
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
STRINGS_ALLOW="$HERE/strings-allowlist.txt"
GIT_REPO=""
# The comment block at the top of this file, from line 4 to the first line that is not a comment.
usage() { awk 'NR < 4 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "${BASH_SOURCE[0]}"; }
while [ $# -gt 0 ]; do
  case "$1" in
    --version) VERSION="${2:?}"; shift 2 ;;
    --glibc-ceiling) CEILING="${2:?}"; shift 2 ;;
    --dist-files) DIST_FILES="${2:?}"; shift 2 ;;
    --forbid) [ -n "${2:-}" ] && FORBID+=("$2"); shift 2 ;;
    --strings-allowlist) STRINGS_ALLOW="${2:?}"; shift 2 ;;
    --repo) GIT_REPO="${2:?}"; shift 2 ;;
    --publish) PUBLISH=1; shift ;;
    -h | --help) usage; exit 0 ;;
    -*) printf 'check-release: unknown option %s\n' "$1" >&2; exit 2 ;;
    *) [ -z "$DIR" ] || { usage >&2; exit 2; }; DIR="$1"; shift ;;
  esac
done
if [ -z "$DIR" ] || [ ! -d "$DIR" ]; then usage >&2; exit 2; fi
DIR="$(cd "$DIR" && pwd)"
if [ -z "$GIT_REPO" ] && command -v git >/dev/null 2>&1; then
  GIT_REPO="$(git -C "$HERE" rev-parse --show-toplevel 2>/dev/null)" || GIT_REPO=""
fi
for c in tar gzip sha256sum readelf grep awk sort find od; do
  command -v "$c" >/dev/null 2>&1 || { printf 'check-release: %s is required\n' "$c" >&2; exit 2; }
done

FAILS=0
WARNS=0
fail() { printf 'FAIL: %s\n' "$*"; FAILS=$((FAILS + 1)); }
warn() { printf 'warn: %s\n' "$*"; WARNS=$((WARNS + 1)); }
ok() { printf 'ok:   %s\n' "$*"; }
ver_le() { [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -1)" = "$1" ]; }

if [ -z "$VERSION" ]; then
  # shellcheck disable=SC2012
  VERSION="$(cd "$DIR" && ls bathysphere-*-x86_64.tar.gz 2>/dev/null | sed -n 's/^bathysphere-\(.*\)-x86_64\.tar\.gz$/\1/p')"
  [ "$(printf '%s\n' "$VERSION" | grep -c .)" = 1 ] || { echo "check-release: cannot tell the version; pass --version" >&2; exit 2; }
fi
NAME="bathysphere-$VERSION"
TOP="$NAME-x86_64"
BIN="$DIR/$TOP.tar.gz"
SRCT="$DIR/$NAME-src.tar.gz"
echo "Checking $NAME in $DIR (glibc ceiling $CEILING)"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/bathys-check-XXXXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# --- files and SHA256SUMS ----------------------------------------------------------------------
for f in "$BIN" "$SRCT" "$DIR/SHA256SUMS"; do
  [ -f "$f" ] || { fail "missing $(basename "$f")"; }
done
[ "$FAILS" -eq 0 ] || { echo "$FAILS failure(s)"; exit 1; }
if awk -v a="$TOP.tar.gz" -v b="$NAME-src.tar.gz" '
    !/^[0-9a-f]{64}  [^ ]+$/ { bad = 1 } { n[$2]++ } END { exit !(!bad && NR == 2 && n[a] == 1 && n[b] == 1) }' "$DIR/SHA256SUMS"; then
  if (cd "$DIR" && sha256sum --check --strict --quiet SHA256SUMS); then ok "SHA256SUMS verifies both tarballs"; else fail "SHA256SUMS does not verify"; fi
else
  fail "SHA256SUMS must hold exactly one sha256sum line for each of the two tarballs"
fi
gzip -t "$BIN" 2>/dev/null || fail "$TOP.tar.gz is not a valid gzip file"
gzip -t "$SRCT" 2>/dev/null || fail "$NAME-src.tar.gz is not a valid gzip file"
[ "$FAILS" -eq 0 ] || { echo "$FAILS failure(s)"; exit 1; }

# --- tar listings: types, paths, owners, times -------------------------------------------------
# listing <tarball> <top dir> <file>: one line per entry, "mode owner size mtime path".
listing() {
  tar --numeric-owner --full-time -tvf "$1" >"$3.raw"
  awk '{ printf "%s %s %s %s_%s ", $1, $2, $3, $4, $5; for (i = 6; i <= NF; i++) printf "%s%s", $i, (i < NF ? " " : "\n") }' "$3.raw" >"$3"
}
check_paths() { # <listing> <top> <label>
  local bad
  bad="$(awk -v top="$2" '
    { mode = $1; path = substr($0, index($0, $5)) }
    substr(mode, 1, 1) != "-" && substr(mode, 1, 1) != "d" { print "not a file or directory: " path; next }
    path ~ /^\// || ("/" path "/") ~ /\/\.\.?\// { print "absolute or dot path: " path; next }
    path != top && path != top "/" && index(path, top "/") != 1 { print "outside " top "/: " path }' "$1")"
  if [ -n "$bad" ]; then fail "$3: $(printf '%s\n' "$bad" | head -5 | paste -sd ';' -)"; else ok "$3: only files and directories, all under $2/"; fi
}
listing "$BIN" "$TOP" "$TMP/bin.lst"
listing "$SRCT" "$NAME" "$TMP/src.lst"
check_paths "$TMP/bin.lst" "$TOP" "$TOP.tar.gz"
check_paths "$TMP/src.lst" "$NAME" "$NAME-src.tar.gz"
if awk '$2 != "0/0" { exit 1 }' "$TMP/bin.lst"; then ok "binary tarball: owner and group 0"; else fail "binary tarball: an entry is not owned by 0/0"; fi
mtimes="$(awk '{ print $4 }' "$TMP/bin.lst" | sort -u)"
src_mtime="$(awk '{ print $4 }' "$TMP/src.lst" | sort -u | tail -1)"
if [ "$(printf '%s\n' "$mtimes" | grep -c .)" = 1 ] && [ "$mtimes" = "$src_mtime" ]; then
  ok "binary tarball: every mtime is the commit time ($mtimes UTC)"
else
  fail "binary tarball: mtimes are not all the commit time ($src_mtime): $(printf '%s ' "$mtimes")"
fi
if awk '{ print $1 }' "$TMP/bin.lst" | grep -qvE '^(-rw-r--r--|-rwxr-xr-x|drwxr-xr-x)$'; then
  fail "binary tarball: modes other than 0644, 0755 files and 0755 directories: $(awk '$1 !~ /^(-rw-r--r--|-rwxr-xr-x|drwxr-xr-x)$/ { print $1, $5 }' "$TMP/bin.lst" | head -3 | paste -sd ';' -)"
else
  ok "binary tarball: modes are 0644 or 0755"
fi
if grep -q " $NAME/Cargo.lock\$" "$TMP/src.lst" && grep -q " $NAME/Cargo.toml\$" "$TMP/src.lst" &&
  grep -q " $NAME/package-lock.json\$" "$TMP/src.lst"; then
  ok "source tarball: $NAME/ with Cargo.toml, Cargo.lock and package-lock.json"
else
  fail "source tarball: no $NAME/Cargo.toml, Cargo.lock or package-lock.json"
fi
# git archive puts the commit id in the tar's pax global header ("52 comment=<id>").
SRC_COMMIT="$( (gzip -dc "$SRCT" 2>/dev/null || true) | head -c 1024 | tr '\0' '\n' |
  awk 'NR == 1 && $0 != "pax_global_header" { exit } /^52 comment=[0-9a-f]+$/ { sub(/^52 comment=/, ""); print; exit }')" || true
if [[ "$SRC_COMMIT" =~ ^[0-9a-f]{40}$ ]]; then
  ok "source tarball: git archive of commit $SRC_COMMIT"
else
  fail "source tarball: no commit id in its header (not made by git archive)"
  SRC_COMMIT=""
fi
[ "$FAILS" -eq 0 ] || { echo "$FAILS failure(s); not unpacking"; exit 1; }

# --- unpack ---------------------------------------------------------------------------------------
mkdir "$TMP/bin" "$TMP/src"
tar --no-same-owner -xzf "$BIN" -C "$TMP/bin"
tar --no-same-owner -xzf "$SRCT" -C "$TMP/src"
R="$TMP/bin/$TOP"
S="$TMP/src/$NAME"
mode_of() { awk -v p="$TOP/$1" 'substr($0, index($0, $5)) == p { print $1 }' "$TMP/bin.lst"; }

# --- source tarball = git archive of its commit -------------------------------------------------
# The same bytes as `git archive` of the commit, or (with another git version) the same entries,
# modes, times and contents. Needs git and a repository that holds the commit.
if ! command -v git >/dev/null 2>&1 || [ -z "$GIT_REPO" ]; then
  why="no git repository to compare with (pass --repo)"
elif ! git -C "$GIT_REPO" cat-file -e "$SRC_COMMIT^{commit}" 2>/dev/null; then
  why="commit $SRC_COMMIT is not in $GIT_REPO"
else
  why=""
  git -C "$GIT_REPO" archive --format=tar --prefix="$NAME/" "$SRC_COMMIT" >"$TMP/git.tar"
  if gzip -dc "$SRCT" | cmp -s - "$TMP/git.tar"; then
    ok "source tarball: identical to git archive of $SRC_COMMIT"
  else
    listing "$TMP/git.tar" "$NAME" "$TMP/git.lst"
    mkdir "$TMP/git"
    tar --no-same-owner -xf "$TMP/git.tar" -C "$TMP/git"
    d="$(diff "$TMP/src.lst" "$TMP/git.lst" | grep '^[<>]' | head -3 | paste -sd ' ' -)" || true
    [ -n "$d" ] || d="$(diff -rq --no-dereference "$TMP/src/$NAME" "$TMP/git/$NAME" 2>&1 | head -3 | sed "s|$TMP/||g" | paste -sd ' ' -)" || true
    if [ -z "$d" ]; then
      ok "source tarball: same entries and contents as git archive of $SRC_COMMIT (other tar bytes: another git version)"
    else
      fail "source tarball differs from git archive of $SRC_COMMIT: $d"
    fi
    rm -rf "$TMP/git"
  fi
  rm -f "$TMP/git.tar"
fi
if [ -n "$why" ] && [ -n "$SRC_COMMIT" ]; then
  if [ $PUBLISH -eq 1 ]; then fail "source tarball not compared with git: $why"; else warn "source tarball not compared with git: $why"; fi
fi

# The binaries carry the commit they were built from (BATHYS_COMMIT): bathys-doctor puts its first
# 12 hex digits in every report as kit.commit, and it must be the source tarball's. The compiler
# may split so short a string, so it is read from a real report: bin/bathys doctor --profile v1
# --report, as a tester runs it, in an empty home folder. That also shows the report step works.
if [ -n "$SRC_COMMIT" ]; then
  dh="$TMP/doctor"
  mkdir -p "$dh/home/run"
  root=()
  [ "$(id -u)" != 0 ] || root=(--allow-root)
  if (cd "$dh" && env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_STATE_HOME -u XDG_CACHE_HOME -u BATHYS_HOME \
    -u BATHYS_PREFIX HOME="$dh/home" XDG_RUNTIME_DIR="$dh/home/run" "$R/bin/bathys" --json --yes "${root[@]}" \
    doctor --profile v1 --report) >"$dh/out" 2>&1; then
    rep="$(find "$dh/home" -name 'bathys-report-*.tar.gz' | sed -n 1p)"
    kc="$( (tar -xzOf "$rep" --wildcards '*/report.json' 2>/dev/null || true) | tr -d ' \n' |
      grep -o '"kit":{[^}]*}' | grep -o '"commit":"[0-9a-f]*"' | cut -d'"' -f4)" || true
    if [ "$kc" = "${SRC_COMMIT:0:12}" ]; then
      ok "bin/bathys doctor --report names commit $kc, the source tarball's"
    else
      fail "bin/bathys doctor --report names commit '${kc:-none}', not ${SRC_COMMIT:0:12} of the source tarball (built from another commit, or without BATHYS_COMMIT)"
    fi
  elif [ "$(uname -m)" = x86_64 ]; then
    fail "bin/bathys doctor --profile v1 --report failed: $(tail -1 "$dh/out")"
  else
    warn "bin/bathys cannot run on this $(uname -m) machine: its commit and the report step are not checked"
  fi
  rm -rf "$dh"
fi

# --- layout -------------------------------------------------------------------------------------
# A dirty build (SOURCE-NOTE) holds files that need not match the source tarball.
DIRTY=0
[ -f "$R/SOURCE-NOTE" ] && DIRTY=1
need_file() { # <path> <mode string>
  local m
  m="$(mode_of "$1")"
  if [ -z "$m" ]; then fail "missing $1"; elif [ "$m" != "$2" ]; then fail "$1 has mode $m, want $2"; fi
}
for f in install.sh uninstall.sh bathys-verify-clean install-helper.sh uninstall-helper.sh bin/bathys bin/bathys-hostd \
  bin/bathys-sandbox bin/bathys-overlay bin/bathys-helper; do
  need_file "$f" -rwxr-xr-x
done
for f in README.txt VERSION PAYLOAD.sha256 share/bathysphere/runtime.wasm share/bathysphere/media.wasm \
  share/bathysphere/web/index.html share/bathysphere/shim/shim.js share/bathysphere/shim/shim-l3.js \
  share/bathysphere/shim/shim-store.js \
  LICENSES/THIRD-PARTY-NOTICES.txt; do
  need_file "$f" -rw-r--r--
done
[ "$(mode_of share/bathysphere/l3/)" = drwxr-xr-x ] || [ "$(mode_of share/bathysphere/l3)" = drwxr-xr-x ] || fail "missing share/bathysphere/l3/"
if [ "$(cat "$R/VERSION" 2>/dev/null)" != "$VERSION" ] || [ "$(wc -l <"$R/VERSION")" != 1 ]; then fail "VERSION is not the single line $VERSION"; fi
only() { # <dir> <label> <allowed names...>: the directory holds nothing else
  local d="$1" label="$2" n extra=""
  shift 2
  [ -d "$R/$d" ] || return 0
  for n in $(cd "$R/$d" && ls -A); do
    case " $* " in *" $n "*) ;; *) extra="$extra $n" ;; esac
  done
  [ -z "$extra" ] || fail "$label holds unexpected entries:$extra"
}
only bin "bin/" bathys bathys-hostd bathys-sandbox bathys-overlay bathys-helper
only share "share/" bathysphere
only share/bathysphere "share/bathysphere/" runtime.wasm media.wasm web shim l3 python decky media-groups.json root.json
only share/bathysphere/shim "share/bathysphere/shim/" shim.js shim-l3.js shim-store.js
# The pinned Python (SPEC §5.5): the interpreter python/bin/python3.N, its stdlib
# python/lib/python3N.zip and the empty python/lib/python3.N/lib-dynload/, nothing else; and the
# Decky bridge in decky/, compiled for that Python.
PY=""
pybin="$(cd "$R/share/bathysphere/python/bin" 2>/dev/null && ls -A)" || true
if [[ "$pybin" =~ ^python3\.([0-9]+)$ ]]; then
  n="${BASH_REMATCH[1]}"
  PY="share/bathysphere/python/bin/$pybin"
  need_file "$PY" -rwxr-xr-x
  need_file "share/bathysphere/python/lib/python3$n.zip" -rw-r--r--
  only share/bathysphere/python "share/bathysphere/python/" bin lib
  only share/bathysphere/python/lib "share/bathysphere/python/lib/" "python3$n.zip" "python3.$n"
  only "share/bathysphere/python/lib/python3.$n" "share/bathysphere/python/lib/python3.$n/" lib-dynload
  only "share/bathysphere/python/lib/python3.$n/lib-dynload" "share/bathysphere/python/lib/python3.$n/lib-dynload/"
  [ -d "$R/share/bathysphere/python/lib/python3.$n/lib-dynload" ] || fail "missing share/bathysphere/python/lib/python3.$n/lib-dynload/"
  need_file "share/bathysphere/decky/__pycache__/decky.cpython-3$n.pyc" -rw-r--r--
else
  fail "share/bathysphere/python/bin/ must hold one python3.N, not '$pybin'"
fi
need_file share/bathysphere/decky/bridge.py -rw-r--r--
# L3 anchor packs (SPEC §7.3): exactly steamui-webpack.json and steamui-vite.json, each a
# bathysphere.l3-anchors/1 pack whose id is its file name, the same bytes as
# packages/shim-l3/anchors/{webpack,vite}.json in the source tarball. Without them L3 (the
# game-page section and the Quick Access tab) never starts.
only share/bathysphere/l3 "share/bathysphere/l3/" steamui-webpack.json steamui-vite.json
for era in webpack vite; do
  f="share/bathysphere/l3/steamui-$era.json"
  if [ ! -f "$R/$f" ] || [ -L "$R/$f" ]; then
    fail "missing $f (the $era anchor pack): L3 would never start on $era Steam builds"
    continue
  fi
  need_file "$f" -rw-r--r--
  { grep -Eq '"schema": *"bathysphere\.l3-anchors/1"' "$R/$f" && grep -Eq '"id": *"steamui-'"$era"'"' "$R/$f" &&
    grep -Eq '"bundler": *"'"$era"'"' "$R/$f"; } || fail "$f is not the bathysphere.l3-anchors/1 pack steamui-$era for $era builds"
  if [ ! -f "$S/packages/shim-l3/anchors/$era.json" ]; then
    fail "$f: the source tarball has no packages/shim-l3/anchors/$era.json to compare with"
  elif ! cmp -s "$R/$f" "$S/packages/shim-l3/anchors/$era.json"; then
    if [ $DIRTY -eq 1 ]; then warn "$f differs from packages/shim-l3/anchors/$era.json in the source tarball (dirty build)"; else fail "$f differs from packages/shim-l3/anchors/$era.json in the source tarball"; fi
  else
    ok "$f: the $era anchor pack, as in the source tarball"
  fi
done
[ -f "$R/share/bathysphere/media-groups.json" ] && { grep -q '"bathysphere.media-groups/1"' "$R/share/bathysphere/media-groups.json" || fail "media-groups.json has the wrong schema"; }
# LICENSES/: the repository's LICENSES/*.txt (from the src tarball) and THIRD-PARTY-NOTICES.txt.
want_lic="$( (cd "$S/LICENSES" && ls -- *.txt; echo THIRD-PARTY-NOTICES.txt) | sort -u | paste -sd ' ' -)" || true
have_lic="$( (cd "$R/LICENSES" && ls -A) | sort | paste -sd ' ' -)" || true
if [ "$want_lic" = "$have_lic" ]; then ok "LICENSES/: $have_lic"; else fail "LICENSES/ holds '$have_lic', want '$want_lic'"; fi
for f in "$S"/LICENSES/*.txt; do cmp -s "$f" "$R/LICENSES/$(basename "$f")" || fail "LICENSES/$(basename "$f") differs from the source"; done
for f in bin/bathys bin/bathys-hostd bin/bathys-sandbox bin/bathys-overlay bin/bathys-helper; do
  [ "$(od -An -tx1 -N4 "$R/$f" 2>/dev/null | tr -d ' ')" = 7f454c46 ] || fail "$f is not an ELF file"
done
for f in runtime.wasm media.wasm; do
  [ "$(od -An -tx1 -N8 "$R/share/bathysphere/$f" 2>/dev/null | tr -d ' ')" = 0061736d01000000 ] || fail "share/bathysphere/$f is not a wasm module"
done
[ "$(grep -c '__BATHYS_SHIM_BINDING__' "$R/share/bathysphere/shim/shim.js")" = 1 ] || fail "shim.js does not carry its binding placeholder exactly once"
# shim-l3.js carries no placeholder: hostd evaluates it to its start function and starts it through
# the shim's handler (SPEC §7.1), the boot object passed as a value.
! grep -q '__BATHYS_' "$R/share/bathysphere/shim/shim-l3.js" || fail "shim-l3.js carries a placeholder (an old bundle: hostd starts shim-l3 through the shim's handler)"

# The installer's files (dist-files): present, and the same as in the source tarball.
[ -n "$DIST_FILES" ] || DIST_FILES="$S/installer/dist-files"
declare -A listed=()
if [ -f "$DIST_FILES" ]; then
  while IFS= read -r line || [ -n "$line" ]; do
    line="${line%$'\r'}"
    case "$line" in '' | '#'*) continue ;; esac
    listed[$line]=1
    if [ ! -f "$R/$line" ]; then
      fail "dist-files lists $line, which is not in the tarball"
    elif [ -f "$S/installer/$line" ]; then
      cmp -s "$R/$line" "$S/installer/$line" ||
        if [ $DIRTY -eq 1 ]; then warn "$line differs from installer/$line in the source tarball (dirty build)"; else fail "$line differs from installer/$line in the source tarball"; fi
    elif [ $DIRTY -eq 1 ]; then
      warn "$line is not in the source tarball (dirty build)"
    else
      fail "$line is not in the source tarball's installer/"
    fi
  done <"$DIST_FILES"
  for f in install.sh uninstall.sh bathys-verify-clean install-helper.sh uninstall-helper.sh README.txt; do
    [ -n "${listed[$f]+x}" ] || fail "dist-files does not list $f"
  done
  # Nothing else in the tarball: the generated files plus what dist-files lists.
  extra="$(cd "$R" && find . -type f | sed 's|^\./||' | sort | while IFS= read -r f; do
    case "$f" in VERSION | PAYLOAD.sha256 | SOURCE-NOTE | bin/* | share/* | LICENSES/*) continue ;; esac
    [ -n "${listed[$f]+x}" ] || printf '%s ' "$f"
  done)"
  if [ -z "$extra" ]; then ok "installer files: exactly what dist-files lists"; else fail "files neither generated nor in dist-files: $extra"; fi
else
  warn "no dist-files (not in the source tarball and not given): installer files not checked"
fi

# --- PAYLOAD.sha256 -----------------------------------------------------------------------------
P="$R/PAYLOAD.sha256"
if [ -f "$P" ]; then
  if grep -qvE '^[0-9a-f]{64}  [A-Za-z0-9._][A-Za-z0-9._/+-]*$' "$P" || grep -qE '  (.*/)?\.\.?(/|$)' "$P"; then
    fail "PAYLOAD.sha256 has a line that is not '<sha256>  <relative path>'"
  fi
  cut -c67- "$P" >"$TMP/payload.names"
  sort -c "$TMP/payload.names" 2>/dev/null || fail "PAYLOAD.sha256 is not sorted by path"
  (cd "$R" && find . -type f ! -path ./PAYLOAD.sha256 | sed 's|^\./||' | sort) >"$TMP/payload.files"
  cmp -s "$TMP/payload.names" "$TMP/payload.files" || fail "PAYLOAD.sha256 does not list exactly the regular files (except itself): $(diff "$TMP/payload.names" "$TMP/payload.files" | grep '^[<>]' | head -3 | paste -sd ' ' -)"
  if (cd "$R" && sha256sum --check --strict --quiet PAYLOAD.sha256); then ok "PAYLOAD.sha256 verifies $(wc -l <"$P") files"; else fail "PAYLOAD.sha256 does not verify"; fi
fi

# --- binaries -----------------------------------------------------------------------------------
for b in bathys bathys-hostd bathys-sandbox; do
  f="$R/bin/$b"
  [ -f "$f" ] || continue
  h="$(readelf -hW "$f" 2>/dev/null)" || true
  if ! grep -q 'Class:.*ELF64' <<<"$h" || ! grep -q 'Machine:.*X86-64' <<<"$h"; then fail "bin/$b is not an x86-64 ELF64 file"; fi
  if readelf -lW "$f" | grep -q 'INTERP'; then fail "bin/$b has a PT_INTERP (not static)"; fi
  needed="$(readelf -dW "$f" 2>/dev/null | awk '/\(NEEDED\)/ { print $NF }' | tr -d '[]' | paste -sd ' ' -)"
  if [ -n "$needed" ]; then fail "bin/$b needs shared libraries: $needed"; else ok "bin/$b is static (no PT_INTERP, no NEEDED)"; fi
done
# A glibc ELF file: a program (in a bin/ folder) has glibc's loader as its interpreter and a library
# none; it needs only the libraries named after its path and no GLIBC_ version above the ceiling.
# The root helper links Linux-PAM 1.4 or later (SPEC §2), so no LIBPAM_ version above 1.4 either.
gnu_elf() { # <path in the release> <allowed NEEDED...>
  local rel="$1" f="$R/$1" interp needed bad="" l vers top pam
  shift
  interp="$(readelf -lW "$f" | sed -n 's/.*Requesting program interpreter: \(.*\)]/\1/p')" || true
  case "$rel" in
    bin/* | */bin/*) [ "$interp" = /lib64/ld-linux-x86-64.so.2 ] || fail "$rel's interpreter is '$interp', want /lib64/ld-linux-x86-64.so.2" ;;
    *) [ -z "$interp" ] || fail "$rel is a program outside a bin/ folder (interpreter $interp)" ;;
  esac
  needed="$(readelf -dW "$f" | awk '/\(NEEDED\)/ { print $NF }' | tr -d '[]' | sort | paste -sd ' ' -)"
  for l in $needed; do
    case " $* " in *" $l "*) ;; *) bad="$bad $l" ;; esac
  done
  if [ -z "$bad" ]; then ok "$rel needs only: $needed"; else fail "$rel needs libraries outside the allowed set:$bad"; fi
  vers="$(readelf -VW "$f" | grep -oE 'Name: GLIBC_[0-9A-Z_.]+' | sed 's/Name: GLIBC_//' | sort -u)" || true
  if grep -qv '^[0-9.]*$' <<<"$vers"; then fail "$rel needs GLIBC_$(grep -v '^[0-9.]*$' <<<"$vers" | head -1)"; fi
  top="$(grep '^[0-9.]*$' <<<"$vers" | sort -V | tail -1)" || true
  if [ -z "$top" ]; then
    fail "$rel has no GLIBC_ version needs (not a glibc binary?)"
  elif ver_le "$top" "$CEILING"; then
    ok "$rel needs at most GLIBC_$top (ceiling $CEILING)"
  else
    fail "$rel needs GLIBC_$top, above the ceiling $CEILING: $(readelf -W --dyn-syms "$f" | grep -oE '[A-Za-z0-9_]+@GLIBC_[0-9.]+' | awk -F@GLIBC_ -v c="$CEILING" '{ print $2, $1 }' | sort -V | tail -3 | paste -sd ';' -)"
  fi
  pam="$(readelf -VW "$f" | grep -oE 'Name: LIBPAM_[0-9.]+' | sed 's/Name: LIBPAM_//' | sort -V | tail -1)" || true
  if [ -n "$pam" ] && ! ver_le "$pam" 1.4; then fail "$rel needs LIBPAM_$pam, but it must run with Linux-PAM 1.4"; fi
}
# Home and the overlay also load the device's libudev, the root helper its Linux-PAM.
for bl in bathys-overlay:libudev.so.1 bathys-helper:libpam.so.0; do
  [ ! -f "$R/bin/${bl%:*}" ] ||
    gnu_elf "bin/${bl%:*}" "${bl#*:}" libc.so.6 libm.so.6 libgcc_s.so.1 ld-linux-x86-64.so.2 libdl.so.2 libpthread.so.0 librt.so.1
done
# Every ELF file of the pinned Python, against glibc's own libraries only.
PYELF="$(cd "$R" && find share/bathysphere/python -type f 2>/dev/null | sort | while IFS= read -r f; do
  [ "$(od -An -tx1 -N4 "$f" | tr -d ' ')" != 7f454c46 ] || printf '%s\n' "$f"
done)" || true
[ -z "$PY" ] || grep -qxF "$PY" <<<"$PYELF" || fail "$PY is not an ELF file"
for f in $PYELF; do
  gnu_elf "$f" libc.so.6 libm.so.6 ld-linux-x86-64.so.2 libdl.so.2 libpthread.so.0 librt.so.1 libutil.so.1
done
# The string checks below read raw bytes, so no section may be compressed (SHF_COMPRESSED, flag
# C in readelf, or the old GNU .zdebug_* sections): a build path in it would not be seen.
for b in bin/bathys bin/bathys-hostd bin/bathys-sandbox bin/bathys-overlay bin/bathys-helper $PYELF; do
  f="$R/$b"
  [ -f "$f" ] || continue
  z="$(readelf -SW "$f" 2>/dev/null | sed -nE 's/^ *\[ *[0-9]+\] *//p' |
    awk '(NF == 10 && $7 ~ /C/) || $1 ~ /^\.zdebug/ { print $1 }' | paste -sd ' ' -)" || true
  if [ -n "$z" ]; then fail "$b has compressed sections, which the string checks cannot read: $z"; fi
done
# The interpreter runs from wherever the release is: without a warning, with every sys.path entry
# inside python/, the modules backends need built in, and its stdlib zip stored, not compressed
# (the string checks below read raw bytes).
if [ -n "$PY" ]; then
  if (cd / && env -i "$R/$PY" -I -S -c '
import sys, zipfile, ctypes, sqlite3, ssl, hashlib, zlib, bz2, lzma, decimal
assert all(p.startswith(sys.prefix + "/") for p in sys.path), sys.path
assert all(i.compress_type == zipfile.ZIP_STORED for i in zipfile.ZipFile(sys.path[0]).infolist()), "a compressed zip"
print(sys.version.split()[0])') >"$TMP/py.out" 2>"$TMP/py.err" && [ ! -s "$TMP/py.err" ]; then
    ok "$PY $(cat "$TMP/py.out") runs from the release with ctypes, sqlite3, ssl, hashlib, zlib, bz2, lzma and decimal, its stdlib a stored zip"
  elif [ "$(uname -m)" = x86_64 ]; then
    fail "$PY does not run as it must from the release: $(cat "$TMP/py.err" "$TMP/py.out" | tail -3 | paste -sd ' ' -)"
  else
    warn "$PY cannot run on this $(uname -m) machine: not tried"
  fi
fi

# --- strings: build-machine paths and personal data -------------------------------------------
# Every occurrence of a forbidden string fails, except code literals listed in the reviewed
# strings-allowlist.txt with their exact count per file (the doctor's redaction patterns contain
# "/home/", Steam's own path ~/.steam/root/ contains "/root/"). A changed count fails too, so a
# new occurrence is always looked at.
declare -A allow_count=()
if [ -f "$STRINGS_ALLOW" ]; then
  while read -r a_file a_count a_str; do
    case "$a_file" in '' | '#'*) continue ;; esac
    if ! [[ "$a_count" =~ ^[0-9]+$ ]] || [ -z "$a_str" ]; then fail "$STRINGS_ALLOW: bad line: $a_file $a_count $a_str"; continue; fi
    allow_count["$a_file"$'\t'"$a_str"]="$a_count"
  done < <(sed 's/[[:space:]]#.*$//' "$STRINGS_ALLOW")
fi
found=0
declare -A seen_forbid=()
for s in "${FORBID[@]}"; do
  [ -z "${seen_forbid["$s"]+x}" ] || continue
  seen_forbid["$s"]=1
  hits="$(cd "$R" && grep -rlaF -- "$s" . | sed 's|^\./||' | sort)" || true
  for h in $hits; do
    n="$(grep -aoF -- "$s" "$R/$h" | wc -l)"
    want="${allow_count["$h"$'\t'"$s"]-}"
    if [ -n "$want" ] && [ "$n" = "$want" ]; then
      ok "'$s' occurs $n time(s) in $h, as reviewed (strings-allowlist.txt)"
      continue
    fi
    found=1
    if [ -n "$want" ]; then fail "'$s' occurs $n time(s) in $h; strings-allowlist.txt allows $want"; else fail "'$s' occurs in $h"; fi
    grep -aoE ".{0,40}$(printf '%s' "$s" | sed 's/[][\.*^$+?(){}|/]/\\&/g').{0,40}" "$R/$h" | tr -c '[:print:]\n' '.' | head -5 | sed 's/^/      /'
  done
done
for k in "${!allow_count[@]}"; do
  f="${k%%$'\t'*}"; s="${k#*$'\t'}"
  if [ ! -f "$R/$f" ] || ! grep -qaF -- "$s" "$R/$f"; then warn "strings-allowlist.txt: '$s' no longer occurs in $f (remove the entry)"; fi
done
[ $found -eq 0 ] && ok "no shipped file contains ${FORBID[*]} (apart from reviewed code literals)"

# --- third-party notices cover every shipped crate ----------------------------------------------
N="$R/LICENSES/THIRD-PARTY-NOTICES.txt"
if [ -f "$N" ]; then
  grep -oE '^Rust crate: [^ ]+ [^ ]+' "$N" | sed 's/^Rust crate: //' | sort -u >"$TMP/notice.crates"
  # Crates whose source paths (panic locations) are in the compiled files.
  for f in bin/bathys bin/bathys-hostd bin/bathys-sandbox bin/bathys-overlay bin/bathys-helper share/bathysphere/runtime.wasm share/bathysphere/media.wasm; do
    [ -f "$R/$f" ] && grep -aoE '/cargo/registry/src/[^/]+/[A-Za-z0-9_.+-]+/' "$R/$f" | cut -d/ -f6
  done | sort -u | sed -nE 's/^(.+)-([0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]*)?)$/\1 \2/p' >"$TMP/shipped.crates"
  missing="$(comm -13 "$TMP/notice.crates" "$TMP/shipped.crates" | paste -sd ',' -)"
  if [ -n "$missing" ]; then
    fail "THIRD-PARTY-NOTICES.txt misses crates found in the binaries: $missing"
  else
    ok "THIRD-PARTY-NOTICES.txt lists all $(wc -l <"$TMP/shipped.crates") crates found in the binaries ($(wc -l <"$TMP/notice.crates") listed)"
  fi
  if grep -aqE '/cargo/git/checkouts/' "$R"/bin/* "$R"/share/bathysphere/*.wasm; then warn "a binary contains code from a git dependency; check that the notices list it"; fi
  grep -q '^Library: Rust standard library' "$N" || fail "THIRD-PARTY-NOTICES.txt does not cover the Rust standard library"
  grep -q '^Library: musl libc' "$N" || fail "THIRD-PARTY-NOTICES.txt does not cover musl libc"
  grep -q '^Library: wasi-libc' "$N" || fail "THIRD-PARTY-NOTICES.txt does not cover wasi-libc"
  grep -q '^npm package: ' "$N" || fail "THIRD-PARTY-NOTICES.txt lists no npm package"
  # CPython and every library python-sources.tsv (in the source tarball) pins.
  if [ -f "$S/installer/release/python-sources.tsv" ]; then
    while read -r name ver _; do
      case "$name" in '' | '#'*) continue ;; esac
      grep -qx "Library: $name $ver" "$N" || fail "THIRD-PARTY-NOTICES.txt does not cover $name $ver (python-sources.tsv)"
    done <"$S/installer/release/python-sources.tsv"
  elif [ $DIRTY -eq 1 ]; then
    warn "no installer/release/python-sources.tsv in the source tarball (dirty build): the Python's notices are not checked"
  else
    fail "no installer/release/python-sources.tsv in the source tarball"
  fi
fi

# --- result ---------------------------------------------------------------------------------------
# A test build from a dirty tree carries a SOURCE-NOTE and a version ending in -dirty; one
# without the other could pass for a release.
case "$VERSION" in *-dirty) named_dirty=1 ;; *) named_dirty=0 ;; esac
if [ $DIRTY -eq 1 ] && [ $named_dirty -eq 0 ]; then
  fail "SOURCE-NOTE says this is a test build from a dirty tree, but the version $VERSION does not end in -dirty"
elif [ $DIRTY -eq 0 ] && [ $named_dirty -eq 1 ]; then
  fail "the version $VERSION ends in -dirty, but there is no SOURCE-NOTE"
fi
if [ $DIRTY -eq 1 ]; then
  if [ $PUBLISH -eq 1 ]; then fail "SOURCE-NOTE: built from a dirty tree; not publishable"; else warn "SOURCE-NOTE: built from a dirty tree; do not publish"; fi
fi
du_bin="$(du -k "$BIN" | cut -f1)"
du_src="$(du -k "$SRCT" | cut -f1)"
echo "sizes: $TOP.tar.gz ${du_bin} KiB, $NAME-src.tar.gz ${du_src} KiB, unpacked $(du -sk "$R" | cut -f1) KiB"
if [ "$FAILS" -gt 0 ]; then
  echo "RESULT: $FAILS check(s) failed, $WARNS warning(s)"
  exit 1
fi
echo "RESULT: all checks passed, $WARNS warning(s)$( [ $DIRTY -eq 1 ] && echo ' (TEST BUILD from a dirty tree: do not publish)')"
