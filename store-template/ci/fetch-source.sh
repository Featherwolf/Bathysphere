#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# fetch-source.sh <repo url> <commit> <dest dir>
#
# Fetch exactly one commit of a submission's repository (shallow, no tags, no submodules) into an
# empty <dest dir>, check it out, prove HEAD is that commit, then drop .git so the build sees only
# the tree. Refuses trees the build pipeline cannot build the same way twice or that would change
# how npm behaves (see SUBMITTING.md "Build contract"). Prints SOURCE_DATE_EPOCH=<commit time>.
#
# The repo URL has passed validate-submission.mjs (https, public host, plain path). git only
# speaks the protocols in GIT_ALLOW_PROTOCOL (default https; dry-run.sh adds file for its local
# test repository) and never prompts for credentials.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"
load_pins

[ $# -eq 3 ] || die "usage: fetch-source.sh <repo> <commit> <dest>"
repo="$1" commit="$2" dest="$3"
is_hex40_or_64 "$commit" || die "commit must be a full lowercase commit id"
[ ! -e "$dest" ] || [ -z "$(ls -A "$dest")" ] || die "$dest is not empty"
need git node

export GIT_TERMINAL_PROMPT=0 GIT_ASKPASS=/bin/false GCM_INTERACTIVE=never
export GIT_ALLOW_PROTOCOL="${GIT_ALLOW_PROTOCOL:-https}"
export GIT_CONFIG_NOSYSTEM=1
# No filter driver runs on the checkout. Runner images configure git-lfs, whose smudge filter
# would fetch content named by a pointer from a server the repository's .lfsconfig chooses (the
# commit pins only the pointer); pointers stay pointers here.
export GIT_LFS_SKIP_SMUDGE=1
nofilter=(-c filter.lfs.process= -c filter.lfs.smudge= -c filter.lfs.required=false)
mkdir -p "$dest"
format=sha1
[ ${#commit} -eq 64 ] && format=sha256
git init -q --object-format="$format" "$dest"
git -C "$dest" -c protocol.version=2 -c core.hooksPath=/dev/null \
  fetch -q --depth 1 --no-tags --no-recurse-submodules "$repo" "$commit" ||
  die "could not fetch commit $commit (is the repository public, and does the commit exist on it?)"
git -C "$dest" -c core.hooksPath=/dev/null -c advice.detachedHead=false -c core.symlinks=true \
  "${nofilter[@]}" checkout -q --detach FETCH_HEAD
[ "$(git -C "$dest" rev-parse HEAD)" = "$commit" ] || die "fetched HEAD is not $commit"
epoch="$(git -C "$dest" log -1 --format=%ct HEAD)"
[[ "$epoch" =~ ^[0-9]+$ ]] || die "no commit time"
rm -rf "$dest/.git"

# What the build contract refuses (SUBMITTING.md).
[ ! -e "$dest/.gitmodules" ] || die "the repository uses git submodules, which the catalog build does not fetch; vendor that code or depend on an npm package"
for f in .npmrc .yarnrc .yarnrc.yml .pnpmfile.cjs; do
  [ ! -e "$dest/$f" ] || die "the repository has $f: the catalog build uses its own npm configuration (public registry, no scripts); remove it"
done
[ ! -e "$dest/node_modules" ] || die "the repository contains node_modules/: commit package-lock.json instead"
found="$(find "$dest" -name node_modules -prune -o -name '*.bpk' -print -quit)"
[ -z "$found" ] || die "the repository contains a .bpk file: the catalog builds the package itself, so a committed one is refused"
size_kib="$(du -sk "$dest" | cut -f1)"
[ "$size_kib" -le $((512 * 1024)) ] || die "the source tree is larger than 512 MiB"
if [ -e "$dest/package.json" ]; then
  node "$CI_DIR/check-lockfile.mjs" "$dest" "$NPM_REGISTRY"
fi
printf 'SOURCE_DATE_EPOCH=%s\n' "$epoch"
