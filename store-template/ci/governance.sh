#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# governance.sh author <login>      may this account submit? (exit 0 yes)
# governance.sh approver <login>    may this account approve a release? (exit 0 yes)
#
# SPEC §9.3: "Public submissions open only when a second maintainer exists." maintainers.json
# (read from the default branch, never from a pull request) lists the maintainers. With fewer
# than two, only maintainers' own pull requests go through the pipeline; with two or more,
# anyone's do. Only a listed maintainer's approval publishes, whatever GitHub's environment
# settings say, so a misconfigured environment fails closed.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 2 ] || die "usage: governance.sh author|approver <login>"
what="$1" login="$2"
file="${MAINTAINERS_FILE:-$TEMPLATE_DIR/maintainers.json}"
need jq
[[ "$login" =~ ^[A-Za-z0-9][A-Za-z0-9-]{0,38}(\[bot\])?$ ]] || die "not a GitHub login"
count="$(jq -er '.maintainers | length' "$file")"
is_maintainer="$(jq -r --arg l "${login,,}" '[.maintainers[].github | ascii_downcase] | index($l) != null' "$file")"
case "$what" in
  author)
    if [ "$is_maintainer" = true ] || [ "$count" -ge 2 ]; then exit 0; fi
    die "public submissions are not open yet: they open when the catalog has a second maintainer (SPEC §9.3, GOVERNANCE.md)"
    ;;
  approver)
    [ "$is_maintainer" = true ] || die "$login is not a catalog maintainer (maintainers.json); the release is not approved"
    ;;
  *) die "usage: governance.sh author|approver <login>" ;;
esac
