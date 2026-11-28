#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# deploy-r2.sh <site dir>
#   env: R2_ACCOUNT_ID, R2_BUCKET, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY (an R2 API token
#        limited to this bucket, object read and write), BATHYS_DEPLOY_DRY_RUN=1 to print only
#
# Upload a staged site (stage-site.sh) to a Cloudflare R2 bucket through its S3 API, in the
# order that keeps clients consistent: consistent snapshots are off (README "Hosting"), so files
# are replaced in place, and a client that reads the new timestamp.json must find the snapshot,
# targets and packages it names. So: targets first (packages and icons, then the index files),
# then the delegated and top-level metadata, and timestamp.json last. Packages are immutable
# (a version is never re-published) and cached for a year; everything else is no-cache. Old
# objects are never deleted: TUF ignores unlisted files, and a client in the middle of an update
# still finds what its metadata names.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 1 ] || die "usage: deploy-r2.sh <site dir>"
site="$(cd "$1" && pwd)"
: "${R2_ACCOUNT_ID:?}" "${R2_BUCKET:?}"
[[ "$R2_ACCOUNT_ID" =~ ^[0-9a-f]{32}$ ]] || die "R2_ACCOUNT_ID is a 32-character hex account id"
[[ "$R2_BUCKET" =~ ^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$ ]] || die "R2_BUCKET is not a bucket name"
endpoint="https://$R2_ACCOUNT_ID.r2.cloudflarestorage.com"
dry="${BATHYS_DEPLOY_DRY_RUN:-0}"
[ "$dry" = 1 ] || need aws

put() { # put <relative path> <cache-control>
  local rel="$1" cc="$2" ct=application/octet-stream
  case "$rel" in *.json) ct=application/json ;; *.png) ct=image/png ;; esac
  if [ "$dry" = 1 ]; then
    printf 'PUT %s (%s)\n' "$rel" "$cc"
  else
    AWS_REGION=auto aws s3 cp --only-show-errors --endpoint-url "$endpoint" \
      --content-type "$ct" --cache-control "$cc" -- "$site/$rel" "s3://$R2_BUCKET/$rel"
  fi
}

immutable="public, max-age=31536000, immutable"
fresh="no-cache"
cd "$site"
while IFS= read -r f; do put "$f" "$immutable"; done < <(find targets/packages -type f -name '*.bpk' 2>/dev/null | sort)
while IFS= read -r f; do put "$f" "$fresh"; done < <(find targets -type f ! -path 'targets/packages/*' ! -path 'targets/index/*' | sort)
for f in targets/index/revocations.json targets/index/catalog.json; do
  if [ -f "$f" ]; then put "$f" "$fresh"; fi
done
while IFS= read -r f; do put "$f" "$immutable"; done < <(find metadata -maxdepth 1 -type f -name '[0-9]*.root.json' | sort -V)
for f in root.json plugins.json targets.json snapshot.json timestamp.json; do
  if [ -f "metadata/$f" ]; then put "metadata/$f" "$fresh"; fi
done
log "deployed to r2://$R2_BUCKET"
