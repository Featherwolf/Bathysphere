#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# with-published.sh <clone of the published branch> <commit message> -- <command> [args...]
#
# Run one catalog change against the newest `published` branch and push it, the only way the
# workflows change the catalog. The `published` branch is the catalog repository directory
# (bathys-catalog.json, metadata/, targets/, staged/): its git history is the audit log of
# every signing, and the hosting target is deployed from it.
#
# Each attempt: reset the clone to origin/published; prove that what it holds is what the keys
# signed and chains to the pinned first root (check-published.mjs: a push to the branch by anyone
# else cannot steer the signing); run <command> with CATALOG_DIR set to the clone; verify the
# result like a client would (bathys-catalog verify, trusting the pinned root); commit; push
# without force. If another job pushed first the push is refused,
# and the change is redone from scratch on the new state (up to 3 attempts), so two jobs never
# sign from the same base and versions never go backwards.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"
load_pins

if [ $# -lt 4 ] || [ "$3" != -- ]; then die "usage: with-published.sh <clone> <message> -- <command> [args...]"; fi
clone="$(cd "$1" && pwd)"
message="$2"
shift 3
need git node
branch="${PUBLISHED_BRANCH:-published}"
git -C "$clone" config user.name "${CATALOG_GIT_NAME:-bathysphere-catalog}"
git -C "$clone" config user.email "${CATALOG_GIT_EMAIL:-catalog@invalid}"

for attempt in 1 2 3; do
  git -C "$clone" fetch -q origin "$branch"
  git -C "$clone" checkout -q -B "$branch" "origin/$branch"
  git -C "$clone" reset -q --hard "origin/$branch"
  git -C "$clone" clean -qfdx
  node "$CI_DIR/check-published.mjs" "$clone" "$CATALOG_ROOT_SHA256" || die "refusing to sign on top of the published branch as it is"
  CATALOG_DIR="$clone" "$@"
  bathys_catalog verify "$clone" --root "$clone/metadata/1.root.json" >&2 || die "the changed catalog does not verify; nothing was pushed"
  git -C "$clone" add -A
  if git -C "$clone" diff --cached --quiet; then
    log "with-published: nothing changed"
    exit 0
  fi
  git -C "$clone" commit -q -m "$message"
  if git -C "$clone" push -q origin "HEAD:refs/heads/$branch"; then
    log "with-published: pushed $(git -C "$clone" rev-parse --short=12 HEAD) to $branch"
    gh_output published_commit "$(git -C "$clone" rev-parse HEAD)"
    exit 0
  fi
  log "with-published: $branch moved while signing (attempt $attempt); redoing the change on the new state"
done
die "could not push to $branch after 3 attempts"
