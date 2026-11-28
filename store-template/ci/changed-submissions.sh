#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# changed-submissions.sh <base-commit> <head-commit> [<repo dir>]
#
# A submission pull request changes exactly one file, submissions/<id>.json, by adding or
# modifying it. Anything else (a second submission, a deletion, a rename, a change to a workflow,
# a script or this file) is refused here: such changes are maintainer changes and go through
# normal review, not through the submission pipeline. Prints the one path on success.
#
# base is the commit the pull request is compared against: the merge commit's first parent for
# pull_request runs, or `git merge-base origin/main <head>` for maintainer-dispatched runs.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -ge 2 ] || die "usage: changed-submissions.sh <base> <head> [<repo dir>]"
base="$1" head="$2" repo="${3:-.}"

git -C "$repo" cat-file -e "$base^{commit}" 2>/dev/null || die "base commit $base is not available"
git -C "$repo" cat-file -e "$head^{commit}" 2>/dev/null || die "head commit $head is not available"

mapfile -d '' fields < <(git -C "$repo" diff --no-renames --no-ext-diff --name-status -z "$base" "$head" --)
[ "${#fields[@]}" -gt 0 ] || die "the pull request changes nothing"
[ "${#fields[@]}" -eq 2 ] || die "a submission pull request changes exactly one file, submissions/<id>.json (this one changes $((${#fields[@]} / 2)) files)"

status="${fields[0]}" path="${fields[1]}"
# Check the path before printing it anywhere (a file name is submission text).
[[ "$path" =~ ^submissions/[a-z0-9][a-z0-9.-]*\.json$ ]] || die "a submission pull request changes only submissions/<id>.json, not other paths"
case "$status" in
  A | M) ;;
  D) die "$path is deleted: removing a plugin is a maintainer action (revoke.yml), not a submission" ;;
  *) die "$path: unsupported change (git status ${status:0:1})" ;;
esac
# The file must be a plain file in the head commit (not a symlink or submodule).
mode="$(git -C "$repo" ls-tree "$head" -- "$path" | cut -d' ' -f1)"
[ "$mode" = 100644 ] || die "$path is not a regular file in the pull request"
printf '%s\n' "$path"
