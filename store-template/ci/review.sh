#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# review.sh <build dir> <out dir>
#   env: SUBMISSION      one-line JSON from validate-submission.mjs
#        PUBLISHED_DIR   checkout of the `published` branch (previous versions; optional)
#        SOURCE_DIR      the fetched source tree, for the build-machine checks (optional)
#        BATHYS_LLM_MAX_CHARS  size cap of the LLM bundle (default 400000 characters)
#
# Reviews <build dir>/package.bpk without running anything from it (SPEC §9.3):
#   1. tools/review `check` (deterministic), against the last approved version when there is one,
#      so an update is reviewed as a diff;
#   2. the store check: bathys-catalog opens the package with the store's strict reader and
#      publishes it into a throw-away catalog signed with throw-away keys, then verifies that
#      catalog like a client would. Whatever the store would refuse at install is refused here,
#      so the review and an install always see the same files;
#   3. consistency: manifest id = submission id, manifest source = the submitted repository, the
#      version is above every published one;
#   4. tools/review `bundle` (the LLM input, for llm-review.sh) and `report` (deterministic only;
#      llm-review.sh renders it again with the LLM result).
# Writes check.json, bundle.json, report.md, [previous.bpk], [source-check.json], store-check.log
# and review.json (the summary the release job compares against) into <out dir>, beside a copy
# of package.bpk and build.json.
#
# Exit status: non-zero only when the package cannot be published (2 and 3) or a tool failed.
# Review findings never fail this script: the
# check status a pull request shows says only whether the pipeline ran, so it is no oracle for
# tuning a submission against the review (README "What is public").

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"
load_pins

[ $# -eq 2 ] || die "usage: review.sh <build dir> <out dir>"
build="$(cd "$1" && pwd)"
mkdir -p "$2"
out="$(cd "$2" && pwd)"
: "${SUBMISSION:?SUBMISSION is not set}"
need jq node tar
max_chars="${BATHYS_LLM_MAX_CHARS:-400000}"
[[ "$max_chars" =~ ^[0-9]{1,7}$ ]] || die "BATHYS_LLM_MAX_CHARS must be a number"

id="$(jq -er .id <<<"$SUBMISSION")"
repo="$(jq -er .repo <<<"$SUBMISSION")"
commit="$(jq -er .commit <<<"$SUBMISSION")"
subsha="$(jq -er .sha256 <<<"$SUBMISSION")"

[ "$build" = "$out" ] || cp -- "$build/package.bpk" "$build/build.json" "$out/"
[ -f "$build/build.log" ] && [ "$build" != "$out" ] && cp -- "$build/build.log" "$out/"
bpk="$out/package.bpk"
bpk_sha="$(sha256_file "$bpk")"
[ "$bpk_sha" = "$(jq -er .bpkSha256 "$out/build.json")" ] || die "package.bpk does not match build.json"

# --- 2. the store check comes first: nothing else reads an archive the store would refuse.
scratch="$(private_tmp)"
trap 'rm -rf "$scratch"' EXIT
store_log="$out/store-check.log"
{
  bathys_catalog init "$scratch/repo" --generate-keys "$scratch/keys"
} >"$store_log" 2>&1 || { sed 's/^/  | /' "$store_log" >&2; die "store check: could not create the scratch catalog"; }

# A first check without --prev gives the manifest id and version.
bathys_review check "$bpk" --out "$scratch/first.json" || die "tools/review check failed"
version="$(jq -r '.manifest.version // empty' "$scratch/first.json")"
mid="$(jq -r '.manifest.id // empty' "$scratch/first.json")"

if ! bathys_catalog add-package "$scratch/repo" "$bpk" --review "$scratch/first.json" \
  --approved-by store-check --source-commit "$commit" --keys "$scratch/keys" --allow-findings \
  >>"$store_log" 2>&1; then
  sed 's/^/  | /' "$store_log" >&2
  die "store check: bathys-catalog refuses this package (see store-check.log); the store would refuse to install it"
fi
bathys_catalog verify "$scratch/repo" >>"$store_log" 2>&1 || {
  sed 's/^/  | /' "$store_log" >&2
  die "store check: the scratch catalog does not verify"
}

# --- 3. consistency with the submission and the published catalog.
[ "$mid" = "$id" ] || die "the package's manifest id is not the submission's id ($id)"
[ -n "$version" ] || die "the package has no manifest version"
# The store accepted the archive, so every reader sees the same manifest.json.
name="manifest.json"
members="$(tar -tzf "$bpk")"
grep -qx 'manifest.json' <<<"$members" || name="./manifest.json"
msource="$(tar -xzOf "$bpk" -- "$name" | jq -r '.source // empty')"
norm="${repo%.git}"
norm="${norm%/}"
case "$msource" in
  "$norm" | "$norm/"* | "$norm.git") ;;
  *) die "the manifest's source must be the submitted repository $norm (or a path below it)" ;;
esac

prev_args=()
previous=""
if [ -n "${PUBLISHED_DIR:-}" ]; then
  info="$(node "$CI_DIR/catalog-info.mjs" "$PUBLISHED_DIR" "$id" "$version")" || die "cannot read the published catalog"
  [ "$(jq -r .newer <<<"$info")" = true ] ||
    die "version $version is not above every published version of $id ($(jq -r '.published | join(", ")' <<<"$info")); published versions are immutable"
  previous="$(jq -r '.previous // empty' <<<"$info")"
  if [ -n "$previous" ]; then
    prev_target="$PUBLISHED_DIR/$(jq -r .previousTarget <<<"$info")"
    [ -f "$prev_target" ] || die "the published catalog lists $id $previous but has no package file for it"
    cp -- "$prev_target" "$out/previous.bpk"
    prev_args=(--prev "$out/previous.bpk")
  fi
fi

# --- 1. the deterministic review (against the previous version for updates).
bathys_review check "$bpk" "${prev_args[@]}" --out "$out/check.json" || die "tools/review check failed"
content_sha="$(jq -er .input.contentSha256 "$out/check.json")"

if [ -n "${SOURCE_DIR:-}" ] && [ -d "$SOURCE_DIR" ]; then
  # Build-machine checks over the source checkout (lifecycle scripts, dependencies, lockfile
  # registries, build scripts). Package-layout findings in it are expected for a source tree.
  bathys_review check "$SOURCE_DIR" --out "$out/source-check.json" || log "review: the source check failed (not fatal)"
fi

# --- 4. bundle and the deterministic report (llm-review.sh adds the LLM stage).
bathys_review bundle "$bpk" "${prev_args[@]}" --max-chars "$max_chars" --out "$out/bundle.json" || die "tools/review bundle failed"
bathys_review report "$bpk" "${prev_args[@]}" --bundle "$out/bundle.json" --out "$out/report.md" ||
  die "tools/review report failed"
llm_status=skipped

jq -n --slurpfile b "$out/build.json" --slurpfile c "$out/check.json" \
  --arg id "$id" --arg version "$version" --arg previous "$previous" --arg sub "$subsha" \
  --arg repo "$repo" --arg commit "$commit" --arg bpk "$bpk_sha" --arg content "$content_sha" \
  --arg llm "$llm_status" --arg tools "${BATHYS_TOOLS_REV:-unknown}" \
  '{schema: "bathys-catalog-ci/review@1", id: $id, version: $version,
    previous: (if $previous == "" then null else $previous end),
    submissionSha256: $sub, sourceRepo: $repo, sourceCommit: $commit,
    bpkSha256: $bpk, contentSha256: $content, image: $b[0].image, sandbox: $b[0].sandbox,
    maxSeverity: $c[0].maxSeverity, route: $c[0].route, storeCheck: "ok",
    llm: {status: $llm, recommendation: null},
    tools: $tools}' >"$out/review.json"

log "reviewed $id $version${previous:+ (update from $previous)}: report.md written; store check ok"
gh_output id "$id"
gh_output version "$version"
gh_output bpk_sha256 "$bpk_sha"
