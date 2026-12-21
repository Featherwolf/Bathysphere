#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# build-release.sh: builds a Bathysphere pre-release (SPEC §9.4) on a maintainer machine or in CI.
# Not for the device. See installer/release/README.md for the release contract and how to cut a
# pre-release.
#
#   build-release.sh [--version VER] [--out DIR] [--allow-dirty] [--skip-build]
#                    [--installer-dir DIR] [--help]
#
# Writes into DIR (default <repo>/out/release):
#   bathysphere-<ver>-x86_64.tar.gz   install.sh, uninstall.sh, bin/, share/, LICENSES/, ...
#   bathysphere-<ver>-src.tar.gz      git archive of HEAD, top directory bathysphere-<ver>/
#   SHA256SUMS                        sha256sum lines for both tarballs
#   build-info.txt                    toolchain and settings of the build (not a release file;
#                                     its text goes into the pre-release description)
# A --allow-dirty build is a test build: its version always ends in -dirty.
#
# Everything is built from a staged copy of the source (the src tarball itself for a clean tree,
# the working tree's tracked and untracked, not ignored, files with --allow-dirty), so the
# binaries come from exactly what is staged and nothing is written into the repository. The
# cargo target directory is $CARGO_TARGET_DIR, else <repo>/target/release-tarball; the staged
# source and the built artifacts live in <target dir>/bathys-release/. The binaries carry the
# first 12 hex digits of the commit (BATHYS_COMMIT, shown in doctor reports).
#
# Environment: CARGO_TARGET_DIR (see above), BATHYS_RELEASE_NO_ZIG=1 (build bathys-overlay and
# bathys-helper against the host glibc even when cargo-zigbuild is installed),
# BATHYS_RELEASE_MIN_FREE_GB (default 6: refuse to build with less free disk space than this),
# BATHYS_RELEASE_CACHE (default ~/.cache/bathysphere-release: build-python.sh's downloads and built
# interpreters).

# The whole script is one compound command, so bash reads all of it before it runs anything and
# an edit to this file during a long build cannot change the running build.
{
set -euo pipefail
umask 022
export LC_ALL=C TZ=UTC

# The glibc ceiling for bathys-overlay and bathys-helper: the oldest glibc of a supported device,
# SteamOS 3.7.
# Valve's package mirror for SteamOS 3.7 (https://steamdeck-packages.steamos.cloud/archlinux-mirror/)
# has glibc 2.40+r16 in core-3.7 and 2.41+r47 in holo-3.7 (read from the core-3.7.db and
# holo-3.7.db repository databases on 2026-11-28). holo comes before core in SteamOS's pacman.conf,
# so devices run 2.41; the ceiling is the lower of the two so it holds either way. CachyOS is a
# rolling release with a newer glibc. README.md has the details.
GLIBC_CEILING=2.40
# The zig toolchain that links them, pinned like rustc (rust-toolchain.toml): zig links code of its
# own into both, and bathys-helper runs as root. README.md says how to install these versions.
CARGO_ZIGBUILD_VERSION=0.24.1
ZIG_VERSION=0.17.1

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

log() { printf '%s\n' "$*" >&2; }
step() { printf '\n== %s\n' "$*" >&2; }
die() {
  printf 'build-release: error: %s\n' "$*" >&2
  exit 1
}
need() {
  local c
  for c in "$@"; do command -v "$c" >/dev/null 2>&1 || die "$c is required but not installed"; done
}

# The comment block at the top of this file, from line 4 to the first line that is not a comment.
usage() { awk 'NR < 4 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "${BASH_SOURCE[0]}"; }

VERSION=""
OUT=""
ALLOW_DIRTY=0
SKIP_BUILD=0
INSTALLER_DIR=""
while [ $# -gt 0 ]; do
  case "$1" in
    --version) [ $# -ge 2 ] || die "--version needs a value"; VERSION="$2"; shift 2 ;;
    --out) [ $# -ge 2 ] || die "--out needs a value"; OUT="$2"; shift 2 ;;
    --allow-dirty) ALLOW_DIRTY=1; shift ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --installer-dir) [ $# -ge 2 ] || die "--installer-dir needs a value"; INSTALLER_DIR="$2"; shift 2 ;;
    -h | --help) usage; exit 0 ;;
    *) die "unknown argument: $1 (see --help)" ;;
  esac
done

need git cargo rustc node npm tar gzip sha256sum readelf find sort xargs df
tar --version 2>/dev/null | head -1 | grep -q 'GNU tar' || die "GNU tar is required"

REPO="$(git -C "$HERE" rev-parse --show-toplevel)"
{ [ -f "$REPO/Cargo.toml" ] && [ -f "$REPO/Cargo.lock" ]; } || die "$REPO is not the Bathysphere repository"

ws_version() {
  awk '
    /^\[/ { sect = $0 }
    sect == "[workspace.package]" && $1 == "version" {
      v = $0; sub(/^[^"]*"/, "", v); sub(/".*$/, "", v); print v; exit
    }' "$1"
}
WS_VERSION="$(ws_version "$REPO/Cargo.toml")"
[ -n "$WS_VERSION" ] || die "no version in [workspace.package] of Cargo.toml"
[ -n "$VERSION" ] || VERSION="$WS_VERSION"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "version $VERSION is not MAJOR.MINOR.PATCH[-PRE]"
case "$VERSION" in *-dirty) die "version $VERSION: the -dirty suffix is added by --allow-dirty, do not pass it" ;; esac
[ "$VERSION" = "$WS_VERSION" ] ||
  log "warning: --version $VERSION differs from the workspace version $WS_VERSION; the binaries report $WS_VERSION"

COMMIT="$(git -C "$REPO" rev-parse --verify "HEAD^{commit}")"
SHORT_COMMIT="${COMMIT:0:12}"
SDE="$(git -C "$REPO" log -1 --format=%ct "$COMMIT")"
export SOURCE_DATE_EPOCH="$SDE"

DIRTY_LIST="$(git -C "$REPO" status --porcelain=v1 --untracked-files=all)"
DIRTY=0
if [ -n "$DIRTY_LIST" ]; then
  DIRTY=1
  if [ "$ALLOW_DIRTY" -ne 1 ]; then
    printf '%s\n' "$DIRTY_LIST" | head -20 >&2
    die "the working tree has uncommitted changes; the source tarball must be the exact source. Commit them, or pass --allow-dirty for a test build that must not be published"
  fi
  # A test build must not look like a release: the file names, VERSION and the installer's
  # messages all say -dirty.
  VERSION="$VERSION-dirty"
fi

abspath() { mkdir -p "$1" && (cd "$1" && pwd); }
TARGET_DIR="$(abspath "${CARGO_TARGET_DIR:-$REPO/target/release-tarball}")"
export CARGO_TARGET_DIR="$TARGET_DIR"
WORK="$TARGET_DIR/bathys-release"
SRC="$WORK/src"
ARTS="$WORK/artifacts"
OUT="$(abspath "${OUT:-$REPO/out/release}")"
NEW="$OUT/.new"
mkdir -p "$WORK"
export BATHYS_RELEASE_CACHE="${BATHYS_RELEASE_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/bathysphere-release}"

NAME="bathysphere-$VERSION"
BIN_TOP="$NAME-x86_64"
BIN_TGZ="$BIN_TOP.tar.gz"
SRC_TGZ="$NAME-src.tar.gz"
# The staged source's name in the binaries. It uses the workspace version, so --version and
# -dirty only rename the files and do not change (or rebuild) the binaries.
REMAP_SRC="/build/bathysphere-$WS_VERSION"

step "Bathysphere $VERSION from $COMMIT ($( [ $DIRTY -eq 1 ] && echo 'DIRTY working tree' || echo clean))"
log "SOURCE_DATE_EPOCH=$SDE ($(date -u -d "@$SDE" '+%Y-%m-%d %H:%M:%S UTC'))"
log "target dir: $TARGET_DIR"
log "output:     $OUT"

rm -rf "$NEW"
mkdir -p "$NEW"
# On any failure, remove the half-made release so nothing that failed can be mistaken for one.
# shellcheck disable=SC2317 # called by the EXIT trap
on_exit() {
  local rc=$?
  if [ "$rc" -ne 0 ]; then
    rm -rf "$NEW"
    printf 'build-release: failed (exit %s); nothing new was written to %s\n' "$rc" "$OUT" >&2
  fi
}
trap on_exit EXIT

# --- source tarball ---------------------------------------------------------------------------
step "source tarball: git archive of HEAD"
git -C "$REPO" archive --format=tar --prefix="$NAME/" "$COMMIT" | gzip -n -9 >"$NEW/$SRC_TGZ"
[ $DIRTY -eq 1 ] && log "NOTE: the tree is dirty; $SRC_TGZ holds HEAD ($COMMIT), not the working tree the binaries come from"

# --- staged source ------------------------------------------------------------------------------
step "staging the source in $SRC"
rm -rf "$SRC.next"
mkdir -p "$SRC.next" "$SRC"
if [ $DIRTY -eq 0 ]; then
  tar -xzf "$NEW/$SRC_TGZ" -C "$SRC.next" --strip-components=1
else
  # Tracked and untracked files that are not ignored, as they are now (deleted files are skipped).
  (
    cd "$REPO"
    git ls-files -z --cached --others --exclude-standard |
      while IFS= read -r -d '' f; do { [ -e "$f" ] || [ -L "$f" ]; } && printf '%s\0' "$f"; done |
      tar --null --no-recursion -T - -cf -
  ) | tar -xf - -C "$SRC.next"
fi
# cargo decides what to rebuild from file times. A file whose content is unchanged since the last
# staging keeps its old time; every other file gets the current time (never the commit time,
# which can be older than the last build).
(
  cd "$SRC.next"
  find . -type f -print0 | while IFS= read -r -d '' f; do
    if [ -f "$SRC/$f" ] && cmp -s -- "$f" "$SRC/$f"; then touch -r "$SRC/$f" -- "$f"; else touch -- "$f"; fi
  done
)
rm -rf "$SRC"
mv "$SRC.next" "$SRC"
# A fingerprint of what the artifacts are built from: the whole staged source except the
# installer's own files, which are copied at assembly time. installer/release/ is included: it
# holds the build recipe (this script, artifacts.tsv) and the notices' inputs.
source_id() {
  (cd "$SRC" && find . -type f \( ! -path './installer/*' -o -path './installer/release/*' \) -print0 |
    sort -z | xargs -0 sha256sum) | sha256sum | cut -d' ' -f1
}
SOURCE_ID="$(source_id)"
log "source fingerprint: $SOURCE_ID"

CARGO_HOME_DIR="$(abspath "${CARGO_HOME:-$HOME/.cargo}")"
RUSTUP_HOME_DIR="${RUSTUP_HOME:-$HOME/.rustup}"
[ -d "$RUSTUP_HOME_DIR" ] && RUSTUP_HOME_DIR="$(cd "$RUSTUP_HOME_DIR" && pwd)"
GNU_TARGET=x86_64-unknown-linux-gnu
OVERLAY_MODE=host
zig_cmd() { if command -v zig >/dev/null 2>&1; then zig "$@"; else python3 -m ziglang "$@"; fi; }
if [ "${BATHYS_RELEASE_NO_ZIG:-0}" != 1 ] && command -v cargo-zigbuild >/dev/null 2>&1; then
  if (cd "$SRC" && cargo zigbuild --help >/dev/null 2>&1) && { command -v zig >/dev/null 2>&1 || python3 -c 'import ziglang' >/dev/null 2>&1; }; then
    OVERLAY_MODE=zig
  fi
fi

# --- build --------------------------------------------------------------------------------------
build_all() {
  local avail_kb min_gb
  min_gb="${BATHYS_RELEASE_MIN_FREE_GB:-6}"
  avail_kb="$(df -Pk "$TARGET_DIR" | awk 'NR == 2 { print $4 }')"
  [ "$avail_kb" -ge $((min_gb * 1024 * 1024)) ] ||
    die "only $((avail_kb / 1024 / 1024)) GB free on the target dir's disk; a release build needs at least $min_gb GB (BATHYS_RELEASE_MIN_FREE_GB)"
  if [ "$OVERLAY_MODE" = zig ]; then
    # Only the pinned versions, and cargo-zigbuild links with the zig checked here: on its own it
    # would take python3 -m ziglang before a zig on PATH.
    ZIG_EXE="$(zig_cmd env | sed -n 's/^ *\.zig_exe = "\(.*\)",$/\1/p')"
    local have
    have="cargo-zigbuild $(cargo-zigbuild --version | awk '{print $2}') and zig $("$ZIG_EXE" version)"
    [ "$have" = "cargo-zigbuild $CARGO_ZIGBUILD_VERSION and zig $ZIG_VERSION" ] ||
      die "$have are installed, but the release pins cargo-zigbuild $CARGO_ZIGBUILD_VERSION and zig $ZIG_VERSION: install those (README.md), or set BATHYS_RELEASE_NO_ZIG=1"
    export CARGO_ZIGBUILD_ZIG_COMMAND="$ZIG_EXE" CARGO_ZIGBUILD_ZIG_COMMAND_ARGS=
  fi

  # Every crate in Cargo.lock, first, so a network failure stops the build early: the notices'
  # cargo metadata reads them all offline, other platforms' crates and dev-dependencies too,
  # which the builds below do not fetch.
  step "cargo fetch"
  (cd "$SRC" && cargo fetch --locked)

  step "npm: install (npm ci) and build the web UI and the shims"
  (
    cd "$SRC"
    npm ci --ignore-scripts --no-audit --no-fund --prefer-offline --loglevel=error
    local w
    for w in packages/sdk packages/renderer packages/shim packages/shim-l3 packages/shim-store apps/web; do
      log "-- npm run build ($w)"
      npm run build --silent -w "$w"
    done
  )

  # No build-machine path in any binary: the staged source, the target dir, cargo's registry and
  # git checkouts, the toolchain and the home directory map to fixed names. rustc applies the last
  # matching mapping, so the more specific ones come later.
  local -a remap=()
  [ -n "${HOME:-}" ] && remap+=("--remap-path-prefix=$HOME=/build/home")
  remap+=("--remap-path-prefix=$REPO=/build/repo")
  remap+=("--remap-path-prefix=$CARGO_HOME_DIR=/cargo")
  remap+=("--remap-path-prefix=$RUSTUP_HOME_DIR=/rustup")
  remap+=("--remap-path-prefix=$TARGET_DIR=/build/target")
  remap+=("--remap-path-prefix=$SRC=$REMAP_SRC")
  local IFS=$'\x1f'
  export CARGO_ENCODED_RUSTFLAGS="${remap[*]}"
  unset IFS
  unset RUSTFLAGS
  # The same for C compiled by build scripts (__FILE__ in assertions). cc-rs adds CFLAGS,
  # TARGET_CFLAGS (cross targets) and HOST_CFLAGS to its per-target flags; some build scripts
  # replace CFLAGS (rquickjs-sys does), so the map is in all three.
  local cmap="-ffile-prefix-map=$SRC=$REMAP_SRC -ffile-prefix-map=$CARGO_HOME_DIR=/cargo -ffile-prefix-map=$TARGET_DIR=/build/target"
  export CFLAGS="$cmap" CXXFLAGS="$cmap" TARGET_CFLAGS="$cmap" TARGET_CXXFLAGS="$cmap" HOST_CFLAGS="$cmap" HOST_CXXFLAGS="$cmap"
  export CARGO_INCREMENTAL=0
  # The commit goes into the binaries: bathys-doctor puts it in every report (kit.commit), and
  # check-release.sh checks it against the source tarball. Its first 12 hex digits, because the
  # doctor's privacy pass turns any run of 32 or more hex digits in the report into [hex], and a
  # full commit id would then fail the report's own check (kit.commit is 7 to 40 hex digits).
  export BATHYS_COMMIT="$SHORT_COMMIT"
  # Without WASI_SDK, rquickjs-sys's build script downloads wasi-sdk 24 (119 MB, curl, no
  # checksum) for runtime.wasm. Nothing in it is used: .cargo/config.toml compiles QuickJS with
  # the system clang and the wasi-libc sysroot in /usr, and its flags come last, and the bindings
  # are the ones rquickjs-sys ships. /usr is that same toolchain, so the build stays offline.
  export WASI_SDK=/usr

  # zig links only the libraries in the folders it is given, and bathys-helper links the build
  # machine's libpam.so.0 (its symbols are versioned, so the helper needs only the Linux-PAM
  # version check-release.sh allows): a folder that holds nothing but that library.
  local pamdir="$WORK/libpam" pam
  if [ "$OVERLAY_MODE" = zig ]; then
    pam="$(cc -print-file-name=libpam.so.0)"
    [ -f "$pam" ] || die "libpam.so.0 is not installed (bathys-helper links it; Debian and Ubuntu: libpam0g)"
    rm -rf "$pamdir"
    mkdir -p "$pamdir"
    ln -s "$(readlink -f "$pam")" "$pamdir/libpam.so.0"
  fi

  local shipped pkg bin target profile tgt cmd dir file flags
  while read -r shipped pkg bin target profile; do
    flags="$CARGO_ENCODED_RUSTFLAGS"
    case "$target" in
      gnu)
        if [ "$OVERLAY_MODE" = zig ]; then
          cmd=(cargo zigbuild); tgt="$GNU_TARGET.$GLIBC_CEILING"; flags+=$'\x1f'"-Lnative=$pamdir"
        else
          cmd=(cargo build); tgt="$GNU_TARGET"
        fi
        dir="$GNU_TARGET" ;;
      *) cmd=(cargo build); tgt="$target"; dir="$target" ;;
    esac
    step "cargo: $pkg ($bin) for $tgt, profile $profile"
    (cd "$SRC" && CARGO_ENCODED_RUSTFLAGS="$flags" "${cmd[@]}" --locked --profile "$profile" --target "$tgt" -p "$pkg" --bin "$bin")
    case "$target" in wasm32-*) file="$bin.wasm" ;; *) file="$bin" ;; esac
    file="$TARGET_DIR/$dir/$profile/$file"
    [ -f "$file" ] || die "cargo did not produce $file"
    mkdir -p "$ARTS.new/$(dirname "$shipped")"
    cp -- "$file" "$ARTS.new/$shipped"
  done < <(grep -v '^[[:space:]]*\(#\|$\)' "$HERE/artifacts.tsv")

  step "web UI, shims and data"
  local share="$ARTS.new/share/bathysphere"
  mkdir -p "$share/web" "$share/shim" "$share/l3"
  [ -f "$SRC/apps/web/dist/index.html" ] || die "apps/web/dist/index.html was not built"
  cp -R -- "$SRC/apps/web/dist/." "$share/web/"
  cp -- "$SRC/packages/shim/dist/shim.js" "$share/shim/shim.js"
  cp -- "$SRC/packages/shim-l3/dist/shim-l3.js" "$share/shim/shim-l3.js"
  cp -- "$SRC/packages/shim-store/dist/shim-store.js" "$share/shim/shim-store.js"
  # L3 anchor packs (bathysphere.l3-anchors/1, SPEC §7.3): the two packs compat-ci verifies,
  # packages/shim-l3/anchors/{webpack,vite}.json, shipped as <id>.json. hostd reads every *.json
  # in l3/ and hands the packs that apply to the running Steam build to shim-l3.
  local era id
  for era in webpack vite; do
    id="$(node -e '
      const [f, era] = process.argv.slice(1);
      const j = JSON.parse(require("fs").readFileSync(f, "utf8"));
      const ok = j && j.schema === "bathysphere.l3-anchors/1" && typeof j.id === "string" && /^[a-z0-9][a-z0-9.-]{0,63}$/.test(j.id) &&
        Number.isInteger(j.version) && j.version >= 1 && j.appliesTo && j.appliesTo.bundler === era;
      if (!ok) { console.error(f + ": not a bathysphere.l3-anchors/1 pack for " + era + " builds"); process.exit(1); }
      process.stdout.write(j.id);' "$SRC/packages/shim-l3/anchors/$era.json" "$era")" || die "packages/shim-l3/anchors/$era.json is not a $era anchor pack"
    [ ! -e "$share/l3/$id.json" ] || die "two anchor packs have the id $id"
    cp -- "$SRC/packages/shim-l3/anchors/$era.json" "$share/l3/$id.json"
  done
  # media-groups.json and root.json are not shipped: there is no source for them yet (README.md).

  # The pinned Python (SPEC §5.5), built or taken from the cache, and the Decky bridge with its own
  # .pyc (unchecked hash, so the file times install.sh gives do not matter).
  step "Python (build-python.sh) and the Decky bridge"
  local py
  py="$("$HERE/build-python.sh")" || die "build-python.sh failed"
  cp -R -- "$py/python" "$share/python"
  local -a pyexe=("$share"/python/bin/python3.*)
  if [ ${#pyexe[@]} -ne 1 ] || [ ! -x "${pyexe[0]}" ]; then die "$py/python/bin holds no single python3.N"; fi
  mkdir -p "$share/decky"
  cp -- "$SRC"/packages/decky/python/*.py "$share/decky/"
  env -i PYTHONHASHSEED=0 "${pyexe[0]}" -P -S -m compileall -q --invalidation-mode unchecked-hash -d /app/decky \
    "$share/decky" || die "cannot compile the Decky bridge"

  step "third-party notices"
  mkdir -p "$ARTS.new/LICENSES"
  local -a zigargs=(--overlay-linker host)
  if [ "$OVERLAY_MODE" = zig ]; then
    # zig links its compiler_rt and libunwind into the glibc binaries: its LICENSE sits next to zig.
    [ -f "$(dirname "$ZIG_EXE")/LICENSE" ] || die "zig's LICENSE is not next to $ZIG_EXE"
    zigargs=(--overlay-linker zig --zig-license "$(dirname "$ZIG_EXE")/LICENSE" --zig-version "$ZIG_VERSION")
  fi
  node "$HERE/notices.mjs" --src "$SRC" --artifacts "$HERE/artifacts.tsv" --allowlist "$HERE/licence-allowlist.txt" \
    --texts "$HERE/notices" --version "$VERSION" "${zigargs[@]}" --python-sources "$HERE/python-sources.tsv" \
    --python-licences "$py/licences" --out "$ARTS.new/LICENSES/THIRD-PARTY-NOTICES.txt"

  {
    printf 'version %s\n' "$VERSION"
    printf 'commit %s\n' "$COMMIT"
    printf 'source %s\n' "$SOURCE_ID"
    printf 'overlay %s\n' "$OVERLAY_MODE"
  } >"$ARTS.new/BUILD-ID"
  { toolchain; cat "$py/build-info"; } >"$ARTS.new/TOOLCHAIN"
  rm -rf "$ARTS"
  mv "$ARTS.new" "$ARTS"
}

# " (<package> <version>)" of the Debian package that owns file $1, when dpkg knows it.
pkg_of() {
  local p
  command -v dpkg-query >/dev/null 2>&1 || return 0
  p="$(dpkg-query -S "$1" 2>/dev/null | sed -n 1p | cut -d: -f1)" || return 0
  [ -n "$p" ] || return 0
  printf ' (%s %s)' "$p" "$(dpkg-query -W -f '${Version}' "$p" 2>/dev/null | head -1)"
}
# tool_line <label> <command> [args...]: the first line of "<command> --version" and its package.
tool_line() {
  local label="$1" c="$2" path
  shift 2
  path="$(command -v "$c" 2>/dev/null)" || { echo "$label: not installed"; return 0; }
  echo "$label: $("$c" "$@" --version 2>&1 | head -1)$(pkg_of "$(readlink -f "$path")")"
}
# What built the artifacts, recorded when they are built (build-info.txt repeats it, also after
# --skip-build). The C compilers matter: musl-gcc compiles ring and AWS-LC into the musl
# binaries, clang and wasi-libc compile QuickJS and libwebp into the wasm modules.
toolchain() {
  (cd "$SRC" && rustc -vV)
  echo "cargo $(cd "$SRC" && cargo --version)"
  echo "node $(node --version), npm $(npm --version)"
  if [ "$OVERLAY_MODE" = zig ]; then
    echo "bathys-overlay, bathys-helper: cargo-zigbuild $(cargo-zigbuild --version 2>/dev/null | awk '{print $2}'), zig $("$ZIG_EXE" version), $GNU_TARGET.$GLIBC_CEILING"
  else
    echo "bathys-overlay, bathys-helper: host glibc, $(ldd --version 2>/dev/null | head -1)"
  fi
  echo "libpam.so.0 (bathys-helper links it):$(pkg_of "$(readlink -f "$(cc -print-file-name=libpam.so.0)")")"
  tool_line "cc" cc
  tool_line "musl-gcc" musl-gcc
  tool_line "clang (wasm32)" clang
  tool_line "llvm-ar-18 (wasm32)" llvm-ar-18
  echo "wasi-libc sysroot (WASI_SDK=$WASI_SDK):$(pkg_of /usr/include/wasm32-wasi/stdio.h)"
  if command -v clang >/dev/null 2>&1; then
    echo "wasm32 compiler-rt:$(pkg_of "$(clang --target=wasm32-wasi -print-libgcc-file-name 2>/dev/null)")"
  fi
}

rm -rf "$ARTS.new"
if [ $SKIP_BUILD -eq 1 ]; then
  step "--skip-build: reusing $ARTS"
  [ -f "$ARTS/BUILD-ID" ] || die "no built artifacts in $ARTS; run without --skip-build first"
  [ -f "$ARTS/TOOLCHAIN" ] || die "the artifacts in $ARTS have no toolchain record (an older build); build again"
  grep -qx "version $VERSION" "$ARTS/BUILD-ID" || die "the artifacts in $ARTS were built for another version; build again"
  grep -qx "commit $COMMIT" "$ARTS/BUILD-ID" ||
    die "the artifacts in $ARTS were built from another commit, and the binaries carry their commit; build again"
  grep -qx "source $SOURCE_ID" "$ARTS/BUILD-ID" ||
    die "the source changed since the artifacts in $ARTS were built (with --skip-build only installer/ files outside installer/release/ may change); build again"
  OVERLAY_MODE="$(awk '$1 == "overlay" { print $2 }' "$ARTS/BUILD-ID")"
else
  build_all
fi

# --- assemble the binary tarball ------------------------------------------------------------------
step "assembling $BIN_TGZ"
PAYLOAD="$WORK/payload"
TOP="$PAYLOAD/$BIN_TOP"
rm -rf "$PAYLOAD"
mkdir -p "$TOP"

INST="${INSTALLER_DIR:-$SRC/installer}"
[ -d "$INST" ] || die "no installer directory at $INST"
INST="$(cd "$INST" && pwd)"
DIST_FILES="$INST/dist-files"
[ -f "$DIST_FILES" ] || die "$DIST_FILES is missing (the scripts component lists the installer's files there)"
declare -A listed=()
n=0
while IFS= read -r line || [ -n "$line" ]; do
  n=$((n + 1))
  line="${line%$'\r'}"
  case "$line" in '' | '#'*) continue ;; esac
  [[ "$line" =~ ^[A-Za-z0-9._][A-Za-z0-9._/-]*$ ]] || die "dist-files:$n: '$line' is not a plain relative path"
  case "/$line/" in */../* | */./* | *//*) die "dist-files:$n: '$line' has . or .. components" ;; esac
  case "$line" in
    VERSION | PAYLOAD.sha256 | SOURCE-NOTE | bin/* | share/* | LICENSES/* | bin | share | LICENSES)
      die "dist-files:$n: $line is made by build-release.sh, not copied from installer/" ;;
  esac
  { [ -f "$INST/$line" ] && [ ! -L "$INST/$line" ]; } || die "dist-files:$n: $INST/$line is not a regular file"
  [ -z "${listed[$line]+x}" ] || die "dist-files:$n: $line is listed twice"
  listed[$line]=1
  mkdir -p "$TOP/$(dirname "$line")"
  cp -- "$INST/$line" "$TOP/$line"
  if [ -x "$INST/$line" ]; then chmod 0755 "$TOP/$line"; else chmod 0644 "$TOP/$line"; fi
done <"$DIST_FILES"
for f in install.sh uninstall.sh bathys-verify-clean install-helper.sh uninstall-helper.sh README.txt; do
  [ -n "${listed[$f]+x}" ] || die "dist-files does not list $f"
done
chmod 0755 "$TOP/install.sh" "$TOP/uninstall.sh" "$TOP/bathys-verify-clean" "$TOP/install-helper.sh" "$TOP/uninstall-helper.sh"
chmod 0644 "$TOP/README.txt"

printf '%s\n' "$VERSION" >"$TOP/VERSION"
cp -R -- "$ARTS/bin" "$ARTS/share" "$TOP/"
mkdir -p "$TOP/LICENSES"
for f in "$SRC"/LICENSES/*.txt; do cp -- "$f" "$TOP/LICENSES/"; done
cp -- "$ARTS/LICENSES/THIRD-PARTY-NOTICES.txt" "$TOP/LICENSES/"

if [ $DIRTY -eq 1 ]; then
  {
    echo "NOT FOR PUBLICATION: TEST BUILD FROM A DIRTY TREE"
    echo
    echo "The programs in this folder were built from a working tree with changes that were not"
    echo "committed. bathysphere-$VERSION-src.tar.gz holds commit $COMMIT"
    echo "without those changes, so it is not the exact source of these programs."
    echo
    echo "Changed or new files when it was built (git status --porcelain):"
    printf '%s\n' "$DIRTY_LIST" | sed 's/^/  /'
  } >"$TOP/SOURCE-NOTE"
fi

# Modes: directories 0755; bin/* and the installer's executable files 0755 (set above); all
# else 0644 (cargo leaves .wasm files executable).
find "$TOP" -type d -exec chmod 0755 {} +
find "$TOP/share" "$TOP/LICENSES" "$TOP/VERSION" -type f -exec chmod 0644 {} +
[ ! -f "$TOP/SOURCE-NOTE" ] || chmod 0644 "$TOP/SOURCE-NOTE"
chmod 0755 "$TOP"/bin/* "$TOP"/share/bathysphere/python/bin/*
if find "$TOP" ! -type f ! -type d | grep -q .; then die "the payload holds something that is not a file or a directory"; fi
if find "$TOP" -name '*[[:space:]]*' | grep -q .; then die "a payload path contains white space"; fi

(
  cd "$TOP"
  find . -type f ! -path ./PAYLOAD.sha256 | sed 's|^\./||' | sort | while IFS= read -r f; do sha256sum -- "$f"; done
) >"$WORK/PAYLOAD.sha256"
mv "$WORK/PAYLOAD.sha256" "$TOP/PAYLOAD.sha256"
chmod 0644 "$TOP/PAYLOAD.sha256"
find "$TOP" -exec touch -h -d "@$SDE" {} +

tar --sort=name --format=gnu --owner=0 --group=0 --numeric-owner --mtime="@$SDE" \
  --no-acls --no-xattrs --no-selinux -C "$PAYLOAD" -cf - "$BIN_TOP" | gzip -n -9 >"$NEW/$BIN_TGZ"

(cd "$NEW" && sha256sum "$BIN_TGZ" "$SRC_TGZ" >SHA256SUMS)

{
  echo "Bathysphere $VERSION build information (paste it into the pre-release description)"
  echo "commit $COMMIT$( [ $DIRTY -eq 1 ] && echo ' (dirty working tree: a test build, not for publication)')"
  echo "SOURCE_DATE_EPOCH $SDE"
  echo "source fingerprint $SOURCE_ID"
  echo "glibc ceiling $GLIBC_CEILING"
  echo
  echo "Built with (recorded when the artifacts were built):"
  cat "$ARTS/TOOLCHAIN"
  echo
  echo "Packed with: $(tar --version | head -1), $(gzip --version | head -1)"
} >"$NEW/build-info.txt"

# --- check -------------------------------------------------------------------------------------
step "check-release.sh"
forbid=(--forbid "$REPO" --forbid "$SRC" --forbid "$TARGET_DIR" --forbid "$CARGO_HOME_DIR" --forbid "$RUSTUP_HOME_DIR"
  --forbid "$BATHYS_RELEASE_CACHE")
[ -n "${HOME:-}" ] && [ "$HOME" != / ] && forbid+=(--forbid "$HOME/")
email="$(git -C "$REPO" config user.email 2>/dev/null || true)"
[ -n "$email" ] && forbid+=(--forbid "$email")
"$HERE/check-release.sh" --version "$VERSION" --glibc-ceiling "$GLIBC_CEILING" --dist-files "$DIST_FILES" \
  --repo "$REPO" "${forbid[@]}" "$NEW" || die "check-release.sh failed (see above); the release was not written to $OUT"

for f in "$BIN_TGZ" "$SRC_TGZ" SHA256SUMS build-info.txt; do mv -f "$NEW/$f" "$OUT/$f"; done
rmdir "$NEW"

step "done"
(cd "$OUT" && ls -l "$BIN_TGZ" "$SRC_TGZ" SHA256SUMS && cat SHA256SUMS) >&2
log "unpacked payload: $(du -sh "$TOP" | cut -f1)"
if [ $DIRTY -eq 1 ]; then
  log ""
  log "WARNING: built from a dirty working tree (--allow-dirty). This is test build $VERSION: the"
  log "file names and VERSION end in -dirty and the binary tarball carries a SOURCE-NOTE. Do not"
  log "publish it: the source tarball is HEAD, not what was built."
fi
exit 0
}
