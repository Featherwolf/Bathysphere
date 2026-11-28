#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# llm-review.sh <review dir>
#   env: ANTHROPIC_API_KEY (only in the trusted llm-review job), or BATHYS_LLM_REPLAY=<recording>
#        BATHYS_LLM_MAX_TOKENS (default 32000), BATHYS_LLM_EFFORT (default high),
#        BATHYS_LLM_MODEL (optional; tools/review's default otherwise)
#
# The LLM stage of tools/review on a finished deterministic review (review.sh): one review pass
# and one refuter pass over the bundle review.sh built (nonce-fenced, capped at
# BATHYS_LLM_MAX_CHARS characters when it was built), then the report is rendered again with the
# LLM result and review.json records its status. It reads the package and the bundle as data and
# runs nothing from them, so the job holding the API key never runs submission code.
#
# Spend per run is bounded by the bundle size (input), max tokens per pass (output, two passes),
# the job timeout, one LLM job at a time in the repository, one LLM review per submission file
# (the workflow refuses a second one unless forced), and the Anthropic workspace spend limit
# (README "LLM review").

# shellcheck source=ci/lib.sh
. "$(dirname "$0")/lib.sh"

[ $# -eq 1 ] || die "usage: llm-review.sh <review dir>"
dir="$(cd "$1" && pwd)"
need jq node
for f in package.bpk bundle.json check.json review.json; do [ -f "$dir/$f" ] || die "$dir has no $f"; done
max_tokens="${BATHYS_LLM_MAX_TOKENS:-32000}"
effort="${BATHYS_LLM_EFFORT:-high}"
[[ "$max_tokens" =~ ^[0-9]{1,6}$ ]] || die "BATHYS_LLM_MAX_TOKENS must be a number"
case "$effort" in low | medium | high | xhigh | max) ;; *) die "BATHYS_LLM_EFFORT must be low, medium, high, xhigh or max" ;; esac

prev=()
[ -f "$dir/previous.bpk" ] && prev=(--prev "$dir/previous.bpk")
extra=()
[ -n "${BATHYS_LLM_REPLAY:-}" ] && extra+=(--replay "$BATHYS_LLM_REPLAY")
[ -n "${BATHYS_LLM_MODEL:-}" ] && extra+=(--model "$BATHYS_LLM_MODEL")
if [ -z "${BATHYS_LLM_REPLAY:-}" ] && [ -z "${ANTHROPIC_API_KEY:-}" ]; then
  die "ANTHROPIC_API_KEY is not set: the LLM stage runs only in the trusted llm-review job"
fi
# The bundle must be the one review.sh made for this package (tools/review checks it too).
[ "$(jq -r .contentSha256 "$dir/bundle.json")" = "$(jq -r .contentSha256 "$dir/review.json")" ] ||
  die "bundle.json was made for another package"

err="$dir/llm.log"
if ! bathys_review llm "$dir/package.bpk" "${prev[@]}" --bundle "$dir/bundle.json" \
  --max-tokens "$max_tokens" --effort "$effort" "${extra[@]}" --out "$dir/llm.json" 2>"$err"; then
  # tools/review never prints the key and scrubs it from errors; show its first lines, prefixed.
  head -n 20 "$err" | sed 's/^/  | /' >&2
  die "the LLM stage failed"
fi
# tools/review's status lines (refusals, fallbacks) stay in llm.log in the artifact: the job log
# of a public repository is public, and it says no more than whether the stage ran.
bathys_review report "$dir/package.bpk" "${prev[@]}" --bundle "$dir/bundle.json" --llm "$dir/llm.json" \
  --out "$dir/report.md" || die "tools/review report failed"

status="$(jq -r '.review.status' "$dir/llm.json")"
rec="$(jq -r '.verdict.recommendation // empty' "$dir/llm.json")"
jq --arg s "$status" --arg r "$rec" '.llm = {status: $s, recommendation: (if $r == "" then null else $r end)}' \
  "$dir/review.json" >"$dir/review.json.new"
mv -- "$dir/review.json.new" "$dir/review.json"
log "LLM stage: $status"
