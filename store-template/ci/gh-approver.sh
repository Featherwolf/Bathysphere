#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# gh-approver.sh <environment>
#   env: GH_TOKEN (actions: read), GITHUB_REPOSITORY, GITHUB_RUN_ID, GITHUB_ACTOR
#
# Who approved this run's deployment to <environment>? GitHub records the reviewer of every
# environment approval; that login becomes `review.approvedBy` in the package's signed target
# metadata (SPEC §9.1). No recorded approval (an environment without required reviewers) is an
# error, and so is an approver that maintainers.json does not list. When the environment
# prevents self-review (GOVERNANCE.md, two or more maintainers), the approver also differs from
# the person who started the run; that is GitHub's check, repeated here.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 1 ] || die "usage: gh-approver.sh <environment>"
env_name="$1"
[[ "$env_name" =~ ^[a-z0-9-]+$ ]] || die "not an environment name"
: "${GITHUB_REPOSITORY:?}" "${GITHUB_RUN_ID:?}" "${GH_TOKEN:?}"
need gh jq
login="$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/approvals" --jq "
  [.[] | select(.state == \"approved\") | select([.environments[].name] | index(\"$env_name\") != null) | .user.login]
  | last // empty")"
[ -n "$login" ] || die "no recorded approval for environment $env_name: it must have required reviewers (README \"Keys and environments\")"
"$CI_DIR/governance.sh" approver "$login"
count="$(jq -er '.maintainers | length' "${MAINTAINERS_FILE:-$TEMPLATE_DIR/maintainers.json}")"
if [ "$count" -ge 2 ] && [ "${login,,}" = "${GITHUB_ACTOR,,}" ] && [ "${REQUIRE_SECOND_PERSON:-true}" = true ]; then
  die "$login started this run and approved it; with two or more maintainers another maintainer approves (GOVERNANCE.md)"
fi
printf '%s\n' "$login"
