#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# dry-run.sh [--keep] [--sandbox bwrap|docker]
#
# Runs every workflow's steps locally, with the same ci/ scripts the workflows call, against a
# catalog made from scratch in a temporary directory, and checks the results:
#
#   key ceremony     5 offline root keys (one signing like a hardware token would), 3 of 5 sign,
#                    first targets/snapshot/timestamp, verify
#   submission.yml   a pull request adding submissions/<id>.json: changed-files rule, schema,
#                    governance, fetch at the pinned commit, sandboxed build (npm ci, then no
#                    network, probed), tools/review, the store check, the LLM stage (replayed from
#                    dry-run/llm-recording.json: no API call), the trusted review artifact
#   release.yml      rebuild, hash comparison, approver check, add-package with the release keys,
#                    push to the published branch, deploy (Pages staging and the R2 upload order),
#                    then `bathys-catalog serve` and a mirror of what it serves, verified against
#                    the pinned root
#   an update        1.0.1 reviewed as a diff against 1.0.0
#   timestamp.yml    refresh with the online keys only (and proof they cannot sign targets)
#   revoke.yml       a plugin and a provider revocation
#   release resign   targets/plugins re-signed; expiry alarms
#   root rotation    a lost root key replaced (KEY-CEREMONY.md), clients follow the chain
#   failure cases    each refusal the pipeline promises (README "What the pipeline refuses")
#
# Needs: bash, git, jq, node 22, openssl, tar, curl, and bwrap (default) or docker; the Bathysphere
# checkout this template sits in (BATHYSPHERE_DIR) with tools/review built and bathys-catalog
# built or buildable (BATHYS_CATALOG may point at a binary). Nothing here needs network or root.

set -euo pipefail
T="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=ci/lib.sh
. "$T/ci/lib.sh"
umask 022

keep=0
sandbox="${BATHYS_SANDBOX:-bwrap}"
while [ $# -gt 0 ]; do
  case "$1" in
    --keep) keep=1 ;;
    --sandbox) sandbox="$2"; shift ;;
    *) die "usage: dry-run.sh [--keep] [--sandbox bwrap|docker]" ;;
  esac
  shift
done
export BATHYS_SANDBOX="$sandbox"
need git jq node openssl tar curl sha256sum

export BATHYSPHERE_DIR="${BATHYSPHERE_DIR:-$(cd "$T/.." && pwd)}"
if [ -z "${BATHYS_CATALOG:-}" ]; then
  for b in "$BATHYSPHERE_DIR/target/release/bathys-catalog" "$BATHYSPHERE_DIR/target/debug/bathys-catalog"; do
    if [ -x "$b" ]; then export BATHYS_CATALOG="$b"; break; fi
  done
fi

W="$(mktemp -d "${TMPDIR:-/tmp}/bathys-XXXXXXXX")"
serve_pid=""
cleanup() {
  if [ -n "$serve_pid" ]; then kill "$serve_pid" 2>/dev/null || true; fi
  if [ $keep = 1 ]; then log "dry run kept in $W"; else rm -rf "$W"; fi
}
trap cleanup EXIT

checks=0
ok() { checks=$((checks + 1)); printf '  ok  %s\n' "$*"; }
section() { printf '\n== %s\n' "$*"; }
# expect_fail <what> <message regex> <command...>: the command must fail and say why.
# It runs in a background subshell, so `set -e` stays in force inside job functions (a command
# that is part of an `if` condition would switch it off and hide the failure being tested).
expect_fail() {
  local what="$1" re="$2" out="$W/expect-fail.out" pid rc=0
  shift 2
  ("$@") >"$out" 2>&1 &
  pid=$!
  wait "$pid" || rc=$?
  if [ "$rc" -eq 0 ]; then
    tail -n 20 "$out" >&2
    die "expected a refusal: $what"
  fi
  grep -Eq -- "$re" "$out" || { tail -n 20 "$out" >&2; die "refused, but not with /$re/: $what"; }
  ok "refused: $what"
}

# Git identity and the URL rewrite that makes https://github.com/example/<name> fetch from a local
# repository (the submission keeps its real-looking https URL; fetch-source.sh is unchanged).
export GIT_CONFIG_GLOBAL="$W/gitconfig" GIT_CONFIG_NOSYSTEM=1
git config --global user.name "dry run"
git config --global user.email "dry-run@invalid"
git config --global init.defaultBranch main
git config --global advice.detachedHead false
git config --global url."file://$W/sources/".insteadOf "https://github.com/example/"
git config --global uploadpack.allowAnySHA1InWant true
export GIT_ALLOW_PROTOCOL=https:file

section "tools (setup-tools.sh, local checkout)"
"$CI_DIR/setup-tools.sh" >"$W/tools.env"
while IFS='=' read -r k v; do export "$k=$v"; done <"$W/tools.env"
ok "bathys-catalog: $BATHYS_CATALOG"
ok "tools/review: $BATHYS_REVIEW_CLI"

section "workflow rules (tests/lint-workflows.py)"
if python3 -c 'import yaml' 2>/dev/null; then
  python3 "$T/tests/lint-workflows.py" "$T/.github/workflows"
  ok "every action pinned by commit, no expressions in run:, permissions per job, secrets only in environments"
else
  log "dry run: PyYAML is not installed; workflow lint skipped"
fi

section "who and what the GitHub API scripts trust (tests/gh-scripts.sh, fake gh)"
bash "$T/tests/gh-scripts.sh" >"$W/gh-scripts.log" 2>&1 || { cat "$W/gh-scripts.log" >&2; die "tests/gh-scripts.sh failed"; }
ok "trusted reviews only from dispatch runs whose commit is on main (not a tag named main), approvers only maintainers other than the starter"

section "submission schema and validator agree"
node "$T/tests/schema-agreement.mjs" "$BATHYSPHERE_DIR"
ok "schemas/submission.schema.json and ci/validate-submission.mjs agree on every case"

# ---------------------------------------------------------------------------------------------
section "key ceremony (KEY-CEREMONY.md)"
K="$W/keys"
mkdir -p "$K/offline" "$K/online" "$W/ceremony"
for n in 1 2 3 4 5 6; do
  openssl genpkey -algorithm ed25519 -out "$K/offline/root-$n.pem" 2>/dev/null
  openssl pkey -in "$K/offline/root-$n.pem" -pubout -out "$K/offline/root-$n.pub.pem"
done
for r in targets plugins snapshot timestamp; do
  openssl genpkey -algorithm ed25519 -out "$K/online/$r.pem" 2>/dev/null
  openssl pkey -in "$K/online/$r.pem" -pubout -out "$K/online/$r.pub.pem"
done
P="$W/published"
bathys_catalog init "$P" --ceremony \
  --root-key "$K/offline/root-1.pub.pem" --root-key "$K/offline/root-2.pub.pem" --root-key "$K/offline/root-3.pub.pem" \
  --root-key "$K/offline/root-4.pub.pem" --root-key "$K/offline/root-5.pub.pem" \
  --targets-key "$K/online/targets.pub.pem" --plugins-key "$K/online/plugins.pub.pem" \
  --snapshot-key "$K/online/snapshot.pub.pem" --timestamp-key "$K/online/timestamp.pub.pem" \
  --request "$W/ceremony/root-1.req.json" >/dev/null
[ ! -e "$P/metadata/1.root.json" ] || die "the root must not be published before it is signed"
ok "init --ceremony: unsigned root staged, request written"
# Holders 1 and 3 sign with bathys-catalog on their offline machines.
for n in 1 3; do
  bathys_catalog sign --request "$W/ceremony/root-1.req.json" --key "$K/offline/root-$n.pem" --out "$W/ceremony/sig-$n.json" >/dev/null
done
# Holder 5 signs like a hardware token: raw Ed25519 over the extracted bytes, then wrapped.
node "$CI_DIR/make-signature.mjs" extract "$W/ceremony/root-1.req.json" "$W/ceremony/canonical.bin" >/dev/null
[ "$(sha256_file "$W/ceremony/canonical.bin")" = "$(jq -r .sha256 "$W/ceremony/root-1.req.json")" ] || die "extracted bytes differ"
openssl pkeyutl -sign -rawin -inkey "$K/offline/root-5.pem" -in "$W/ceremony/canonical.bin" -out "$W/ceremony/sig-5.bin"
node "$CI_DIR/make-signature.mjs" wrap "$W/ceremony/root-1.req.json" "$W/ceremony/sig-5.bin" \
  "$K/offline/root-5.pub.pem" "$W/ceremony/sig-5.json" >/dev/null
ok "3 holders signed (one through the hardware-token path: extract, raw Ed25519, wrap)"
expect_fail "a signature by a key the request is not for" "not one of the keys" \
  bathys_catalog sign --request "$W/ceremony/root-1.req.json" --key "$K/offline/root-6.pem" --out "$W/ceremony/sig-6.json"
out="$(bathys_catalog sign "$P" --root-signature "$W/ceremony/sig-1.json" --root-signature "$W/ceremony/sig-3.json")"
grep -q "waiting for more" <<<"$out" || die "2 of 5 signatures should not publish the root"
ok "2 of 5 signatures: root not published yet"
out="$(bathys_catalog sign "$P" --root-signature "$W/ceremony/sig-5.json")"
grep -q "published" <<<"$out" || die "3 of 5 signatures should publish the root"
[ -f "$P/metadata/1.root.json" ] || die "root not published"
ok "3 of 5: metadata/1.root.json published"
bathys_catalog sign "$P" --keys "$K/online" >/dev/null
bathys_catalog verify "$P" --root "$P/metadata/1.root.json" >/dev/null
cp "$P/metadata/1.root.json" "$W/pinned-root.json"
# What the ceremony writes into ci/pins.env (the environment overrides the pin here).
CATALOG_ROOT_SHA256="$(sha256_file "$W/pinned-root.json")"
export CATALOG_ROOT_SHA256
node "$CI_DIR/check-published.mjs" "$P" "$CATALOG_ROOT_SHA256"
ok "first targets, plugins, snapshot, timestamp signed; catalog verifies against the pinned root"

# The catalog repository: main (this template) and the orphan published branch.
section "catalog repository (main + published branch)"
git init -q --bare "$W/catalog.git"
M="$W/main"
git init -q "$M"
(cd "$T" && tar --exclude=./dry-run --exclude=./tests -cf - .) | tar -C "$M" -xf -
cp -R "$T/tests" "$M/tests"
jq '.maintainers = [{"github": "alice", "name": "Alice"}]' "$T/maintainers.json" >"$M/maintainers.json"
git -C "$M" add -A
git -C "$M" commit -q -m "catalog repository from store-template"
git -C "$M" remote add origin "$W/catalog.git"
git -C "$M" push -q origin main
git -C "$P" init -q
git -C "$P" checkout -q --orphan published
git -C "$P" add -A
git -C "$P" commit -q -m "Key ceremony: root v1, first targets, snapshot, timestamp"
git -C "$P" remote add origin "$W/catalog.git"
git -C "$P" push -q origin published
ok "main and published pushed to the catalog remote"

# ---------------------------------------------------------------------------------------------
# The plugin's own repository, with one commit per version.
S="$W/sources/dry-run-notes"
mkdir -p "$S"
cp -R "$T/dry-run/plugin/." "$S/"
git -C "$S" init -q
git -C "$S" add -A
git -C "$S" commit -q -m "Dry Run Notes 1.0.0"
c100="$(git -C "$S" rev-parse HEAD)"

# The jobs. Each is what its workflow job runs, with the same scripts and variables.
submission_file() { # submission_file <id> <commit> [<cmd>]
  if [ -n "${3:-}" ]; then
    jq -n --arg id "$1" --arg c "$2" --arg cmd "$3" '{id: $id, source: {repo: "https://github.com/example/dry-run-notes", commit: $c}, build: {cmd: $cmd}}'
  else
    jq -n --arg id "$1" --arg c "$2" '{id: $id, source: {repo: "https://github.com/example/dry-run-notes", commit: $c}, build: {}}'
  fi
}
open_pr() { # open_pr <branch> <author> <file path> <content> : a PR branch in a clone of main
  local br="$1" path="$3" content="$4" c
  c="$W/pr-$br"
  rm -rf "$c"
  git clone -q "$W/catalog.git" "$c"
  git -C "$c" checkout -q -b "$br"
  mkdir -p "$(dirname "$c/$path")"
  printf '%s\n' "$content" >"$c/$path"
  git -C "$c" add -A
  git -C "$c" commit -q -m "Submit $path"
  printf '%s\n' "$c"
}
job_validate() { # job_validate <pr clone> <author> -> prints SUBMISSION
  local c="$1" author="$2" path f
  path="$("$CI_DIR/changed-submissions.sh" "$(git -C "$c" merge-base origin/main HEAD)" HEAD "$c")"
  f="$(mktemp "$W/submission-XXXX.json")"
  git -C "$c" show "HEAD:$path" >"$f"
  node "$CI_DIR/validate-submission.mjs" "$f" --name "$path"
  MAINTAINERS_FILE="$W/main/maintainers.json" "$CI_DIR/governance.sh" author "$author"
}
job_build() { # job_build <SUBMISSION> <out dir>
  local sub="$1" out="$2" src epoch
  src="$out.src"
  epoch="$("$CI_DIR/fetch-source.sh" "$(jq -r .repo <<<"$sub")" "$(jq -r .commit <<<"$sub")" "$src")"
  epoch="${epoch#SOURCE_DATE_EPOCH=}"
  BUILD_CMD="$(jq -r .cmd <<<"$sub")" SUBMISSION_ID="$(jq -r .id <<<"$sub")" SOURCE_DATE_EPOCH="$epoch" \
    SOURCE_REPO="$(jq -r .repo <<<"$sub")" SOURCE_COMMIT="$(jq -r .commit <<<"$sub")" \
    SUBMISSION_SHA256="$(jq -r .sha256 <<<"$sub")" \
    "$CI_DIR/sandbox-build.sh" "$src" "$out"
}
published_clone() { # a fresh clone of the published branch, as actions/checkout makes it
  local d="$1"
  rm -rf "$d"
  git clone -q --branch published "$W/catalog.git" "$d"
}
job_review() { # job_review <SUBMISSION> <build dir> <review dir>: like CI, a fresh fetch of the source
  local pub="$W/review-published" src="$3.src"
  published_clone "$pub"
  rm -rf "$src"
  "$CI_DIR/fetch-source.sh" "$(jq -r .repo <<<"$1")" "$(jq -r .commit <<<"$1")" "$src" >/dev/null
  SUBMISSION="$1" PUBLISHED_DIR="$pub" SOURCE_DIR="$src" "$CI_DIR/review.sh" "$2" "$3"
}
release_env() { # the release environment's secrets
  export TUF_TARGETS_KEY TUF_PLUGINS_KEY TUF_SNAPSHOT_KEY TUF_TIMESTAMP_KEY
  TUF_TARGETS_KEY="$(cat "$K/online/targets.pem")"
  TUF_PLUGINS_KEY="$(cat "$K/online/plugins.pem")"
  TUF_SNAPSHOT_KEY="$(cat "$K/online/snapshot.pem")"
  TUF_TIMESTAMP_KEY="$(cat "$K/online/timestamp.pem")"
}
online_env() { # the online environment's secrets: snapshot and timestamp only
  unset TUF_TARGETS_KEY TUF_PLUGINS_KEY
  export TUF_SNAPSHOT_KEY TUF_TIMESTAMP_KEY
  TUF_SNAPSHOT_KEY="$(cat "$K/online/snapshot.pem")"
  TUF_TIMESTAMP_KEY="$(cat "$K/online/timestamp.pem")"
}
job_release() { # job_release <SUBMISSION> <trusted review dir> <approver> <run dir> [allow findings]
  local sub="$1" reviewed="$2" approver="$3" run="$4" allow="${5:-false}" keys
  job_build "$sub" "$run/rebuilt" >/dev/null
  SUBMISSION="$sub" ALLOW_FINDINGS="$allow" "$CI_DIR/compare-builds.sh" "$reviewed" "$run/rebuilt"
  MAINTAINERS_FILE="$W/main/maintainers.json" "$CI_DIR/governance.sh" approver "$approver"
  published_clone "$run/catalog"
  release_env
  keys="$run/keys"
  "$CI_DIR/keys.sh" "$keys" targets plugins snapshot timestamp
  RELEASE_DIR="$run/rebuilt" REVIEW_CHECK="$reviewed/check.json" APPROVED_BY="$approver" \
    SOURCE_COMMIT="$(jq -r .commit <<<"$sub")" REPORT_TARGET="run-0/trusted-review-$(jq -r .id <<<"$sub")-$(jq -r '.sha256[:16]' <<<"$sub")" \
    ROLLOUT=100 ALLOW_FINDINGS="$allow" KEYS_DIR="$keys" \
    "$CI_DIR/with-published.sh" "$run/catalog" "Publish $(jq -r .id <<<"$sub")" -- "$CI_DIR/catalog-op.sh" add-package
  "$CI_DIR/keys.sh" --wipe "$keys"
}
job_deploy_and_check() { # stage, R2 order, serve, mirror over HTTP, verify against the pinned root
  local run="$1" url
  published_clone "$run/deploy"
  "$CI_DIR/stage-site.sh" "$run/deploy" "$run/site"
  R2_ACCOUNT_ID=0123456789abcdef0123456789abcdef R2_BUCKET=bathys-dry-run BATHYS_DEPLOY_DRY_RUN=1 \
    "$CI_DIR/deploy-r2.sh" "$run/site" >"$run/r2-order.txt"
  [ "$(tail -n 1 "$run/r2-order.txt")" = "PUT metadata/timestamp.json (no-cache)" ] || die "R2 upload order: timestamp.json is not last"
  case "$(head -n 1 "$run/r2-order.txt")" in "PUT targets/"*) ;; *) die "R2 upload order: targets are not first" ;; esac
  [ -z "$(find "$run/site" \( -name bathys-catalog.json -o -name staged \) -print)" ] || die "the site holds files that are not served"
  # bathys-catalog serve serves only metadata/ and targets/ of a repository directory.
  "$BATHYS_CATALOG" serve "$run/deploy" --addr 127.0.0.1:0 >"$W/serve.log" 2>&1 &
  serve_pid=$!
  for _ in $(seq 1 100); do grep -q 'serving' "$W/serve.log" && break; sleep 0.1; done
  url="$(sed -n 's/.* at \(http:[^ ]*\)$/\1/p' "$W/serve.log")"
  [ -n "$url" ] || die "bathys-catalog serve did not start"
  rm -rf "$run/mirror"
  node "$CI_DIR/mirror.mjs" "$url" "$run/mirror" >/dev/null
  bathys_catalog verify "$run/mirror" --root "$W/pinned-root.json"
  # What is served is what was staged for Pages and R2.
  (cd "$run/mirror" && find . -type f) | while IFS= read -r f; do
    cmp -s "$run/mirror/$f" "$run/site/$f" || die "served $f differs from the staged site"
  done
  kill "$serve_pid" 2>/dev/null || true
  wait "$serve_pid" 2>/dev/null || true
  serve_pid=""
}

# ---------------------------------------------------------------------------------------------
section "governance: public submissions open only with a second maintainer"
expect_fail "a non-maintainer's submission while there is one maintainer" "not open yet" \
  env MAINTAINERS_FILE="$M/maintainers.json" "$CI_DIR/governance.sh" author carol
env MAINTAINERS_FILE="$M/maintainers.json" "$CI_DIR/governance.sh" author alice
ok "a maintainer's own submission is accepted with one maintainer"
jq '.maintainers += [{"github": "bob", "name": "Bob"}]' "$M/maintainers.json" >"$M/maintainers.json.new"
mv "$M/maintainers.json.new" "$M/maintainers.json"
git -C "$M" commit -q -am "Second maintainer: public submissions open"
git -C "$M" push -q origin main
env MAINTAINERS_FILE="$M/maintainers.json" "$CI_DIR/governance.sh" author carol
ok "with two maintainers anyone's submission is accepted"
expect_fail "a release approved by a non-maintainer" "not a catalog maintainer" \
  env MAINTAINERS_FILE="$M/maintainers.json" "$CI_DIR/governance.sh" approver carol

# ---------------------------------------------------------------------------------------------
ID=io.example.dryrun.notes
section "submission.yml: pull request #1 adds $ID 1.0.0 (by carol)"
pr1="$(open_pr pr1 carol "submissions/$ID.json" "$(submission_file "$ID" "$c100")")"
SUB1="$(job_validate "$pr1" carol)"
ok "validate: one submission file, schema ok, governance ok"
R1="$W/run1"
job_build "$SUB1" "$R1/build"
grep -q '^offline$' "$R1/build/build.log" || die "the network probe did not run"
[ "$(jq -r .cmd "$R1/build/build.json")" = "npx --no bathys-plugin pack" ] || die "the default build command was not used"
ok "build: npm ci, network probe offline, build without network, one .bpk ($(jq -r .bpkSha256 "$R1/build/build.json" | cut -c1-12)…)"
job_review "$SUB1" "$R1/build" "$R1/review"
for f in check.json bundle.json report.md review.json store-check.log source-check.json package.bpk build.json; do
  [ -f "$R1/review/$f" ] || die "review artifact misses $f"
done
[ "$(jq -r .input.contentSha256 "$R1/review/check.json")" = "$(jq -r .contentSha256 "$R1/review/review.json")" ] || die "review.json digest"
ok "review: check.json, bundle.json, report.md, source-check.json; store check passed"
expect_fail "the LLM stage without an API key" "ANTHROPIC_API_KEY is not set" env -u ANTHROPIC_API_KEY "$CI_DIR/llm-review.sh" "$R1/review"
BATHYS_LLM_REPLAY="$T/dry-run/llm-recording.json" "$CI_DIR/llm-review.sh" "$R1/review"
[ "$(jq -r .llm.status "$R1/review/review.json")" = ok ] || die "LLM status not recorded"
grep -q "Dry-run recording" "$R1/review/report.md" || die "the report does not include the LLM result"
ok "llm-review: replayed review and refuter passes, report rendered with the LLM result"

section "release.yml: rebuild, compare, approve, sign, publish, deploy"
allow=false
case "$(jq -r .maxSeverity "$R1/review/review.json")" in critical | high) allow=true ;; esac
job_release "$SUB1" "$R1/review" bob "$R1/release" "$allow"
ok "published $ID 1.0.0 (approved by bob)"
# (Output captured first: with pipefail, grep -q closing the pipe early would fail git log.)
log_published="$(git -C "$W/catalog.git" log --oneline published)"
grep -q "Publish $ID" <<<"$log_published" || die "no publish commit on the published branch"
job_deploy_and_check "$R1/release"
ok "deploy: site staged, R2 order targets..timestamp, served catalog mirrors and verifies"
custom="$(jq --arg t "packages/$ID/$ID-1.0.0.bpk" '.signed.targets[$t].custom' "$R1/release/mirror/metadata/plugins.json")"
[ "$(jq -r .review.approvedBy <<<"$custom")" = bob ] || die "approvedBy not in the target metadata"
[ "$(jq -r .sourceCommit <<<"$custom")" = "$c100" ] || die "sourceCommit not in the target metadata"
ok "target custom metadata: approvedBy bob, sourceCommit, rollout $(jq -r .rollout.percent <<<"$custom")%"

# ---------------------------------------------------------------------------------------------
section "update: pull request #2 moves $ID to 1.0.1 (reviewed as a diff)"
jq '.version = "1.0.1"' "$S/manifest.json" >"$S/manifest.json.new" && mv "$S/manifest.json.new" "$S/manifest.json"
sed -i 's/No note yet\./No note yet. Press A to add one./' "$S/src/main.js"
git -C "$S" commit -q -am "Dry Run Notes 1.0.1"
c101="$(git -C "$S" rev-parse HEAD)"
pr2="$(open_pr pr2 carol "submissions/$ID.json" "$(submission_file "$ID" "$c101" "npm run build")")"
SUB2="$(job_validate "$pr2" carol)"
R2="$W/run2"
job_build "$SUB2" "$R2/build" >/dev/null
job_review "$SUB2" "$R2/build" "$R2/review"
[ "$(jq -r .previous "$R2/review/review.json")" = 1.0.0 ] || die "the update was not reviewed against 1.0.0"
[ "$(jq -r '.previous.version' "$R2/review/check.json")" = 1.0.0 ] || die "check.json has no previous version"
[ "$(jq '.diff.files | length' "$R2/review/check.json")" -ge 1 ] || die "check.json has no diff"
ok "review --prev 1.0.0: diff in check.json and report.md"
BATHYS_LLM_REPLAY="$T/dry-run/llm-recording.json" "$CI_DIR/llm-review.sh" "$R2/review"
allow=false
case "$(jq -r .maxSeverity "$R2/review/review.json")" in critical | high) allow=true ;; esac
job_release "$SUB2" "$R2/review" alice "$R2/release" "$allow"
job_deploy_and_check "$R2/release"
[ "$(jq -r --arg id "$ID" '.plugins[] | select(.id == $id) | [.versions[].version] | join(",")' "$R2/release/mirror/targets/index/catalog.json")" = "1.0.1,1.0.0" ] ||
  die "catalog.json does not list 1.0.1 and 1.0.0"
ok "published 1.0.1; catalog lists 1.0.1, 1.0.0"

# ---------------------------------------------------------------------------------------------
section "what the pipeline refuses"
pr3="$(open_pr pr3 carol "submissions/$ID.json" "$(submission_file "$ID" "$c101" "npm run build && true")")"
mkdir -p "$pr3/.github/workflows" && echo "# changed" >>"$pr3/.github/workflows/submission.yml"
git -C "$pr3" add -A && git -C "$pr3" commit -q -m "also change a workflow"
expect_fail "a submission PR that also changes a workflow" "exactly one file" \
  "$CI_DIR/changed-submissions.sh" "$(git -C "$pr3" merge-base origin/main HEAD)" HEAD "$pr3"
pr4="$(open_pr pr4 carol "submissions/io.example.other.json" "$(submission_file "$ID" "$c101")")"
expect_fail "a file name that differs from the id" "must be named" job_validate "$pr4" carol
pr5="$(open_pr pr5 carol "submissions/$ID.json" "$(submission_file "$ID" main)")"
expect_fail "a branch name instead of a commit" "full lowercase commit id" job_validate "$pr5" carol
git -C "$S" rm -q --cached package-lock.json && git -C "$S" commit -q -m "drop the lockfile" && cnolock="$(git -C "$S" rev-parse HEAD)"
git -C "$S" checkout -q "$c101" -- package-lock.json && git -C "$S" commit -q -m "restore the lockfile"
expect_fail "a repository without package-lock.json" "without package-lock.json" \
  "$CI_DIR/fetch-source.sh" https://github.com/example/dry-run-notes "$cnolock" "$W/nolock"
printf 'registry=https://evil.example/\n' >"$S/.npmrc" && git -C "$S" add .npmrc && git -C "$S" commit -q -m "npmrc" && cnpmrc="$(git -C "$S" rev-parse HEAD)"
git -C "$S" rm -q .npmrc && git -C "$S" commit -q -m "no npmrc"
expect_fail "a repository with its own .npmrc" "has .npmrc" \
  "$CI_DIR/fetch-source.sh" https://github.com/example/dry-run-notes "$cnpmrc" "$W/npmrc"
expect_fail "a commit that does not exist" "could not fetch" \
  "$CI_DIR/fetch-source.sh" https://github.com/example/dry-run-notes 0123456789abcdef0123456789abcdef01234567 "$W/nocommit"
netsub="$(jq -c '.cmd = "BATHYS_DRYRUN_NEEDS_NETWORK=1 npm run build"' <<<"$SUB2")"
expect_fail "a build that needs the network" "the build command failed" job_build "$netsub" "$W/run-net"
grep -q "no network" "$W/run-net/build.log" || die "the network build did not fail for lack of network"
nobpk="$(jq -c '.cmd = "true"' <<<"$SUB2")"
expect_fail "a build that leaves no .bpk" "exactly one .bpk" job_build "$nobpk" "$W/run-nobpk"
twobpk="$(jq -c '.cmd = "npm run build && cp dist/*.bpk dist/copy.bpk"' <<<"$SUB2")"
expect_fail "a build that leaves two .bpk files" "exactly one .bpk" job_build "$twobpk" "$W/run-twobpk"
expect_fail "re-publishing a published version" "not above every published version" \
  job_review "$SUB2" "$R2/build" "$W/run-again-review"
# A rebuild that differs from the reviewed bytes (a non-reproducible build).
cp -R "$R2/release/rebuilt" "$W/tampered"
printf 'x' >>"$W/tampered/package.bpk"
jq --arg s "$(sha256_file "$W/tampered/package.bpk")" '.bpkSha256 = $s' "$W/tampered/build.json" >"$W/tampered/b.json" && mv "$W/tampered/b.json" "$W/tampered/build.json"
expect_fail "a rebuild that differs from the reviewed package" "differs from the reviewed one" \
  env SUBMISSION="$SUB2" "$CI_DIR/compare-builds.sh" "$R2/review" "$W/tampered"
expect_fail "a review made for another submission file" "another version of this submission file" \
  env SUBMISSION="$SUB1" "$CI_DIR/compare-builds.sh" "$R2/review" "$R2/release/rebuilt"
# The LLM verdict gates the release like high findings do.
cp -R "$R2/review" "$W/rejected"
jq '.llm.recommendation = "reject"' "$W/rejected/review.json" >"$W/rejected/r.json" && mv "$W/rejected/r.json" "$W/rejected/review.json"
expect_fail "a trusted review whose LLM stage recommends reject, without allow_findings" "recommends reject" \
  env SUBMISSION="$SUB2" ALLOW_FINDINGS=false "$CI_DIR/compare-builds.sh" "$W/rejected" "$R2/release/rebuilt"
SUBMISSION="$SUB2" ALLOW_FINDINGS=true "$CI_DIR/compare-builds.sh" "$W/rejected" "$R2/release/rebuilt" 2>/dev/null
ok "with allow_findings (the approver read report.md) the same review passes the gate"
# A package the store refuses: a symlink entry (tools/review flags it; the store refuses it).
mkdir -p "$W/badpkg" && tar -xzf "$R2/build/package.bpk" -C "$W/badpkg" && ln -s /etc/passwd "$W/badpkg/assets-link"
mkdir -p "$W/run-bad/build" && tar --format=ustar -C "$W/badpkg" -czf "$W/run-bad/build/package.bpk" . &&
  jq --arg s "$(sha256_file "$W/run-bad/build/package.bpk")" '.bpkSha256 = $s' "$R2/build/build.json" >"$W/run-bad/build/build.json"
expect_fail "a package with a symlink (the store check)" "store check" \
  env SUBMISSION="$SUB2" "$CI_DIR/review.sh" "$W/run-bad/build" "$W/run-bad/review"
# add-package refuses a report with high or critical findings unless the approver accepted them. The
# dry-run plugin's own review may be clean, so the gate is tested on a copy of its report with one
# high finding added (same package, same contentSha256).
jq '.maxSeverity = "high" | .findings += [{
      id: "dry-run-1", rule: "dry-run.injected", severity: "high", category: "dry-run", file: "main.js", line: 1,
      message: "added by dry-run.sh to exercise the add-package gate", evidence: "" }]' \
  "$R2/review/check.json" >"$W/check-high.json"
release_env
"$CI_DIR/keys.sh" "$W/fk" targets plugins snapshot timestamp
published_clone "$W/findings"
expect_fail "publishing a report with high findings without allow_findings" "allow-findings" \
  env RELEASE_DIR="$R2/release/rebuilt" REVIEW_CHECK="$W/check-high.json" APPROVED_BY=alice SOURCE_COMMIT="$c101" \
  REPORT_TARGET=x ALLOW_FINDINGS=false KEYS_DIR="$W/fk" CATALOG_DIR="$W/findings" "$CI_DIR/catalog-op.sh" add-package
"$CI_DIR/keys.sh" --wipe "$W/fk"
# Keys: the online keys alone cannot change targets.
online_env
"$CI_DIR/keys.sh" "$W/online-keys" snapshot timestamp
published_clone "$W/rev-online"
expect_fail "a revocation signed with the online keys only" "targets needs" \
  env KEYS_DIR="$W/online-keys" REVOKE_KIND=plugin REVOKE_TARGET="$ID" REVOKE_VERSIONS="<1.0.1" REVOKE_REASON="test" \
  "$CI_DIR/with-published.sh" "$W/rev-online" "Revoke" -- "$CI_DIR/catalog-op.sh" revoke
expect_fail "keys.sh without the targets key in the environment" "does not hold the targets key" \
  "$CI_DIR/keys.sh" "$W/no-targets" targets

# ---------------------------------------------------------------------------------------------
section "timestamp.yml: refresh with the online keys"
published_clone "$W/ts"
before="$(jq -r .signed.version "$W/ts/metadata/timestamp.json")"
KEYS_DIR="$W/online-keys" "$CI_DIR/with-published.sh" "$W/ts" "Refresh timestamp" -- "$CI_DIR/catalog-op.sh" timestamp
published_clone "$W/ts2"
after="$(jq -r .signed.version "$W/ts2/metadata/timestamp.json")"
[ "$after" -gt "$before" ] || die "timestamp version did not increase"
"$CI_DIR/expiry-check.sh" "$W/ts2" >/dev/null
ok "timestamp v$before -> v$after; expiry check quiet"
expect_fail "the expiry alarm when targets expire soon" "release.yml with mode resign" \
  env EXPIRY_TARGETS_DAYS=100 "$CI_DIR/expiry-check.sh" "$W/ts2"
# Two jobs at once: the second push is refused and redone on the new state.
published_clone "$W/race"
race_op() {
  if [ ! -e "$W/raced" ]; then
    touch "$W/raced"
    KEYS_DIR="$W/online-keys" "$CI_DIR/with-published.sh" "$W/ts2" "Concurrent timestamp" -- "$CI_DIR/catalog-op.sh" timestamp >/dev/null 2>&1
  fi
  "$CI_DIR/catalog-op.sh" timestamp
}
export -f race_op
export W CI_DIR
KEYS_DIR="$W/online-keys" "$CI_DIR/with-published.sh" "$W/race" "Refresh timestamp (raced)" -- bash -c race_op 2>"$W/race.log"
grep -q "moved while signing" "$W/race.log" || die "the race was not detected"
published_clone "$W/ts3"
[ "$(jq -r .signed.version "$W/ts3/metadata/timestamp.json")" -eq $((after + 2)) ] || die "versions after the race"
ok "a concurrent push: refused, redone on the new state, versions $((after + 1)) and $((after + 2))"
"$CI_DIR/keys.sh" --wipe "$W/online-keys"

# ---------------------------------------------------------------------------------------------
section "revoke.yml: plugin and provider revocations (release keys)"
release_env
"$CI_DIR/keys.sh" "$W/rk" targets snapshot timestamp
published_clone "$W/rev"
KEYS_DIR="$W/rk" REVOKE_KIND=plugin REVOKE_TARGET="$ID" REVOKE_VERSIONS="<1.0.1" REVOKE_REASON="Dry run: 1.0.0 revoked" REVOKE_ACTION=disable \
  "$CI_DIR/with-published.sh" "$W/rev" "Revoke $ID <1.0.1" -- "$CI_DIR/catalog-op.sh" revoke
KEYS_DIR="$W/rk" REVOKE_KIND=provider REVOKE_TARGET=io.example.Hw1Provider REVOKE_VERSIONS="<2.0.0" REVOKE_REASON="Dry run: provider bug" \
  "$CI_DIR/with-published.sh" "$W/rev" "Revoke provider" -- "$CI_DIR/catalog-op.sh" revoke
expect_fail "a revocation reason with a newline" "one line" \
  env KEYS_DIR="$W/rk" REVOKE_KIND=plugin REVOKE_TARGET="$ID" REVOKE_VERSIONS="<1.0.1" REVOKE_REASON=$'two\nlines' CATALOG_DIR="$W/rev" \
  "$CI_DIR/catalog-op.sh" revoke
"$CI_DIR/keys.sh" --wipe "$W/rk"
job_deploy_and_check "$W/run-rev"
jq -e --arg id "$ID" '.revoked[] | select(.id == $id and .versions == "<1.0.1" and .action == "disable")' \
  "$W/run-rev/mirror/targets/index/revocations.json" >/dev/null || die "plugin revocation not served"
jq -e '.providers[] | select(.name == "io.example.Hw1Provider")' "$W/run-rev/mirror/targets/index/revocations.json" >/dev/null ||
  die "provider revocation not served"
ok "revocations.json served with the plugin and the provider entry"

section "release.yml mode resign and rollout (release keys)"
release_env
"$CI_DIR/keys.sh" "$W/rk2" targets plugins snapshot timestamp
published_clone "$W/rs"
tv="$(jq -r .signed.version "$W/rs/metadata/targets.json")"
pv="$(jq -r .signed.version "$W/rs/metadata/plugins.json")"
KEYS_DIR="$W/rk2" "$CI_DIR/with-published.sh" "$W/rs" "Re-sign targets and plugins" -- "$CI_DIR/catalog-op.sh" resign
if [ "$(jq -r .signed.version "$W/rs/metadata/targets.json")" -le "$tv" ] || [ "$(jq -r .signed.version "$W/rs/metadata/plugins.json")" -le "$pv" ]; then
  die "resign did not bump targets and plugins"
fi
KEYS_DIR="$W/rk2" ROLLOUT_ID="$ID" ROLLOUT_VERSION=1.0.1 ROLLOUT=25 \
  "$CI_DIR/with-published.sh" "$W/rs" "Rollout $ID 1.0.1 25%" -- "$CI_DIR/catalog-op.sh" rollout
[ "$(jq -r --arg t "packages/$ID/$ID-1.0.1.bpk" '.signed.targets[$t].custom.rollout.percent' "$W/rs/metadata/plugins.json")" = 25 ] || die "rollout not applied"
"$CI_DIR/keys.sh" --wipe "$W/rk2"
ok "targets v$tv -> v$(jq -r .signed.version "$W/rs/metadata/targets.json"), plugins re-signed; 1.0.1 rollout 25%"

section "release.yml mode rotate-plugins: a new plugins delegation key"
openssl genpkey -algorithm ed25519 -out "$K/online/plugins-2.pem" 2>/dev/null
release_env
TUF_PLUGINS_KEY="$(cat "$K/online/plugins-2.pem")"
"$CI_DIR/keys.sh" "$W/rk3" targets plugins snapshot timestamp
published_clone "$W/rp"
KEYS_DIR="$W/rk3" "$CI_DIR/with-published.sh" "$W/rp" "Rotate the plugins delegation key" -- "$CI_DIR/catalog-op.sh" rotate-plugins
"$CI_DIR/keys.sh" --wipe "$W/rk3"
new_hex="$(openssl pkey -in "$K/online/plugins-2.pem" -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')"
[ "$(jq -r '.signed.delegations.keys[].keyval.public' "$W/rp/metadata/targets.json")" = "$new_hex" ] || die "the delegation key was not replaced"
release_env
"$CI_DIR/keys.sh" "$W/rk4" targets plugins snapshot timestamp
published_clone "$W/rp2"
expect_fail "signing plugins with the old plugins key after the rotation" "plugins needs" \
  env KEYS_DIR="$W/rk4" "$CI_DIR/with-published.sh" "$W/rp2" "Re-sign" -- "$CI_DIR/catalog-op.sh" resign
"$CI_DIR/keys.sh" --wipe "$W/rk4"
cp "$K/online/plugins-2.pem" "$K/online/plugins.pem"
ok "plugins delegation key replaced (targets key signs the new delegation, the new key signs plugins.json)"

# ---------------------------------------------------------------------------------------------
section "root rotation: root key 4 is lost (KEY-CEREMONY.md)"
published_clone "$W/rot"
bathys_catalog sign "$W/rot" --stage-root --request "$W/ceremony/root-2.req.json" \
  --root-key "$K/offline/root-1.pub.pem" --root-key "$K/offline/root-2.pub.pem" --root-key "$K/offline/root-3.pub.pem" \
  --root-key "$K/offline/root-6.pub.pem" --root-key "$K/offline/root-5.pub.pem" >/dev/null
[ "$(jq -r .version "$W/ceremony/root-2.req.json")" = 2 ] || die "root v2 not staged"
for n in 1 2 3; do
  bathys_catalog sign --request "$W/ceremony/root-2.req.json" --key "$K/offline/root-$n.pem" --out "$W/ceremony/v2-sig-$n.json" >/dev/null
done
out="$(bathys_catalog sign "$W/rot" --root-signature "$W/ceremony/v2-sig-1.json" --root-signature "$W/ceremony/v2-sig-2.json" \
  --root-signature "$W/ceremony/v2-sig-3.json")"
grep -q published <<<"$out" || die "root v2 not published"
git -C "$W/rot" add -A && git -C "$W/rot" commit -q -m "Root v2: replace lost root key 4" && git -C "$W/rot" push -q origin HEAD:published
job_deploy_and_check "$W/run-rot"
[ -f "$W/run-rot/mirror/metadata/2.root.json" ] || die "2.root.json not served"
ok "root v2 (key 4 replaced by key 6) signed by keys 1-3 of both roots; a client pinned to v1 follows the chain"

section "online key rotation: a new timestamp key through a root update (KEY-CEREMONY.md)"
published_clone "$W/rot3"
openssl genpkey -algorithm ed25519 -out "$K/online/timestamp-2.pem" 2>/dev/null
openssl pkey -in "$K/online/timestamp-2.pem" -pubout -out "$K/online/timestamp-2.pub.pem"
bathys_catalog sign "$W/rot3" --stage-root --request "$W/ceremony/root-3.req.json" --timestamp-key "$K/online/timestamp-2.pub.pem" >/dev/null
for n in 1 2 5; do
  bathys_catalog sign --request "$W/ceremony/root-3.req.json" --key "$K/offline/root-$n.pem" --out "$W/ceremony/v3-sig-$n.json" >/dev/null
done
bathys_catalog sign "$W/rot3" --root-signature "$W/ceremony/v3-sig-1.json" --root-signature "$W/ceremony/v3-sig-2.json" \
  --root-signature "$W/ceremony/v3-sig-5.json" >/dev/null
# Before pushing: re-sign timestamp with the new key, so the catalog never has a root whose
# timestamp key did not sign the current timestamp.json.
mkdir -p "$W/new-online" && cp "$K/online/timestamp-2.pem" "$W/new-online/timestamp.pem"
bathys_catalog sign "$W/rot3" --keys "$W/new-online" --role timestamp >/dev/null
bathys_catalog verify "$W/rot3" --root "$W/pinned-root.json" >/dev/null
git -C "$W/rot3" add -A && git -C "$W/rot3" commit -q -m "Root v3: new timestamp key" && git -C "$W/rot3" push -q origin HEAD:published
cp "$K/online/timestamp-2.pem" "$K/online/timestamp.pem"
online_env
"$CI_DIR/keys.sh" "$W/ok2" snapshot timestamp
published_clone "$W/ts4"
KEYS_DIR="$W/ok2" "$CI_DIR/with-published.sh" "$W/ts4" "Refresh timestamp" -- "$CI_DIR/catalog-op.sh" timestamp
"$CI_DIR/keys.sh" --wipe "$W/ok2"
job_deploy_and_check "$W/run-rot3"
ok "root v3 with a new timestamp key; timestamp.yml signs with the new key; a v1-pinned client follows"

section "a push to the published branch cannot steer the next signing"
published_clone "$W/evil"
openssl genpkey -algorithm ed25519 -out "$K/evil.pem" 2>/dev/null
evil_hex="$(openssl pkey -in "$K/evil.pem" -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')"
good="$(git -C "$W/evil" rev-parse HEAD)"
release_env
"$CI_DIR/keys.sh" "$W/ek" targets plugins snapshot timestamp
evil_push() { git -C "$W/evil" add -A && git -C "$W/evil" commit -q -m "$1" && git -C "$W/evil" push -q origin HEAD:published; }
restore() { git -C "$W/evil" reset -q --hard "$good" && git -C "$W/evil" push -q --force origin HEAD:published; }
# 1. Another key named as the plugins delegation in the unsigned configuration.
jq --arg h "$evil_hex" '.plugins.keys = [{keytype: "ed25519", keyval: {public: $h}, scheme: "ed25519"}]' \
  "$W/evil/bathys-catalog.json" >"$W/evil/c.json" && mv "$W/evil/c.json" "$W/evil/bathys-catalog.json"
evil_push "foreign plugins key"
published_clone "$W/victim"
expect_fail "a release on top of a foreign plugins key in bathys-catalog.json" "other .plugins. delegation keys" \
  env KEYS_DIR="$W/ek" "$CI_DIR/with-published.sh" "$W/victim" "Re-sign" -- "$CI_DIR/catalog-op.sh" resign
# 2. The same, plus a plugins.json signed by that key (a self-consistent forgery).
# shellcheck disable=SC2016 # JavaScript, not shell
CHECK_PUBLISHED="$CI_DIR/check-published.mjs" node --input-type=module -e '
  const { canonical } = await import(process.env.CHECK_PUBLISHED);
  const fs = await import("node:fs"); const crypto = await import("node:crypto");
  const [f, keyf] = process.argv.slice(1);
  const d = JSON.parse(fs.readFileSync(f, "utf8")); d.signed.version += 1;
  const key = crypto.createPrivateKey(fs.readFileSync(keyf));
  const pub = crypto.createPublicKey(key).export({ type: "spki", format: "der" }).subarray(12).toString("hex");
  const keyid = crypto.createHash("sha256").update(`{"keytype":"ed25519","keyval":{"public":"${pub}"},"scheme":"ed25519"}`).digest("hex");
  d.signatures = [{ keyid, sig: crypto.sign(null, Buffer.from(canonical(d.signed)), key).toString("hex") }];
  fs.writeFileSync(f, JSON.stringify(d));' "$W/evil/metadata/plugins.json" "$K/evil.pem"
evil_push "forged plugins.json"
expect_fail "a release on top of a plugins.json signed by a foreign key" "plugins.json is not signed by the keys targets.json delegates to" \
  env KEYS_DIR="$W/ek" "$CI_DIR/with-published.sh" "$W/victim" "Re-sign" -- "$CI_DIR/catalog-op.sh" resign
restore
# 3. Another first root.
jq '.signed.expires = "2099-01-01T00:00:00Z"' "$W/evil/metadata/1.root.json" >"$W/evil/r.json" && mv "$W/evil/r.json" "$W/evil/metadata/1.root.json"
evil_push "another first root"
expect_fail "a timestamp refresh on top of a replaced 1.root.json" "is not the pinned root" \
  env KEYS_DIR="$W/ek" "$CI_DIR/with-published.sh" "$W/victim" "Refresh" -- "$CI_DIR/catalog-op.sh" timestamp
restore
"$CI_DIR/keys.sh" --wipe "$W/ek"

online_env
"$CI_DIR/keys.sh" "$W/ok3" snapshot timestamp
KEYS_DIR="$W/ok3" "$CI_DIR/with-published.sh" "$W/victim" "Refresh timestamp" -- "$CI_DIR/catalog-op.sh" timestamp
"$CI_DIR/keys.sh" --wipe "$W/ok3"
ok "after the branch is restored, signing works again"

section "result"
printf '%s checks passed (sandbox: %s)\n' "$checks" "$BATHYS_SANDBOX"
