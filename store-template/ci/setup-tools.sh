#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# setup-tools.sh [--review] [--catalog]   (default: both)
#
# Fetch Bathysphere at the pinned commit (ci/pins.env) and build the two tools the pipeline runs:
#   tools/review     -> BATHYS_REVIEW_CLI  (node .../tools/review/dist/src/cli.js)
#   bathys-catalog   -> BATHYS_CATALOG     (cargo build --locked --release, pinned toolchain)
# Prints KEY=VALUE lines for $GITHUB_ENV (or for dry-run.sh) on stdout; logs go to stderr.
#
# Only trusted code runs here: Bathysphere at a reviewed commit, its locked dependencies with
# npm lifecycle scripts off, and nothing from a submission. The jobs that call this script either
# never run submission code, or call it before any submission code is on the machine.
#
# Local use (dry-run.sh): BATHYSPHERE_DIR=<checkout> uses that checkout instead of cloning, and
# BATHYS_CATALOG / BATHYS_REVIEW_CLI that point at existing builds are reused as they are.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"
load_pins

want_review=0 want_catalog=0
for a in "$@"; do
  case "$a" in
    --review) want_review=1 ;;
    --catalog) want_catalog=1 ;;
    *) die "usage: setup-tools.sh [--review] [--catalog]" ;;
  esac
done
if [ $want_review = 0 ] && [ $want_catalog = 0 ]; then want_review=1 want_catalog=1; fi

need git

if [ -n "${BATHYSPHERE_DIR:-}" ]; then
  src="$(cd "$BATHYSPHERE_DIR" && pwd)"
  log "setup-tools: using the local Bathysphere checkout $src (not the pinned commit)"
  rev="local:$(git -C "$src" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)"
else
  [[ "$BATHYSPHERE_COMMIT" =~ ^[0-9a-f]{40}$ ]] || die "BATHYSPHERE_COMMIT in ci/pins.env is not a full commit"
  [ "$BATHYSPHERE_COMMIT" != 0000000000000000000000000000000000000000 ] ||
    die "BATHYSPHERE_COMMIT in ci/pins.env is not pinned yet: set it to a reviewed Bathysphere commit"
  tools="${BATHYS_TOOLS_DIR:-$(private_tmp)}"
  src="$tools/bathysphere"
  if [ ! -d "$src/.git" ]; then
    git init -q "$src"
    git -C "$src" -c protocol.version=2 fetch -q --depth 1 --no-tags "$BATHYSPHERE_REPO" "$BATHYSPHERE_COMMIT"
    git -C "$src" -c advice.detachedHead=false checkout -q --detach FETCH_HEAD
  fi
  [ "$(git -C "$src" rev-parse HEAD)" = "$BATHYSPHERE_COMMIT" ] || die "fetched Bathysphere is not $BATHYSPHERE_COMMIT"
  log "setup-tools: Bathysphere $BATHYSPHERE_COMMIT"
  rev="$BATHYSPHERE_COMMIT"
fi
printf 'BATHYSPHERE_DIR=%s\n' "$src"
# What the tools were built from; recorded in every review.json.
printf 'BATHYS_TOOLS_REV=%s\n' "$rev"

if [ $want_review = 1 ]; then
  cli="$src/tools/review/dist/src/cli.js"
  if [ -n "${BATHYS_REVIEW_CLI:-}" ] && [ -f "$BATHYS_REVIEW_CLI" ]; then
    cli="$BATHYS_REVIEW_CLI"
  elif [ -z "${BATHYSPHERE_DIR:-}" ] || [ ! -f "$cli" ]; then
    need node npm
    log "setup-tools: building tools/review"
    # Locked dependencies, no lifecycle scripts, public registry only.
    (cd "$src" &&
      npm ci --ignore-scripts --no-audit --no-fund --registry="$NPM_REGISTRY" \
        --workspace tools/review --include-workspace-root >&2 &&
      npm run build --workspace tools/review >&2)
  fi
  [ -f "$cli" ] || die "tools/review did not build ($cli missing)"
  printf 'BATHYS_REVIEW_CLI=%s\n' "$cli"
fi

if [ $want_catalog = 1 ]; then
  if [ -n "${BATHYS_CATALOG:-}" ] && [ -x "$BATHYS_CATALOG" ]; then
    bin="$BATHYS_CATALOG"
  else
    need cargo rustup
    log "setup-tools: building bathys-catalog with Rust $RUST_TOOLCHAIN"
    rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal --no-self-update >&2
    target="${CARGO_TARGET_DIR:-$src/target}"
    (cd "$src" && cargo +"$RUST_TOOLCHAIN" build --locked --release -p bathys-store --bin bathys-catalog \
      --target-dir "$target" >&2)
    bin="$target/release/bathys-catalog"
  fi
  "$bin" --help >/dev/null || die "bathys-catalog does not run"
  printf 'BATHYS_CATALOG=%s\n' "$bin"
fi
