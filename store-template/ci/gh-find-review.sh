#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# gh-find-review.sh <id> <submission sha256> <dest dir>
#   env: GH_TOKEN (actions: read), GITHUB_REPOSITORY, DEFAULT_BRANCH (default main)
#
# Find and download the trusted review of exactly this submission file: the artifact
# "trusted-review-<id>-<first 16 hex of its sha256>" uploaded by a successful run of
# .github/workflows/submission.yml that a maintainer started with workflow_dispatch on the
# default branch of this repository. Runs started by pull requests (whose workflow file the pull
# request can change) and runs on other branches or forks are never accepted. Prints the run id
# and the artifact name; the review lands in <dest dir>.
#
# "On the default branch" is checked by commit, not only by name: a run's head_branch is the ref
# name it ran on, and a tag named like the default branch (`git tag main <any commit>`, then Run
# workflow on that tag) gives head_branch "main" for a workflow file of the tagger's choosing,
# which could upload a clean-looking report under the right artifact name. So the run's commit
# must also be in the default branch's history (the branch's commit is looked up through the
# branches API, which never resolves a tag).

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 3 ] || die "usage: gh-find-review.sh <id> <submission sha256> <dest>"
id="$1" sha="$2" dest="$3"
[[ "$sha" =~ ^[0-9a-f]{64}$ ]] || die "not a sha256"
: "${GITHUB_REPOSITORY:?}" "${GH_TOKEN:?}"
need gh jq
branch="${DEFAULT_BRANCH:-main}"
[[ "$branch" =~ ^[A-Za-z0-9._/-]+$ ]] || die "not a branch name: $branch"
name="trusted-review-$id-${sha:0:16}"
tip="$(gh api "repos/$GITHUB_REPOSITORY/branches/$branch" --jq .commit.sha)"
[[ "$tip" =~ ^[0-9a-f]{40}$ ]] || die "cannot read the commit of $branch"

# on_branch <commit>: is <commit> the tip of the default branch or one of its ancestors?
on_branch() {
  local rel
  [ "$1" = "$tip" ] && return 0
  rel="$(gh api "repos/$GITHUB_REPOSITORY/compare/$1...$tip" --jq .status 2>/dev/null)" || return 1
  [ "$rel" = ahead ] || [ "$rel" = identical ]
}

mapfile -t candidates < <(gh api -X GET "repos/$GITHUB_REPOSITORY/actions/artifacts" -f name="$name" -f per_page=100 \
  --jq '.artifacts | sort_by(.created_at) | reverse | .[] | select(.expired == false) | "\(.workflow_run.id)"')
for run in "${candidates[@]}"; do
  [[ "$run" =~ ^[0-9]+$ ]] || continue
  info="$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$run" \
    --jq '{event, path, conclusion, head_branch, head_sha, repo: .repository.full_name, head_repo: .head_repository.full_name}')"
  if jq -e --arg repo "$GITHUB_REPOSITORY" --arg branch "$branch" '
      .event == "workflow_dispatch" and .conclusion == "success" and .head_branch == $branch
      and .repo == $repo and .head_repo == $repo
      and (.path | test("^\\.github/workflows/submission\\.yml(@refs/heads/[A-Za-z0-9._/-]+)?$"))' <<<"$info" >/dev/null; then
    head_sha="$(jq -r .head_sha <<<"$info")"
    if ! [[ "$head_sha" =~ ^[0-9a-f]{40}$ ]] || ! on_branch "$head_sha"; then
      log "run $run: its commit is not in the history of $branch (a tag or other ref named $branch?); not a trusted review"
      continue
    fi
    mkdir -p "$dest"
    gh run download "$run" --repo "$GITHUB_REPOSITORY" --name "$name" --dir "$dest"
    [ "$(jq -r .submissionSha256 "$dest/review.json")" = "$sha" ] || die "artifact $name of run $run is not about this submission"
    log "trusted review: run $run, artifact $name"
    gh_output review_run "$run"
    gh_output review_artifact "$name"
    printf '%s %s\n' "$run" "$name"
    exit 0
  fi
done
die "no trusted review of this submission file: a maintainer runs the submission workflow for the pull request (Actions > submission > Run workflow) and reads its report before approving the release"
