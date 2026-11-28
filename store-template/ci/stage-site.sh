#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# stage-site.sh <catalog dir> <site dir>
#
# The files a client fetches, and nothing else: metadata/ and targets/ of the catalog repository
# directory (SPEC §9.1 layout). bathys-catalog.json and staged/ (roots waiting for signatures) stay
# in git. Used for GitHub Pages (uploaded with actions/upload-pages-artifact) and as the upload
# set for R2 (deploy-r2.sh).

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 2 ] || die "usage: stage-site.sh <catalog dir> <site dir>"
cat="$(cd "$1" && pwd)"
site="$2"
[ ! -e "$site" ] || [ -z "$(ls -A "$site")" ] || die "$site is not empty"
[ -f "$cat/metadata/timestamp.json" ] || die "$cat has no metadata/timestamp.json"
mkdir -p "$site"
# No symlinks in a served tree (the store's serve refuses them too).
[ -z "$(find "$cat/metadata" "$cat/targets" ! -type f ! -type d -print -quit)" ] || die "the catalog holds something that is not a file or directory"
cp -R -- "$cat/metadata" "$cat/targets" "$site/"
chmod -R u=rwX,go=rX "$site"
log "staged $(find "$site" -type f | wc -l) files into $site"
