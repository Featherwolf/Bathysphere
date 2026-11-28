#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# keys.sh <dir> <role>...      role: targets | plugins | snapshot | timestamp
#
# Write the signing keys a job holds into a new private directory for `bathys-catalog --keys`:
# <dir>/<role>.pem (0600) from the environment variable TUF_<ROLE>_KEY (a PKCS#8 PEM, as the
# GitHub environment secret of the same name holds it). Root keys are never online and are not a
# role here (KEY-CEREMONY.md). The caller removes the directory when it is done (keys.sh --wipe);
# GitHub-hosted runners are also discarded after every job.
#
# Which job holds which keys (README "Keys and environments"):
#   timestamp.yml            snapshot, timestamp      (environment `online`)
#   release.yml, revoke.yml  targets, plugins, snapshot, timestamp   (environment `release`)

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

if [ "${1:-}" = --wipe ]; then
  [ -n "${2:-}" ] || die "usage: keys.sh --wipe <dir>"
  if [ -d "$2" ]; then
    find "$2" -type f -exec shred -u -- {} + 2>/dev/null || true
    rm -rf -- "$2"
  fi
  exit 0
fi

[ $# -ge 2 ] || die "usage: keys.sh <dir> <role>..."
dir="$1"
shift
[ ! -e "$dir" ] || die "$dir already exists"
mkdir -p "$(dirname "$dir")"
mkdir -m 0700 "$dir"
for role in "$@"; do
  case "$role" in targets | plugins | snapshot | timestamp) ;; *) die "unknown role $role" ;; esac
  var="TUF_${role^^}_KEY"
  val="${!var:-}"
  [ -n "$val" ] || die "$var is empty: this job's environment does not hold the $role key"
  case "$val" in *"-----BEGIN PRIVATE KEY-----"*) ;; *) die "$var is not a PKCS#8 PEM private key" ;; esac
  (umask 077 && printf '%s\n' "$val" >"$dir/$role.pem")
done
log "keys: $(printf '%s ' "$@")loaded"
