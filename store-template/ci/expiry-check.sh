#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# expiry-check.sh <catalog dir>
#
# Days until each role's metadata expires, and an alarm (exit 1) when a maintainer has to act:
#   timestamp  already expired          (timestamp.yml has not run: clients see a frozen catalog)
#   snapshot   within 2 days            (refresh-timestamp renews it within 3 days; it did not)
#   targets / plugins  within 21 days   (run release.yml with mode "resign", needs the targets key)
#   root       within 60 days           (a key ceremony: KEY-CEREMONY.md "Renewing the root")
# Prints one line per role. Thresholds can be changed with EXPIRY_*_DAYS for tests.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 1 ] || die "usage: expiry-check.sh <catalog dir>"
m="$1/metadata"
need jq date
now="${EXPIRY_NOW:-$(date -u +%s)}"
alarm=0
check() { # check <file> <role> <warn days> <what to do>
  local f="$m/$1" exp secs days
  [ -f "$f" ] || { log "expiry: $1 missing"; alarm=1; return; }
  exp="$(jq -er .signed.expires "$f")"
  secs="$(date -u -d "$exp" +%s)" || die "bad expiry in $1"
  days=$(((secs - now) / 86400))
  printf '%-10s expires %s (%s days)\n' "$2" "$exp" "$days"
  if [ "$secs" -le "$now" ] || [ "$days" -lt "$3" ]; then
    if [ -n "${GITHUB_ACTIONS:-}" ]; then printf '::warning::%s expires %s: %s\n' "$2" "$exp" "$4"; fi
    log "expiry: $2 expires $exp: $4"
    alarm=1
  fi
}
check timestamp.json timestamp "${EXPIRY_TIMESTAMP_DAYS:-0}" "run timestamp.yml"
check snapshot.json snapshot "${EXPIRY_SNAPSHOT_DAYS:-2}" "run timestamp.yml (it renews the snapshot)"
check targets.json targets "${EXPIRY_TARGETS_DAYS:-21}" "run release.yml with mode resign"
check plugins.json plugins "${EXPIRY_TARGETS_DAYS:-21}" "run release.yml with mode resign"
check root.json root "${EXPIRY_ROOT_DAYS:-60}" "renew the root (KEY-CEREMONY.md)"
exit "$alarm"
