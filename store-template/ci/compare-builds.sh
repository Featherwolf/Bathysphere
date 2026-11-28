#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# compare-builds.sh <reviewed dir> <rebuilt dir>
#   env: SUBMISSION       one-line JSON from validate-submission.mjs for the merged submission file
#        ALLOW_FINDINGS   true when the approver accepted the review's findings (default false)
#
# The release job's gate (SPEC §9.3 "the release job builds again, compares hashes"): the
# package it just rebuilt from source must be byte for byte the package the maintainer's trusted
# review read, and that review must have been made for exactly this submission file (same bytes,
# so the same repository, commit and build command). Writes <rebuilt dir>/release.json for the
# publish job. Any difference stops the release.
#
# The LLM stage's verdict is enforced like the deterministic findings are (bathys-catalog
# add-package refuses high or critical findings without --allow-findings): a trusted review whose
# LLM stage recommends `reject` or `needs-changes` publishes only with ALLOW_FINDINGS=true, so an
# approval given without opening report.md cannot publish what the review advised against.

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 2 ] || die "usage: compare-builds.sh <reviewed dir> <rebuilt dir>"
reviewed="$(cd "$1" && pwd)"
rebuilt="$(cd "$2" && pwd)"
: "${SUBMISSION:?SUBMISSION is not set}"
need jq

r="$reviewed/review.json"
[ -f "$r" ] || die "the reviewed artifact has no review.json"
[ "$(jq -r .schema "$r")" = "bathys-catalog-ci/review@1" ] || die "review.json has an unknown schema"

want_sub="$(jq -er .sha256 <<<"$SUBMISSION")"
[ "$(jq -r .submissionSha256 "$r")" = "$want_sub" ] ||
  die "the trusted review was made for another version of this submission file; dispatch a review of the merged file first"
[ "$(jq -r .id "$r")" = "$(jq -er .id <<<"$SUBMISSION")" ] || die "the review is for another id"
[ "$(jq -r .sourceCommit "$r")" = "$(jq -er .commit <<<"$SUBMISSION")" ] || die "the review is for another commit"
[ "$(jq -r .sourceRepo "$r")" = "$(jq -er .repo <<<"$SUBMISSION")" ] || die "the review is for another repository"
[ "$(jq -r .storeCheck "$r")" = ok ] || die "the reviewed package did not pass the store check"
rec="$(jq -r '.llm.recommendation // empty' "$r")"
case "$rec" in
  reject | needs-changes)
    [ "${ALLOW_FINDINGS:-false}" = true ] ||
      die "the trusted review's LLM stage recommends $rec: read report.md, then run release.yml by hand with allow_findings to publish anyway"
    log "the LLM stage recommends $rec; published because the approver accepted the findings"
    ;;
  "" | approve | human-review) ;;
  *) die "review.json has an unknown LLM recommendation" ;;
esac

reviewed_sha="$(jq -er .bpkSha256 "$r")"
[ "$(sha256_file "$reviewed/package.bpk")" = "$reviewed_sha" ] || die "the reviewed artifact's package.bpk does not match its review.json"
[ "$(jq -er .bpkSha256 "$reviewed/build.json")" = "$reviewed_sha" ] || die "the reviewed artifact's build.json does not match its review.json"
[ "$(jq -er .input.contentSha256 "$reviewed/check.json")" = "$(jq -er .contentSha256 "$r")" ] ||
  die "the reviewed artifact's check.json is not about its package"

rebuilt_sha="$(sha256_file "$rebuilt/package.bpk")"
[ "$(jq -er .bpkSha256 "$rebuilt/build.json")" = "$rebuilt_sha" ] || die "the rebuilt package does not match its build.json"
if [ "$rebuilt_sha" != "$reviewed_sha" ]; then
  die "the rebuilt package differs from the reviewed one (reviewed sha256 $reviewed_sha, rebuilt $rebuilt_sha): the build is not reproducible from the same source. Usual causes: archive timestamps or file order (pack with bathys-plugin pack), dependencies outside package-lock.json, or output that depends on time or randomness. Nothing was published."
fi

jq -n --slurpfile r "$r" --arg sha "$rebuilt_sha" \
  '{schema: "bathys-catalog-ci/release@1", id: $r[0].id, version: $r[0].version,
    sourceCommit: $r[0].sourceCommit, bpkSha256: $sha, contentSha256: $r[0].contentSha256,
    maxSeverity: $r[0].maxSeverity, llm: $r[0].llm}' >"$rebuilt/release.json"
log "rebuild matches the reviewed package: $(jq -r '.id + " " + .version' "$rebuilt/release.json") sha256 $rebuilt_sha"
gh_output id "$(jq -r .id "$r")"
gh_output version "$(jq -r .version "$r")"
gh_output bpk_sha256 "$rebuilt_sha"
