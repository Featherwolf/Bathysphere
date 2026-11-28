# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck shell=bash
#
# Shared helpers for the catalog pipeline scripts (sourced, never run). Every script in ci/ is
# used both by the GitHub workflows and by dry-run.sh, so what the dry run exercises is what CI
# runs.
#
# Conventions: scripts take paths and values as arguments or environment variables, never from
# `${{ }}` expressions spliced into shell code; text that comes from a submission (ids, commands,
# file names) is treated as data and never evaluated by the host shell.

set -euo pipefail
umask 077

CI_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TEMPLATE_DIR="$(cd "$CI_DIR/.." && pwd)"
export CI_DIR TEMPLATE_DIR

log() { printf '%s\n' "$*" >&2; }

die() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then
    # Workflow command: shows as an error annotation (the message is ours, not submission text).
    printf '::error::%s\n' "$*" >&2
  else
    printf 'error: %s\n' "$*" >&2
  fi
  exit 1
}

need() {
  local c
  for c in "$@"; do
    command -v "$c" >/dev/null 2>&1 || die "$c is required but not installed"
  done
}

# Read ci/pins.env: only KEY=VALUE lines with an upper-case key and a value without spaces or
# shell metacharacters; anything else is an error (the file is data, not a script).
load_pins() {
  local file="${PINS_FILE:-$CI_DIR/pins.env}" line key val n=0
  while IFS= read -r line || [ -n "$line" ]; do
    n=$((n + 1))
    case "$line" in '' | '#'*) continue ;; esac
    [[ "$line" =~ ^([A-Z][A-Z0-9_]*)=([A-Za-z0-9._:/@+-]*)$ ]] || die "$file:$n: not a KEY=VALUE pin"
    key="${BASH_REMATCH[1]}"
    val="${BASH_REMATCH[2]}"
    case "$key" in
      BATHYSPHERE_REPO | BATHYSPHERE_COMMIT | BUILD_IMAGE | NODE_VERSION | RUST_TOOLCHAIN | NPM_REGISTRY | CATALOG_ROOT_SHA256) ;;
      *) die "$file:$n: unknown pin $key" ;;
    esac
    # The environment wins (dry-run.sh and tests override pins this way).
    if [ -z "${!key+x}" ]; then
      printf -v "$key" '%s' "$val"
      export "${key?}"
    fi
  done <"$file"
}

sha256_file() { sha256sum -- "$1" | cut -d' ' -f1; }

# sha256 of stdin.
sha256_stdin() { sha256sum | cut -d' ' -f1; }

# A fresh private temporary directory (mode 0700). Under RUNNER_TEMP in Actions.
private_tmp() {
  local base="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
  mktemp -d "$base/bathys-XXXXXXXX"
}

# Write KEY=VALUE to $GITHUB_OUTPUT when running in Actions (values are checked: no newlines).
gh_output() {
  local key="$1" val="$2"
  case "$val" in *$'\n'* | *$'\r'*) die "output $key contains a newline" ;; esac
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    printf '%s=%s\n' "$key" "$val" >>"$GITHUB_OUTPUT"
  fi
}

# Append a line to the job summary. Only for text this pipeline generates (ids that already
# passed validation, hashes, links): review findings and submission prose never go there,
# because the summary of a public repository is public (README "What is public").
gh_summary() {
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    printf '%s\n' "$*" >>"$GITHUB_STEP_SUMMARY"
  fi
}

# jq is the JSON tool everywhere (preinstalled on GitHub's ubuntu runners).
jget() { jq -er "$2" -- "$1"; }

is_hex40_or_64() { [[ "$1" =~ ^([0-9a-f]{40}|[0-9a-f]{64})$ ]]; }

# The tools built by setup-tools.sh.
bathys_catalog() { "${BATHYS_CATALOG:?run ci/setup-tools.sh first (BATHYS_CATALOG)}" "$@"; }
bathys_review() { node "${BATHYS_REVIEW_CLI:?run ci/setup-tools.sh first (BATHYS_REVIEW_CLI)}" "$@"; }
