#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# tests/gh-scripts.sh: the scripts that ask the GitHub API who and what to trust
# (ci/gh-find-review.sh, ci/gh-approver.sh), run against a fake `gh` that answers from canned
# API responses. Covers the runs a trusted review must never come from: a pull_request run, a
# failed run, another repository, and a workflow_dispatch run on a tag named like the default
# branch (head_branch "main", commit outside main's history). Exit 0 when every case passes.

set -euo pipefail
T="$(cd "$(dirname "$0")/.." && pwd)"
W="$(mktemp -d "${TMPDIR:-/tmp}/bathys-gh-XXXXXXXX")"
trap 'rm -rf "$W"' EXIT
pass=0
ok() { pass=$((pass + 1)); printf '  ok  %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

# The fake gh: `gh api [-X M] <path> [-f k=v]... [--jq <filter>]` prints
# $FAKE_GH/api/<path with / as _>.json through the filter (or fails like a 404), and
# `gh run download <run> --repo R --name N --dir D` copies $FAKE_GH/runs/<run>/ into D.
mkdir -p "$W/bin"
cat >"$W/bin/gh" <<'GH'
#!/usr/bin/env bash
set -euo pipefail
fx="${FAKE_GH:?}"
case "$1" in
  api)
    shift
    path="" filter="."
    while [ $# -gt 0 ]; do
      case "$1" in
        -X | -f) shift 2 ;;
        --jq) filter="$2"; shift 2 ;;
        *) path="$1"; shift ;;
      esac
    done
    f="$fx/api/${path//\//_}.json"
    [ -f "$f" ] || { echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
    jq -r "$filter" "$f"
    ;;
  run)
    [ "$2" = download ] || exit 2
    run="$3" dir=""
    shift 3
    while [ $# -gt 0 ]; do
      case "$1" in --dir) dir="$2"; shift 2 ;; *) shift 2 ;; esac
    done
    [ -d "$fx/runs/$run" ] || { echo "gh: no artifact in run $run" >&2; exit 1; }
    mkdir -p "$dir"
    cp -R "$fx/runs/$run/." "$dir/"
    ;;
  *) exit 2 ;;
esac
GH
chmod +x "$W/bin/gh"
export PATH="$W/bin:$PATH" GH_TOKEN=fake GITHUB_REPOSITORY=example/catalog DEFAULT_BRANCH=main
unset GITHUB_ACTIONS GITHUB_OUTPUT GITHUB_STEP_SUMMARY

R=example_catalog
ID=io.example.notes
SHA=1111111111111111111111111111111111111111111111111111111111111111
NAME="trusted-review-$ID-${SHA:0:16}"
TIP=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
OLD=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
EVIL=cccccccccccccccccccccccccccccccccccccccc

fixture() { # fixture <dir>: a repository whose main is at TIP, with OLD in its history
  local fx="$1"
  mkdir -p "$fx/api" "$fx/runs"
  jq -n --arg s "$TIP" '{commit: {sha: $s}}' >"$fx/api/repos_${R}_branches_main.json"
  jq -n '{status: "ahead"}' >"$fx/api/repos_${R}_compare_$OLD...$TIP.json"
  jq -n '{status: "diverged"}' >"$fx/api/repos_${R}_compare_$EVIL...$TIP.json"
  : >"$fx/artifacts"
}
run_info() { # run_info <fx> <run> <event> <conclusion> <head_branch> <head_sha> [<head repo>]
  local fx="$1"
  jq -n --arg e "$3" --arg c "$4" --arg b "$5" --arg s "$6" --arg hr "${7:-example/catalog}" \
    '{event: $e, path: ".github/workflows/submission.yml", conclusion: $c, head_branch: $b, head_sha: $s,
      repository: {full_name: "example/catalog"}, head_repository: {full_name: $hr}}' >"$fx/api/repos_${R}_actions_runs_$2.json"
  mkdir -p "$fx/runs/$2"
  jq -n --arg s "$SHA" --arg r "$2" '{schema: "bathys-catalog-ci/review@1", submissionSha256: $s, run: $r}' >"$fx/runs/$2/review.json"
  # Newest first: artifacts are listed by creation time; later calls are newer.
  printf '%s\n' "$2" >>"$fx/artifacts"
  jq -n --rawfile ids "$fx/artifacts" '{artifacts: [$ids | split("\n")[] | select(. != "") |
      {expired: false, created_at: ("2026-01-01T00:00:0" + .), workflow_run: {id: (. | tonumber)}}]}' \
    >"$fx/api/repos_${R}_actions_artifacts.json"
}
find_review() { FAKE_GH="$1" "$T/ci/gh-find-review.sh" "$ID" "$SHA" "$1/out" 2>"$1/err"; }

# 1. Only the genuine run qualifies: newer runs from a pull request, a failure, a fork and a tag
#    named main are passed over.
fx="$W/a"
fixture "$fx"
run_info "$fx" 1 workflow_dispatch success main "$OLD"
run_info "$fx" 2 pull_request success main "$OLD"
run_info "$fx" 3 workflow_dispatch failure main "$OLD"
run_info "$fx" 4 workflow_dispatch success main "$OLD" evil/catalog
run_info "$fx" 5 workflow_dispatch success main "$EVIL"
out="$(find_review "$fx")" || { cat "$fx/err" >&2; fail "the genuine trusted review was not found"; }
[ "$out" = "1 $NAME" ] || fail "picked '$out' instead of run 1"
[ "$(jq -r .run "$fx/out/review.json")" = 1 ] || fail "downloaded the wrong run"
grep -q "run 5: its commit is not in the history of main" "$fx/err" || fail "the tag-named-main run was not reported"
ok "gh-find-review: run 1 chosen over a pull_request run, a failed run, a fork's run and a run on a tag named main"

# 2. Only the tag-named-main run exists: refused.
fx="$W/b"
fixture "$fx"
run_info "$fx" 7 workflow_dispatch success main "$EVIL"
if find_review "$fx" >/dev/null; then fail "a run on a tag named main was accepted as a trusted review"; fi
grep -q "no trusted review" "$fx/err" || fail "unexpected error: $(cat "$fx/err")"
ok "gh-find-review: a workflow_dispatch run on a tag named main is not a trusted review"

# 3. A run at the branch tip itself is fine (no compare call needed).
fx="$W/c"
fixture "$fx"
run_info "$fx" 8 workflow_dispatch success main "$TIP"
[ "$(find_review "$fx")" = "8 $NAME" ] || { cat "$fx/err" >&2; fail "a run at main's tip was refused"; }
ok "gh-find-review: a run at the tip of main is accepted"

# 4. A run whose artifact is about another submission file: refused after download.
fx="$W/d"
fixture "$fx"
run_info "$fx" 9 workflow_dispatch success main "$OLD"
jq '.submissionSha256 = "2222222222222222222222222222222222222222222222222222222222222222"' "$fx/runs/9/review.json" >"$fx/r" && mv "$fx/r" "$fx/runs/9/review.json"
if find_review "$fx" >/dev/null; then fail "a review of another submission file was accepted"; fi
grep -q "not about this submission" "$fx/err" || fail "unexpected error: $(cat "$fx/err")"
ok "gh-find-review: an artifact whose review.json names another submission file is refused"

# gh-approver.sh: the recorded environment approval decides, and it must be a maintainer.
approvals() { # approvals <fx> <run> <login>...
  local fx="$1" run="$2"
  shift 2
  jq -n --args '[$ARGS.positional[] | {state: "approved", environments: [{name: "release"}], user: {login: .}}]' "$@" \
    >"$fx/api/repos_${R}_actions_runs_${run}_approvals.json"
}
printf '{"maintainers":[{"github":"alice"},{"github":"bob"}]}\n' >"$W/maintainers.json"
fx="$W/e"
mkdir -p "$fx/api"
approvals "$fx" 42 bob
got="$(FAKE_GH="$fx" GITHUB_RUN_ID=42 GITHUB_ACTOR=alice MAINTAINERS_FILE="$W/maintainers.json" "$T/ci/gh-approver.sh" release)"
[ "$got" = bob ] || fail "approver: got '$got'"
approvals "$fx" 43 mallory
if FAKE_GH="$fx" GITHUB_RUN_ID=43 GITHUB_ACTOR=alice MAINTAINERS_FILE="$W/maintainers.json" "$T/ci/gh-approver.sh" release 2>/dev/null; then
  fail "a non-maintainer's approval was accepted"
fi
approvals "$fx" 44 alice
if FAKE_GH="$fx" GITHUB_RUN_ID=44 GITHUB_ACTOR=Alice MAINTAINERS_FILE="$W/maintainers.json" "$T/ci/gh-approver.sh" release 2>/dev/null; then
  fail "a maintainer approving the run they started was accepted (two maintainers)"
fi
printf '[]\n' >"$fx/api/repos_${R}_actions_runs_45_approvals.json"
if FAKE_GH="$fx" GITHUB_RUN_ID=45 GITHUB_ACTOR=alice MAINTAINERS_FILE="$W/maintainers.json" "$T/ci/gh-approver.sh" release 2>/dev/null; then
  fail "a run without a recorded approval was accepted"
fi
ok "gh-approver: a maintainer other than the starter approves; non-maintainers, self-approval and no approval are refused"

echo "gh scripts: $pass checks passed"
